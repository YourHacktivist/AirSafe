//! Per-host probing: TCP connect scan, HTTP and RTSP fingerprints, banners.
//!
//! Strictly read-only and unauthenticated: one `GET /` (plus at most one same-host redirect),
//! RTSP `OPTIONS`/`DESCRIBE` without credentials, and passive banner reads. TLS ports are only
//! reported open (no TLS stack is bundled).
use crate::model::{HttpInfo, ProbeResult, RtspInfo};
use futures::stream::{self, StreamExt};
use std::collections::BTreeSet;
use std::net::{Ipv4Addr, SocketAddrV4};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::time::{sleep_until, timeout_at, Instant};
use tokio_util::sync::CancellationToken;

/// Ports checked on every host.
pub const FAST_PORTS: &[u16] = &[
    21, 23, 80, 81, 443, 445, 554, 1935, 2020, 5000, 6668, 7001, 8000, 8008, 8009, 8080, 8081,
    8443, 8554, 8899, 9000, 9100, 10554, 34567, 37777, 62078,
];

/// Extra ports for the "deep" option.
pub const DEEP_PORTS: &[u16] = &[
    22, 53, 139, 548, 631, 1900, 3000, 4443, 5001, 5555, 6036, 7000, 8001, 8060, 8090, 8181, 8888,
    9443, 37778, 49152,
];

const CONNECT_TIMEOUT: Duration = Duration::from_millis(800);
/// No new connection is attempted after this much time on one host.
const SCAN_BUDGET: Duration = Duration::from_secs(6);
/// Hard limit for everything done on one host.
const HOST_BUDGET: Duration = Duration::from_secs(8);
/// Service probes stop this long before `HOST_BUDGET` so that partial results are kept.
const SERVICE_MARGIN: Duration = Duration::from_millis(300);
const HTTP_TIMEOUT: Duration = Duration::from_millis(2500);
const RTSP_TIMEOUT: Duration = Duration::from_millis(2500);
const BANNER_TIMEOUT: Duration = Duration::from_millis(1500);
/// Ports of one host connected at the same time.
const MAX_PARALLEL_PORTS: usize = 48;

const MAX_HEAD: usize = 8 * 1024;
const MAX_BODY: usize = 16 * 1024;
/// Raw bytes read for one HTTP response (head, body and chunk framing).
const MAX_HTTP_RAW: usize = MAX_HEAD + MAX_BODY + 1024;
const MAX_RTSP_RAW: usize = 8 * 1024;
const MAX_BANNER_RAW: usize = 1024;
const MAX_HEADERS: usize = 64;
const BODY_HEAD: usize = 2048;
const MAX_TITLE: usize = 120;
const MAX_BANNER: usize = 160;
const MAX_FIELD: usize = 160;
const MAX_LOCATION: usize = 1024;
const USER_AGENT: &str = "Mozilla/5.0 (compatible; AirSafe/2.0)";

/// What is spoken on a port, guessed from its number.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Service {
    Http,
    Rtsp,
    /// The server talks first (FTP, SSH, Telnet).
    Banner,
    /// TLS: recorded open only.
    Tls,
    /// Known non-HTTP protocol: recorded open only.
    Opaque,
}

fn service_for(port: u16) -> Service {
    match port {
        21..=23 => Service::Banner,
        554 | 8554 | 10554 => Service::Rtsp,
        443 | 8443 | 4443 | 9443 => Service::Tls,
        53 | 139 | 445 | 548 | 1935 | 6668 | 9100 | 34567 | 37777 | 37778 | 62078 => {
            Service::Opaque
        }
        _ => Service::Http,
    }
}

/// Deadlines shared by all port tasks of one host.
#[derive(Debug, Clone, Copy)]
struct Plan {
    connect_by: Instant,
    services_by: Instant,
}

/// Fingerprint gathered on one open port.
#[derive(Debug)]
enum Detail {
    None,
    Http(HttpInfo),
    Rtsp(RtspInfo),
    Banner(String),
}

/// Probes `ip` on `ports`.
///
/// Ports are connected concurrently (bounded), then fingerprinted on the same connection.
/// Returns whatever was gathered when `cancel` fires or the per-host budget (~8 s) elapses.
pub async fn probe(ip: Ipv4Addr, ports: &[u16], cancel: CancellationToken) -> ProbeResult {
    let start = Instant::now();
    let plan = Plan {
        connect_by: start + SCAN_BUDGET,
        services_by: start + HOST_BUDGET - SERVICE_MARGIN,
    };
    let unique: BTreeSet<u16> = ports.iter().copied().filter(|&p| p != 0).collect();
    let mut tasks = stream::iter(unique)
        .map(move |port| probe_port(ip, port, service_for(port), plan))
        .buffer_unordered(MAX_PARALLEL_PORTS);
    let host_deadline = sleep_until(start + HOST_BUDGET);
    tokio::pin!(host_deadline);

    let mut result = ProbeResult::default();
    loop {
        tokio::select! {
            biased;
            _ = cancel.cancelled() => break,
            _ = &mut host_deadline => break,
            next = tasks.next() => match next {
                Some(Some((port, detail))) => {
                    result.open_ports.push(port);
                    match detail {
                        Detail::None => {}
                        Detail::Http(info) => result.http.push(info),
                        Detail::Rtsp(info) => result.rtsp.push(info),
                        Detail::Banner(text) => result.banners.push((port, text)),
                    }
                }
                Some(None) => {}
                None => break,
            },
        }
    }
    result.open_ports.sort_unstable();
    result.http.sort_by_key(|h| h.port);
    result.rtsp.sort_by_key(|r| r.port);
    result.banners.sort_by_key(|b| b.0);
    result
}

/// Connects to one port and fingerprints it. `None` when the port is closed or filtered.
async fn probe_port(
    ip: Ipv4Addr,
    port: u16,
    service: Service,
    plan: Plan,
) -> Option<(u16, Detail)> {
    let now = Instant::now();
    if now >= plan.connect_by {
        return None;
    }
    let stream = connect(ip, port, (now + CONNECT_TIMEOUT).min(plan.connect_by)).await?;
    let detail = timeout_at(plan.services_by, fingerprint(ip, port, service, stream))
        .await
        .unwrap_or(Detail::None);
    Some((port, detail))
}

async fn connect(ip: Ipv4Addr, port: u16, deadline: Instant) -> Option<TcpStream> {
    timeout_at(deadline, TcpStream::connect(SocketAddrV4::new(ip, port)))
        .await
        .ok()?
        .ok()
}

async fn fingerprint(ip: Ipv4Addr, port: u16, service: Service, stream: TcpStream) -> Detail {
    match service {
        Service::Tls | Service::Opaque => Detail::None,
        Service::Banner => read_banner(stream)
            .await
            .map_or(Detail::None, Detail::Banner),
        Service::Rtsp => probe_rtsp(ip, port, Some(stream))
            .await
            .map_or(Detail::None, Detail::Rtsp),
        Service::Http => match probe_http(ip, port, stream).await {
            Some(HttpOutcome::Http(info)) => Detail::Http(info),
            Some(HttpOutcome::Rtsp) => probe_rtsp(ip, port, None)
                .await
                .map_or(Detail::None, Detail::Rtsp),
            None => Detail::None,
        },
    }
}

/// Reads until `done(buf)`, EOF, an error, `max` bytes or `deadline`. Returns what was read.
async fn read_until(
    stream: &mut TcpStream,
    max: usize,
    deadline: Instant,
    done: fn(&[u8]) -> bool,
) -> Vec<u8> {
    let mut buf = Vec::with_capacity(max.min(4096));
    let mut chunk = [0u8; 4096];
    while buf.len() < max {
        match timeout_at(deadline, stream.read(&mut chunk)).await {
            Ok(Ok(n)) if n > 0 => {
                let take = n.min(max - buf.len());
                buf.extend_from_slice(&chunk[..take]);
                if done(&buf) {
                    break;
                }
            }
            _ => break,
        }
    }
    buf
}

/// Writes `request` and reads the reply until `done`, all within `limit`.
async fn exchange(
    stream: &mut TcpStream,
    request: &str,
    limit: Duration,
    max: usize,
    done: fn(&[u8]) -> bool,
) -> Option<Vec<u8>> {
    let deadline = Instant::now() + limit;
    timeout_at(deadline, stream.write_all(request.as_bytes()))
        .await
        .ok()?
        .ok()?;
    let raw = read_until(stream, max, deadline, done).await;
    (!raw.is_empty()).then_some(raw)
}

// ---------------------------------------------------------------- response heads

/// Status line and headers of an HTTP or RTSP response.
#[derive(Debug, Default)]
struct Head {
    rtsp: bool,
    status: u16,
    headers: Vec<(String, String)>,
}

impl Head {
    fn get(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    fn get_all<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a str> + 'a {
        self.headers
            .iter()
            .filter(move |(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    /// Cleaned value of the first `name` header.
    fn field(&self, name: &str) -> Option<String> {
        self.get(name).and_then(|v| clean(v, MAX_FIELD))
    }

    fn realm(&self) -> Option<String> {
        self.get_all("www-authenticate").find_map(parse_realm)
    }
}

/// Offset of the body: just after the first empty line (`\r\n\r\n` or `\n\n`).
fn header_end(buf: &[u8]) -> Option<usize> {
    buf.iter().enumerate().find_map(|(i, &b)| {
        if b != b'\n' {
            return None;
        }
        match (buf.get(i + 1), buf.get(i + 2)) {
            (Some(b'\n'), _) => Some(i + 2),
            (Some(b'\r'), Some(b'\n')) => Some(i + 3),
            _ => None,
        }
    })
}

/// Parses a status line (`HTTP/x` or `RTSP/x`) and headers.
fn parse_head(raw: &[u8]) -> Option<Head> {
    let text = String::from_utf8_lossy(raw);
    let mut lines = text.lines();
    let mut parts = lines.next()?.split_whitespace();
    let proto = parts.next()?;
    let rtsp = proto.starts_with("RTSP/");
    if !rtsp && !proto.starts_with("HTTP/") {
        return None;
    }
    let status = parts.next()?.parse::<u16>().ok()?;
    let headers = lines
        .take(MAX_HEADERS)
        .filter_map(|line| {
            let (name, value) = line.split_once(':')?;
            let name = name.trim();
            (!name.is_empty()).then(|| (name.to_string(), value.trim().to_string()))
        })
        .collect();
    Some(Head {
        rtsp,
        status,
        headers,
    })
}

/// Extracts the realm of a `WWW-Authenticate` value (`Basic realm="x"`, `Digest realm=x, ...`).
fn parse_realm(value: &str) -> Option<String> {
    let lower = value.to_ascii_lowercase();
    let bytes = value.as_bytes();
    let mut from = 0;
    while let Some(rel) = lower[from..].find("realm") {
        let at = from + rel;
        from = at + 5;
        if at > 0 && !matches!(bytes[at - 1], b' ' | b',' | b'\t') {
            continue;
        }
        let Some(rest) = value[at + 5..].trim_start().strip_prefix('=') else {
            continue;
        };
        let rest = rest.trim_start();
        let realm = match rest.strip_prefix('"') {
            Some(quoted) => {
                let mut out = String::new();
                let mut chars = quoted.chars();
                while let Some(c) = chars.next() {
                    match c {
                        '"' => break,
                        '\\' => out.extend(chars.next()),
                        _ => out.push(c),
                    }
                }
                out
            }
            None => rest
                .split([',', ' ', '\t'])
                .next()
                .unwrap_or_default()
                .to_string(),
        };
        return clean(&realm, MAX_FIELD);
    }
    None
}

/// Removes control characters, trims and caps to `max` chars; `None` when empty.
fn clean(s: &str, max: usize) -> Option<String> {
    let text: String = s.chars().filter(|c| !c.is_control()).collect();
    let text = text.trim();
    (!text.is_empty()).then(|| {
        text.chars()
            .take(max)
            .collect::<String>()
            .trim_end()
            .to_string()
    })
}

// ---------------------------------------------------------------- HTTP

enum HttpOutcome {
    Http(HttpInfo),
    /// The port answered with an RTSP status line.
    Rtsp,
}

/// Parsed HTTP reply, or the hint that the port speaks RTSP.
enum Reply {
    Http(Head, Vec<u8>),
    Rtsp,
}

fn http_request(ip: Ipv4Addr, port: u16, path: &str) -> String {
    let host = if port == 80 {
        ip.to_string()
    } else {
        format!("{ip}:{port}")
    };
    format!(
        "GET {path} HTTP/1.1\r\nHost: {host}\r\nUser-Agent: {USER_AGENT}\r\nAccept: */*\r\n\
         Connection: close\r\n\r\n"
    )
}

/// Decoded body (capped to `MAX_BODY`) and whether the whole message has been received.
fn http_body(head: &Head, raw: &[u8]) -> (Vec<u8>, bool) {
    if matches!(head.status, 100..=199 | 204 | 304) {
        return (Vec::new(), true);
    }
    let chunked = head
        .get_all("transfer-encoding")
        .any(|v| v.to_ascii_lowercase().contains("chunked"));
    let (mut body, complete) = if chunked {
        decode_chunked(raw)
    } else if let Some(len) = head
        .get("content-length")
        .and_then(|v| v.trim().parse::<usize>().ok())
    {
        (raw[..raw.len().min(len)].to_vec(), raw.len() >= len)
    } else {
        (raw.to_vec(), false)
    };
    let full = body.len() >= MAX_BODY;
    body.truncate(MAX_BODY);
    (body, complete || full)
}

/// Decodes a chunked body, tolerating truncation. Returns the data and whether it ended.
fn decode_chunked(raw: &[u8]) -> (Vec<u8>, bool) {
    let mut out = Vec::new();
    let mut pos = 0;
    while out.len() < MAX_BODY {
        let Some(nl) = raw[pos..].iter().position(|&b| b == b'\n') else {
            return (out, false);
        };
        let line = String::from_utf8_lossy(&raw[pos..pos + nl]);
        let size_text = line.split(';').next().unwrap_or_default().trim();
        let Ok(size) = usize::from_str_radix(size_text, 16) else {
            // Malformed framing: more data will not help.
            return (out, true);
        };
        pos += nl + 1;
        if size == 0 {
            return (out, true);
        }
        let take = size.min(raw.len() - pos);
        out.extend_from_slice(&raw[pos..pos + take]);
        if take < size {
            return (out, false);
        }
        pos += size;
        if raw[pos..].starts_with(b"\r\n") {
            pos += 2;
        } else if raw[pos..].starts_with(b"\n") {
            pos += 1;
        }
    }
    (out, true)
}

/// Read predicate: a full HTTP response (or anything that is not HTTP) is buffered.
fn http_done(buf: &[u8]) -> bool {
    if buf.len() >= 5 && !buf.starts_with(b"HTTP/") {
        return true;
    }
    let Some(end) = header_end(buf) else {
        return buf.len() >= MAX_HEAD;
    };
    match parse_head(&buf[..end]) {
        Some(head) => http_body(&head, &buf[end..]).1,
        None => true,
    }
}

fn parse_reply(raw: &[u8]) -> Option<Reply> {
    if raw.starts_with(b"RTSP/") {
        return Some(Reply::Rtsp);
    }
    let end = header_end(raw).unwrap_or(raw.len());
    let head = parse_head(&raw[..end])?;
    if head.rtsp {
        return Some(Reply::Rtsp);
    }
    let (body, _) = http_body(&head, &raw[end..]);
    Some(Reply::Http(head, body))
}

async fn http_get(stream: &mut TcpStream, ip: Ipv4Addr, port: u16, path: &str) -> Option<Reply> {
    let raw = exchange(
        stream,
        &http_request(ip, port, path),
        HTTP_TIMEOUT,
        MAX_HTTP_RAW,
        http_done,
    )
    .await?;
    parse_reply(&raw)
}

/// Builds the fingerprint of one HTTP response.
fn http_info(port: u16, head: &Head, body: &[u8]) -> HttpInfo {
    HttpInfo {
        port,
        tls: false,
        status: head.status,
        server: head.field("server"),
        realm: head.realm(),
        title: extract_title(body),
        powered_by: head.field("x-powered-by"),
        location: head.field("location"),
        body_head: String::from_utf8_lossy(&body[..body.len().min(BODY_HEAD)]).to_lowercase(),
    }
}

/// Folds the page reached by a redirect into the first response: the final page wins for
/// content, the first response keeps its status, `Location` and (if the second lacks one) `Server`.
fn merge_redirect(first: &mut HttpInfo, second: HttpInfo) {
    first.server = second.server.or(first.server.take());
    first.realm = second.realm.or(first.realm.take());
    first.title = second.title.or(first.title.take());
    first.powered_by = second.powered_by.or(first.powered_by.take());
    if !second.body_head.is_empty() {
        first.body_head = second.body_head;
    }
}

/// `GET /` on an open port, following one same-host redirect.
async fn probe_http(ip: Ipv4Addr, port: u16, mut stream: TcpStream) -> Option<HttpOutcome> {
    let reply = http_get(&mut stream, ip, port, "/").await?;
    drop(stream);
    let Reply::Http(head, body) = reply else {
        return Some(HttpOutcome::Rtsp);
    };
    let mut info = http_info(port, &head, &body);
    let next = matches!(head.status, 301 | 302 | 303 | 307 | 308)
        .then(|| {
            head.get("location")
                .and_then(|loc| resolve_redirect(loc, ip, port))
        })
        .flatten();
    if let Some(path) = next {
        if let Some(mut second) = connect(ip, port, Instant::now() + CONNECT_TIMEOUT).await {
            if let Some(Reply::Http(head2, body2)) = http_get(&mut second, ip, port, &path).await {
                merge_redirect(&mut info, http_info(port, &head2, &body2));
            }
        }
    }
    Some(HttpOutcome::Http(info))
}

/// Request path for a redirect that stays on `ip:port` over plain HTTP, else `None`.
fn resolve_redirect(location: &str, ip: Ipv4Addr, port: u16) -> Option<String> {
    let loc = location.trim();
    if loc.is_empty()
        || loc.len() > MAX_LOCATION
        || loc.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return None;
    }
    let loc = loc.split('#').next().unwrap_or_default();
    let path = if let Some(rest) = loc
        .get(..7)
        .filter(|p| p.eq_ignore_ascii_case("http://"))
        .map(|_| &loc[7..])
    {
        same_host_path(rest, ip, port)?
    } else if let Some(rest) = loc.strip_prefix("//") {
        same_host_path(rest, ip, port)?
    } else if has_scheme(loc) {
        return None;
    } else if loc.starts_with('/') {
        loc.to_string()
    } else {
        // Relative to the directory of `/`.
        format!("/{}", loc.trim_start_matches("./"))
    };
    (path != "/").then_some(path)
}

fn has_scheme(loc: &str) -> bool {
    let end = loc.find(['/', '?']).unwrap_or(loc.len());
    loc[..end].split_once(':').is_some_and(|(scheme, _)| {
        !scheme.is_empty()
            && scheme
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
    })
}

/// Path part of `authority/path` when the authority is `ip` on `port` (no credentials).
fn same_host_path(rest: &str, ip: Ipv4Addr, port: u16) -> Option<String> {
    let (authority, path) = match rest.find(['/', '?']) {
        Some(i) => rest.split_at(i),
        None => (rest, "/"),
    };
    if authority.contains('@') {
        return None;
    }
    let (host, target_port) = match authority.rsplit_once(':') {
        Some((host, p)) => (host, p.parse::<u16>().ok()?),
        None => (authority, 80),
    };
    if host.parse::<Ipv4Addr>().ok()? != ip || target_port != port {
        return None;
    }
    Some(if path.starts_with('?') {
        format!("/{path}")
    } else {
        path.to_string()
    })
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

/// Text of the first HTML `<title>`: entities decoded, whitespace collapsed, capped.
fn extract_title(body: &[u8]) -> Option<String> {
    let lower = body.to_ascii_lowercase();
    let mut from = 0;
    let open = loop {
        let at = from + find(&lower[from..], b"<title")?;
        from = at + 6;
        if matches!(lower.get(from), Some(b'>' | b' ' | b'\t' | b'\r' | b'\n')) {
            break at;
        }
    };
    let start = open + find(&lower[open..], b">")? + 1;
    let end = find(&lower[start..], b"</title").map_or(body.len().min(start + 1024), |e| start + e);
    let raw = String::from_utf8_lossy(&body[start..end]);
    let decoded = decode_entities(&raw);
    let text = decoded
        .split(|c: char| c.is_whitespace() || c.is_control())
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    clean(&text, MAX_TITLE)
}

/// Decodes the common named entities and numeric references; unknown ones are kept verbatim.
fn decode_entities(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let decoded = rest[1..]
            .find(';')
            .filter(|&j| j > 0 && j <= 10)
            .and_then(|j| entity(&rest[1..1 + j]).map(|c| (c, j + 2)));
        match decoded {
            Some((c, len)) => {
                out.push(c);
                rest = &rest[len..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

fn entity(name: &str) -> Option<char> {
    let c = match name {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        "nbsp" => ' ',
        "copy" => '\u{a9}',
        "reg" => '\u{ae}',
        _ => {
            let num = name.strip_prefix('#')?;
            let code = match num.strip_prefix(['x', 'X']) {
                Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                None => num.parse::<u32>().ok()?,
            };
            return char::from_u32(code).filter(|&c| c != '\0');
        }
    };
    Some(c)
}

// ---------------------------------------------------------------- RTSP

/// Read predicate: the RTSP head is complete (or the reply is not RTSP).
fn rtsp_done(buf: &[u8]) -> bool {
    (buf.len() >= 5 && !buf.starts_with(b"RTSP/")) || header_end(buf).is_some()
}

async fn rtsp_request(stream: &mut TcpStream, request: &str) -> Option<Head> {
    let raw = exchange(stream, request, RTSP_TIMEOUT, MAX_RTSP_RAW, rtsp_done).await?;
    let end = header_end(&raw).unwrap_or(raw.len());
    parse_head(&raw[..end]).filter(|h| h.rtsp)
}

/// `OPTIONS` then `DESCRIBE` on the root URL, never with credentials.
async fn probe_rtsp(ip: Ipv4Addr, port: u16, stream: Option<TcpStream>) -> Option<RtspInfo> {
    let url = format!("rtsp://{ip}:{port}/");
    let options = format!("OPTIONS {url} RTSP/1.0\r\nCSeq: 1\r\nUser-Agent: {USER_AGENT}\r\n\r\n");
    let describe = format!(
        "DESCRIBE {url} RTSP/1.0\r\nCSeq: 2\r\nUser-Agent: {USER_AGENT}\r\nAccept: application/sdp\r\n\r\n"
    );
    let first = match stream {
        Some(s) => Some(s),
        None => connect(ip, port, Instant::now() + CONNECT_TIMEOUT).await,
    };
    let opt = match first {
        Some(mut s) => rtsp_request(&mut s, &options).await,
        None => None,
    };
    let desc = match connect(ip, port, Instant::now() + CONNECT_TIMEOUT).await {
        Some(mut s) => rtsp_request(&mut s, &describe).await,
        None => None,
    };
    rtsp_info(port, opt.as_ref(), desc.as_ref())
}

/// Combines the `OPTIONS` and `DESCRIBE` answers. Status comes from `OPTIONS` when available.
fn rtsp_info(port: u16, options: Option<&Head>, describe: Option<&Head>) -> Option<RtspInfo> {
    let status = options.or(describe)?.status;
    Some(RtspInfo {
        port,
        status,
        server: options
            .into_iter()
            .chain(describe)
            .find_map(|h| h.field("server")),
        public: options.and_then(|h| h.field("public")),
        realm: describe.into_iter().chain(options).find_map(Head::realm),
    })
}

// ---------------------------------------------------------------- banners

/// Removes Telnet IAC command sequences (negotiations are never answered).
fn strip_telnet(raw: &[u8]) -> Vec<u8> {
    const IAC: u8 = 255;
    const SB: u8 = 250;
    const SE: u8 = 240;
    let mut out = Vec::with_capacity(raw.len());
    let mut i = 0;
    while i < raw.len() {
        if raw[i] != IAC {
            out.push(raw[i]);
            i += 1;
            continue;
        }
        i += match raw.get(i + 1) {
            None => break,
            Some(&SB) => {
                let rel = raw[i + 2..].windows(2).position(|w| w == [IAC, SE]);
                rel.map_or(raw.len() - i, |r| r + 4)
            }
            Some(251..=254) => 3,
            Some(_) => 2,
        };
    }
    out
}

/// First non-empty printable line of `bytes` (already free of Telnet commands).
fn first_line(bytes: &[u8]) -> Option<String> {
    String::from_utf8_lossy(bytes)
        .split(['\r', '\n'])
        .find_map(|line| {
            let printable: String = line
                .chars()
                .filter(|&c| !c.is_control() && c != '\u{FFFD}')
                .collect();
            clean(&printable, MAX_BANNER)
        })
}

fn sanitize_banner(raw: &[u8]) -> Option<String> {
    first_line(&strip_telnet(raw))
}

/// Read predicate: a complete non-empty line has arrived.
fn banner_done(raw: &[u8]) -> bool {
    let bytes = strip_telnet(raw);
    bytes
        .iter()
        .rposition(|&b| b == b'\n' || b == b'\r')
        .is_some_and(|end| first_line(&bytes[..end]).is_some())
}

/// Passively reads the greeting a server sends on connect.
async fn read_banner(mut stream: TcpStream) -> Option<String> {
    let raw = read_until(
        &mut stream,
        MAX_BANNER_RAW,
        Instant::now() + BANNER_TIMEOUT,
        banner_done,
    )
    .await;
    sanitize_banner(&raw)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;

    fn head(raw: &str) -> Head {
        parse_head(raw.as_bytes()).expect("valid head")
    }

    #[test]
    fn parses_http_response() {
        let raw = b"HTTP/1.1 401 Unauthorized\r\nServer:  App-webs/ \r\nX-Powered-By: PHP/5.4\r\n\
WWW-Authenticate: Digest qop=\"auth\", realm=\"IP Camera(C1234)\", nonce=\"x\"\r\nContent-Length: 100\r\n\r\n\
<html><head><TITLE>Cam &amp; Co&#33;</TITLE>";
        let Some(Reply::Http(h, body)) = parse_reply(raw) else {
            panic!("http")
        };
        let info = http_info(80, &h, &body);
        assert_eq!(info.status, 401);
        assert_eq!(info.server.as_deref(), Some("App-webs/"));
        assert_eq!(info.powered_by.as_deref(), Some("PHP/5.4"));
        assert_eq!(info.realm.as_deref(), Some("IP Camera(C1234)"));
        assert_eq!(info.title.as_deref(), Some("Cam & Co!"));
        assert!(info.body_head.starts_with("<html><head><title>"));
        assert!(!http_done(raw), "content-length not reached yet");
    }

    #[test]
    fn detects_rtsp_and_garbage() {
        assert!(matches!(
            parse_reply(b"RTSP/1.0 400 Bad Request\r\n\r\n"),
            Some(Reply::Rtsp)
        ));
        assert!(parse_reply(b"\x00\x01binary").is_none());
        assert!(http_done(b"SSH-2.0-x"));
        assert!(!http_done(b"HTT"));
    }

    #[test]
    fn parses_realms() {
        assert_eq!(
            parse_realm("Basic realm=\"index.html\"").as_deref(),
            Some("index.html")
        );
        assert_eq!(
            parse_realm("Digest REALM=Hikvision, nonce=1").as_deref(),
            Some("Hikvision")
        );
        assert_eq!(
            parse_realm("Digest realm=\"a\\\"b\"").as_deref(),
            Some("a\"b")
        );
        assert_eq!(parse_realm("Bearer error=x, xrealm=y"), None);
        assert_eq!(parse_realm("Basic realm=\"\""), None);
    }

    #[test]
    fn extracts_titles() {
        let body =
            b"<html><head><title lang=en>\n  Web&nbsp;Client &lt;v2&gt; &#x4E2D; &bogus; </title>";
        assert_eq!(
            extract_title(body).as_deref(),
            Some("Web Client <v2> \u{4e2d} &bogus;")
        );
        assert_eq!(
            extract_title(b"<titlebar>x</titlebar><TITLE>Ok</TITLE>").as_deref(),
            Some("Ok")
        );
        assert_eq!(extract_title(b"<title></title>"), None);
        let long = format!("<title>{}</title>", "a".repeat(300));
        assert_eq!(
            extract_title(long.as_bytes()).map(|t| t.len()),
            Some(MAX_TITLE)
        );
        assert_eq!(decode_entities("&amp&#0;&;&#65;"), "&amp&#0;&;A");
    }

    #[test]
    fn decodes_chunked_bodies() {
        let raw = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n7;ext=1\r\n<title>\r\n5\r\nLogin\r\n8\r\n</title>\r\n0\r\n\r\n";
        assert!(http_done(raw));
        let Some(Reply::Http(h, body)) = parse_reply(raw) else {
            panic!("http")
        };
        assert_eq!(body, b"<title>Login</title>");
        assert_eq!(http_info(80, &h, &body).title.as_deref(), Some("Login"));
        // Truncated: decodes what is there and asks for more.
        assert_eq!(
            decode_chunked(b"a\r\n<title>Hi"),
            (b"<title>Hi".to_vec(), false)
        );
        assert!(decode_chunked(b"zz\r\n").1);
    }

    #[test]
    fn parses_rtsp() {
        let opt = head("RTSP/1.0 200 OK\r\nCSeq: 1\r\nServer: Hipcam RealServer/V1.0\r\nPublic: OPTIONS, DESCRIBE, PLAY\r\n\r\n");
        let desc = head("RTSP/1.0 401 Unauthorized\r\nCSeq: 2\r\nWWW-Authenticate: Basic realm=\"HipcamRealServer\"\r\n\r\n");
        assert!(opt.rtsp);
        let info = rtsp_info(554, Some(&opt), Some(&desc)).expect("info");
        assert_eq!(info.status, 200);
        assert_eq!(info.server.as_deref(), Some("Hipcam RealServer/V1.0"));
        assert_eq!(info.public.as_deref(), Some("OPTIONS, DESCRIBE, PLAY"));
        assert_eq!(info.realm.as_deref(), Some("HipcamRealServer"));
        assert_eq!(
            rtsp_info(554, None, Some(&desc)).map(|i| i.status),
            Some(401)
        );
        assert!(rtsp_info(554, None, None).is_none());
        assert!(rtsp_done(b"RTSP/1.0 200 OK\r\n\r\n") && !rtsp_done(b"RTSP/1.0 200"));
    }

    #[test]
    fn sanitizes_banners() {
        let telnet =
            b"\xff\xfd\x18\xff\xfa\x18\x01\xff\xf0\xff\xfb\x01\r\nBusyBox v1.19 \x1b[0mlogin: ";
        assert_eq!(
            sanitize_banner(telnet).as_deref(),
            Some("BusyBox v1.19 [0mlogin:")
        );
        assert!(!banner_done(telnet));
        assert!(banner_done(b"220 FTP ready\r\n"));
        assert!(!banner_done(b"\r\n\r\n"));
        assert_eq!(
            sanitize_banner(b"SSH-2.0-dropbear_2019.78\r\n").as_deref(),
            Some("SSH-2.0-dropbear_2019.78")
        );
        assert_eq!(
            sanitize_banner(&[b'x'; 400]).map(|b| b.len()),
            Some(MAX_BANNER)
        );
        assert_eq!(sanitize_banner(b"\xff\xfa\x18"), None);
    }

    #[test]
    fn resolves_redirects() {
        let ip = Ipv4Addr::new(192, 168, 1, 64);
        let r = |loc| resolve_redirect(loc, ip, 80);
        assert_eq!(
            r("/doc/page/login.asp?_1#x").as_deref(),
            Some("/doc/page/login.asp?_1")
        );
        assert_eq!(r("login.htm").as_deref(), Some("/login.htm"));
        assert_eq!(r("./web/index.html").as_deref(), Some("/web/index.html"));
        assert_eq!(
            r("http://192.168.1.64/cgi/login").as_deref(),
            Some("/cgi/login")
        );
        assert_eq!(r("HTTP://192.168.1.64:80?x=1").as_deref(), Some("/?x=1"));
        assert_eq!(r("//192.168.1.64/a").as_deref(), Some("/a"));
        assert_eq!(r("http://192.168.1.64:8080/a"), None);
        assert_eq!(r("http://192.168.1.65/a"), None);
        assert_eq!(r("http://user@192.168.1.64/a"), None);
        assert_eq!(r("https://192.168.1.64/"), None);
        assert_eq!(r("javascript:alert(1)"), None);
        assert_eq!(r("/"), None);
        assert_eq!(r("/a b"), None);
        assert_eq!(
            resolve_redirect("http://192.168.1.64:8000/x", ip, 8000).as_deref(),
            Some("/x")
        );
    }

    #[test]
    fn merges_redirect_target() {
        let mut first = HttpInfo {
            status: 302,
            server: Some("App-webs/".into()),
            location: Some("/l".into()),
            ..Default::default()
        };
        let second = HttpInfo {
            status: 200,
            title: Some("Login".into()),
            body_head: "<html>".into(),
            ..Default::default()
        };
        merge_redirect(&mut first, second);
        assert_eq!(
            (
                first.status,
                first.server.as_deref(),
                first.title.as_deref()
            ),
            (302, Some("App-webs/"), Some("Login"))
        );
        assert_eq!(
            (first.location.as_deref(), first.body_head.as_str()),
            (Some("/l"), "<html>")
        );
    }

    #[test]
    fn classifies_ports() {
        assert_eq!(service_for(631), Service::Http);
        assert_eq!(service_for(8554), Service::Rtsp);
        assert_eq!(service_for(9443), Service::Tls);
        assert_eq!(service_for(37777), Service::Opaque);
        assert_eq!(service_for(23), Service::Banner);
    }

    /// Serves one canned answer per connection, chosen from the request text.
    async fn serve(listener: TcpListener, answer: fn(&str) -> Vec<u8>) {
        while let Ok((mut s, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut req = Vec::new();
                let mut buf = [0u8; 1024];
                while header_end(&req).is_none() {
                    match s.read(&mut buf).await {
                        Ok(n) if n > 0 => req.extend_from_slice(&buf[..n]),
                        _ => return,
                    }
                }
                let _ = s.write_all(&answer(&String::from_utf8_lossy(&req))).await;
            });
        }
    }

    fn fake_camera(req: &str) -> Vec<u8> {
        if req.starts_with("GET /doc/page/login.asp") {
            let body = "<html><head><title>Login</title></head><body>Web Components</body></html>";
            format!(
                "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n{body}\r\n0\r\n\r\n",
                body.len()
            )
            .into_bytes()
        } else {
            b"HTTP/1.1 302 Found\r\nServer: App-webs/\r\nLocation: /doc/page/login.asp?_1\r\nContent-Length: 0\r\n\r\n".to_vec()
        }
    }

    fn fake_rtsp(req: &str) -> Vec<u8> {
        let reply = if req.starts_with("OPTIONS rtsp://") && req.contains("CSeq: 1") {
            "RTSP/1.0 200 OK\r\nCSeq: 1\r\nServer: FakeCam RTSP\r\nPublic: OPTIONS, DESCRIBE, PLAY\r\n\r\n"
        } else if req.starts_with("DESCRIBE rtsp://") && !req.contains("Authorization") {
            "RTSP/1.0 401 Unauthorized\r\nCSeq: 2\r\nWWW-Authenticate: Digest realm=\"FakeCam\", nonce=\"1\"\r\n\r\n"
        } else {
            "RTSP/1.0 400 Bad Request\r\nCSeq: 0\r\n\r\n"
        };
        reply.as_bytes().to_vec()
    }

    async fn listen() -> (TcpListener, u16) {
        let l = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let port = l.local_addr().expect("addr").port();
        (l, port)
    }

    #[tokio::test]
    async fn probes_fake_devices() {
        let (http, http_port) = listen().await;
        let (rtsp, rtsp_port) = listen().await;
        let (closed, closed_port) = listen().await;
        drop(closed);
        tokio::spawn(serve(http, fake_camera));
        tokio::spawn(serve(rtsp, fake_rtsp));

        let started = std::time::Instant::now();
        let res = probe(
            Ipv4Addr::LOCALHOST,
            &[closed_port, rtsp_port, http_port],
            CancellationToken::new(),
        )
        .await;
        assert!(started.elapsed() < HOST_BUDGET);
        let mut expected = vec![http_port, rtsp_port];
        expected.sort_unstable();
        assert_eq!(res.open_ports, expected);

        assert_eq!(res.http.len(), 1);
        let h = &res.http[0];
        assert_eq!((h.port, h.status), (http_port, 302));
        assert_eq!(h.server.as_deref(), Some("App-webs/"));
        assert_eq!(h.location.as_deref(), Some("/doc/page/login.asp?_1"));
        assert_eq!(h.title.as_deref(), Some("Login"));
        assert!(h.body_head.contains("web components"));

        assert_eq!(res.rtsp.len(), 1);
        let r = &res.rtsp[0];
        assert_eq!((r.port, r.status), (rtsp_port, 200));
        assert_eq!(r.server.as_deref(), Some("FakeCam RTSP"));
        assert_eq!(r.public.as_deref(), Some("OPTIONS, DESCRIBE, PLAY"));
        assert_eq!(r.realm.as_deref(), Some("FakeCam"));
    }

    #[tokio::test]
    async fn reads_banner_and_honours_cancel() {
        let (l, port) = listen().await;
        tokio::spawn(async move {
            while let Ok((mut s, _)) = l.accept().await {
                let _ = s
                    .write_all(b"\xff\xfb\x01220 ProFTPD Server ready.\r\n")
                    .await;
                tokio::time::sleep(Duration::from_secs(3)).await;
            }
        });
        let start = Instant::now();
        let plan = Plan {
            connect_by: start + SCAN_BUDGET,
            services_by: start + HOST_BUDGET,
        };
        let got = probe_port(Ipv4Addr::LOCALHOST, port, Service::Banner, plan).await;
        assert!(
            matches!(got, Some((p, Detail::Banner(ref b))) if p == port && b == "220 ProFTPD Server ready.")
        );
        assert!(
            start.elapsed() < BANNER_TIMEOUT,
            "complete line ends the read early"
        );

        let cancel = CancellationToken::new();
        cancel.cancel();
        let started = std::time::Instant::now();
        let res = probe(Ipv4Addr::LOCALHOST, &[port], cancel).await;
        assert!(res.open_ports.is_empty() && started.elapsed() < Duration::from_millis(200));
    }
}
