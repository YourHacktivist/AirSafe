//! Multicast discovery: mDNS / DNS-SD, SSDP / UPnP and ONVIF WS-Discovery, plus reverse DNS.
//!
//! Each protocol uses its own UDP socket bound to `iface.ip:0`: an ephemeral port, never 5353,
//! 1900 or 3702, so it neither clashes with the OS responders nor triggers a firewall prompt.
//! Devices answer by unicast to that port. The only TCP traffic is a plain `GET` of the UPnP
//! description URL a device announced for itself; nothing is ever written to a device.

use crate::model::{DiscoveryInfo, MdnsService, NetIface, OnvifInfo, UpnpInfo};
use simple_dns::rdata::RData;
use simple_dns::{Label, Name, Packet, PacketFlag, Question, ResourceRecord, CLASS, QCLASS, QTYPE, TYPE};
use socket2::{Domain, Protocol, Socket, Type};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpStream, UdpSocket};
use tokio::task::JoinSet;
use tokio::time::{sleep_until, timeout_at, Instant, MissedTickBehavior};
use tokio_util::sync::CancellationToken;

const MDNS_GROUP: SocketAddrV4 = SocketAddrV4::new(Ipv4Addr::new(224, 0, 0, 251), 5353);
const SSDP_GROUP: SocketAddrV4 = SocketAddrV4::new(Ipv4Addr::new(239, 255, 255, 250), 1900);
const WSD_GROUP: SocketAddrV4 = SocketAddrV4::new(Ipv4Addr::new(239, 255, 255, 250), 3702);

/// Every query is sent twice, this far apart (UDP loss).
const RESEND_AFTER: Duration = Duration::from_secs(1);
/// Upper bound on the listen window, whatever the caller asks.
const MAX_LISTEN: Duration = Duration::from_secs(60);
/// Receive buffer: mDNS allows datagrams up to 9000 bytes.
const RECV_BUF: usize = 9216;
/// Datagrams handled per protocol; later ones are ignored.
const MAX_PACKETS: usize = 2048;
/// Consecutive socket errors after which a protocol gives up.
const MAX_SOCK_ERRORS: u32 = 32;
/// Distinct IPs kept per protocol.
const MAX_HOSTS: usize = 1024;
/// Length cap (in chars) of any stored string.
const MAX_TEXT: usize = 512;
/// Cap on list-like fields of one host (names, services, UPnP entries, ONVIF values).
const MAX_ITEMS: usize = 32;

/// Delay between two mDNS send passes (initial queries, retries and follow-ups).
const MDNS_TICK: Duration = Duration::from_millis(250);
/// No new mDNS query is sent when less than this is left before the deadline.
const MDNS_MIN_ANSWER_TIME: Duration = Duration::from_millis(200);
/// Total mDNS queries sent per scan.
const MDNS_MAX_QUERIES: usize = 400;
/// mDNS queries sent per tick.
const MDNS_MAX_PER_TICK: usize = 48;
/// Records of each kind kept in the mDNS store.
const MDNS_MAX_RECORDS: usize = 1024;
/// Service types learned from enumeration that are queried on top of the fixed list.
const MDNS_MAX_EXTRA_TYPES: usize = 64;
/// TXT entries kept per service.
const MDNS_MAX_TXT: usize = 64;
const MDNS_ENUM: &str = "_services._dns-sd._udp.local";
/// Service types always queried.
const MDNS_SERVICES: &[&str] = &[
    "_http._tcp",
    "_rtsp._tcp",
    "_hap._tcp",
    "_homekit._tcp",
    "_airplay._tcp",
    "_raop._tcp",
    "_googlecast._tcp",
    "_ipp._tcp",
    "_ipps._tcp",
    "_printer._tcp",
    "_pdl-datastream._tcp",
    "_scanner._tcp",
    "_smb._tcp",
    "_afpovertcp._tcp",
    "_device-info._tcp",
    "_companion-link._tcp",
    "_sleep-proxy._udp",
    "_spotify-connect._tcp",
    "_sonos._tcp",
    "_hue._tcp",
    "_amzn-wplay._tcp",
    "_axis-video._tcp",
    "_workstation._tcp",
    "_matter._tcp",
    "_matterc._udp",
    "_meshcop._udp",
    "_ssh._tcp",
    "_sftp-ssh._tcp",
    "_nvstream_dbd._tcp",
    "_miio._udp",
    "_axis-nvr._tcp",
    "_vapix-http._tcp",
    "_amazonecho-remote._tcp",
];

const SSDP_SEARCH: &str = "M-SEARCH * HTTP/1.1\r\n\
HOST: 239.255.255.250:1900\r\n\
MAN: \"ssdp:discover\"\r\n\
MX: 2\r\n\
ST: ssdp:all\r\n\
USER-AGENT: AirSafe/2.0 UPnP/1.1 AirSafe/2.0\r\n\r\n";
/// Description fetches running at the same time.
const FETCH_PARALLEL: usize = 6;
/// Description fetches per scan.
const MAX_FETCHES: usize = 48;
/// Timeout of one description fetch (connect + request + response).
const FETCH_TIMEOUT: Duration = Duration::from_secs(2);
/// How long fetches still in flight may run after the listen window.
const FETCH_GRACE: Duration = Duration::from_secs(2);
/// Response size cap (headers + body).
const MAX_HTTP: usize = 64 * 1024;

/// Timeout of one reverse DNS lookup.
const RDNS_TIMEOUT: Duration = Duration::from_millis(1500);

/* ------------------------------------------------------------------ */
/* Public API                                                          */
/* ------------------------------------------------------------------ */

/// Queries the three protocols on `iface`, listens for `listen`, and returns what each IP announced.
pub async fn discover(
    iface: &NetIface,
    listen: Duration,
    cancel: CancellationToken,
) -> HashMap<Ipv4Addr, DiscoveryInfo> {
    let subnet = Subnet::new(iface.ip, iface.prefix);
    let deadline = Instant::now() + listen.min(MAX_LISTEN);
    let (mdns, upnp, onvif) = tokio::join!(
        run_mdns(iface.ip, subnet, deadline, &cancel),
        run_ssdp(iface.ip, subnet, deadline, &cancel),
        run_onvif(iface.ip, subnet, deadline, &cancel),
    );
    let mut out = mdns.into_info(&subnet);
    for (ip, list) in upnp {
        out.entry(ip).or_default().upnp = list;
    }
    for (ip, info) in onvif {
        out.entry(ip).or_default().onvif = Some(info);
    }
    out
}

/// Host name registered for `ip` in the local DNS (usually the box's DHCP table).
pub async fn reverse_dns(ip: Ipv4Addr) -> Option<String> {
    let lookup = tokio::task::spawn_blocking(move || dns_lookup::lookup_addr(&IpAddr::V4(ip)));
    let name = tokio::time::timeout(RDNS_TIMEOUT, lookup).await.ok()?.ok()?.ok()?;
    clean_rdns(&name, ip)
}

/// Rejects answers that only echo the IP; strips the trailing dot.
fn clean_rdns(name: &str, ip: Ipv4Addr) -> Option<String> {
    let name = name.trim().trim_end_matches('.');
    if name.is_empty() || name == ip.to_string() || name.len() > 253 || name.chars().any(char::is_control) {
        return None;
    }
    Some(name.to_string())
}

/* ------------------------------------------------------------------ */
/* Shared helpers                                                      */
/* ------------------------------------------------------------------ */

/// The interface's IPv4 subnet; only private hosts other than ourselves belong to it.
#[derive(Debug, Clone, Copy)]
struct Subnet {
    net: u32,
    mask: u32,
    own: Ipv4Addr,
}

impl Subnet {
    fn new(ip: Ipv4Addr, prefix: u8) -> Self {
        let mask = u32::MAX.checked_shl(32 - u32::from(prefix.min(32))).unwrap_or(0);
        Self { net: u32::from(ip) & mask, mask, own: ip }
    }

    fn contains(&self, ip: Ipv4Addr) -> bool {
        let v = u32::from(ip);
        if !crate::netinfo::is_private(ip) || ip == self.own || v & self.mask != self.net {
            return false;
        }
        // Network and broadcast addresses are not hosts, except on /31 and /32.
        self.mask >= 0xFFFF_FFFE || (v != self.net && v != self.net | !self.mask)
    }
}

/// UDP socket on `local:0` sending multicast through `local` with TTL 1.
fn multicast_socket(local: Ipv4Addr) -> std::io::Result<UdpSocket> {
    let sock = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    sock.set_nonblocking(true)?;
    sock.set_multicast_if_v4(&local)?;
    sock.set_multicast_ttl_v4(1)?;
    // Best effort: our own responders have nothing to tell us.
    let _ = sock.set_multicast_loop_v4(false);
    sock.bind(&SocketAddrV4::new(local, 0).into())?;
    UdpSocket::from_std(sock.into())
}

/// Trims, drops control characters and caps the length; `None` when nothing is left.
fn clean(s: &str) -> Option<String> {
    let out: String = s
        .trim()
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(MAX_TEXT)
        .collect();
    let out = out.trim();
    (!out.is_empty()).then(|| out.to_string())
}

fn push_unique(list: &mut Vec<String>, value: String) {
    if list.len() < MAX_ITEMS && !list.contains(&value) {
        list.push(value);
    }
}

/// Non-cryptographic random number (query IDs, message IDs).
fn random_u64() -> u64 {
    use std::hash::{BuildHasher, RandomState};
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let t = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    RandomState::new().hash_one((n, t))
}

/// Random (version 4) UUID, lowercase hyphenated.
fn new_uuid() -> String {
    let mut bytes = [0u8; 16];
    bytes[..8].copy_from_slice(&random_u64().to_le_bytes());
    bytes[8..].copy_from_slice(&random_u64().to_le_bytes());
    uuid::Builder::from_random_bytes(bytes).into_uuid().hyphenated().to_string()
}

/// Outcome of one `recv_from` for the receive loops.
enum Recv<'a> {
    Packet(Ipv4Addr, &'a [u8]),
    Skip,
    Fatal,
}

/// Classifies a `recv_from` result; counts errors so a broken socket cannot spin forever.
fn classify<'a>(r: std::io::Result<(usize, SocketAddr)>, buf: &'a [u8], packets: &mut usize, errors: &mut u32) -> Recv<'a> {
    match r {
        Ok((n, SocketAddr::V4(from))) => {
            *errors = 0;
            if *packets >= MAX_PACKETS {
                return Recv::Skip;
            }
            *packets += 1;
            match buf.get(..n) {
                Some(data) => Recv::Packet(*from.ip(), data),
                None => Recv::Skip,
            }
        }
        Ok(_) => Recv::Skip,
        // Windows reports ICMP "port unreachable" as WSAECONNRESET on the next receive: harmless.
        Err(_) => {
            *errors += 1;
            if *errors >= MAX_SOCK_ERRORS {
                Recv::Fatal
            } else {
                Recv::Skip
            }
        }
    }
}

/* ------------------------------------------------------------------ */
/* mDNS / DNS-SD                                                       */
/* ------------------------------------------------------------------ */

/// A DNS name as raw label bytes (instance labels may hold dots, spaces and UTF-8).
#[derive(Debug, Clone, PartialEq, Eq)]
struct DnsName(Vec<Vec<u8>>);

impl DnsName {
    fn from_name(name: &Name<'_>) -> Self {
        Self(name.get_labels().iter().map(|l| l.as_ref().to_vec()).collect())
    }

    /// From dotted text without escapes (our own constants).
    fn from_text(text: &str) -> Self {
        Self(text.split('.').filter(|l| !l.is_empty()).map(|l| l.as_bytes().to_vec()).collect())
    }

    /// Case-insensitive identity, with dots inside labels escaped.
    fn key(&self) -> String {
        let mut out = String::new();
        for (i, label) in self.0.iter().enumerate() {
            if i > 0 {
                out.push('.');
            }
            for c in String::from_utf8_lossy(label).chars() {
                if c == '.' || c == '\\' {
                    out.push('\\');
                }
                out.extend(c.to_lowercase());
            }
        }
        out
    }

    /// Human form, e.g. `Galaxy-S21.local`.
    fn text(&self) -> String {
        self.0.iter().map(|l| String::from_utf8_lossy(l)).collect::<Vec<_>>().join(".")
    }

    /// `_hap._tcp` when the name is a DNS-SD service type such as `_hap._tcp.local`.
    fn service_type(&self) -> Option<String> {
        let [svc, proto, domain] = self.0.as_slice() else { return None };
        let svc = std::str::from_utf8(svc).ok()?;
        let proto = std::str::from_utf8(proto).ok()?.to_ascii_lowercase();
        let ok = svc.len() > 1
            && svc.starts_with('_')
            && svc.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
            && (proto == "_tcp" || proto == "_udp")
            && domain.eq_ignore_ascii_case(b"local");
        ok.then(|| format!("{}.{proto}", svc.to_ascii_lowercase()))
    }

    /// True when `self` is `<instance>.<service>`.
    fn is_instance_of(&self, service: &DnsName) -> bool {
        self.0.len() == service.0.len() + 1
            && self.0.iter().skip(1).zip(&service.0).all(|(a, b)| a.eq_ignore_ascii_case(b))
    }

    fn first_label(&self) -> String {
        self.0.first().map(|l| String::from_utf8_lossy(l).into_owned()).unwrap_or_default()
    }

    fn is_wire_valid(&self) -> bool {
        !self.0.is_empty()
            && self.0.iter().all(|l| !l.is_empty() && l.len() <= 63)
            && self.0.iter().map(|l| l.len() + 1).sum::<usize>() < 255
    }
}

/// Record types we query.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Qt {
    Ptr,
    Srv,
    Txt,
    A,
}

impl Qt {
    fn dns_type(self) -> TYPE {
        match self {
            Qt::Ptr => TYPE::PTR,
            Qt::Srv => TYPE::SRV,
            Qt::Txt => TYPE::TXT,
            Qt::A => TYPE::A,
        }
    }
}

/// A legacy unicast query (RFC 6762 section 6.7) for one name.
fn mdns_query(name: &DnsName, qt: Qt) -> Option<Vec<u8>> {
    if !name.is_wire_valid() {
        return None;
    }
    let labels: Vec<Label<'_>> = name.0.iter().map(|l| Label::new_unchecked(l.as_slice())).collect();
    let mut packet = Packet::new_query((random_u64() & 0xFFFF) as u16);
    packet.questions.push(Question::new(
        Name::new_with_labels(&labels),
        QTYPE::TYPE(qt.dns_type()),
        QCLASS::CLASS(CLASS::IN),
        false,
    ));
    packet.build_bytes_vec().ok()
}

/// The records of an mDNS response we care about.
#[derive(Debug, Clone, PartialEq)]
enum MdnsRecord {
    Ptr { owner: DnsName, target: DnsName },
    Srv { owner: DnsName, target: DnsName, port: u16 },
    Txt { owner: DnsName, txt: BTreeMap<String, String> },
    A { owner: DnsName, addr: Ipv4Addr },
}

/// Answer and additional records of an mDNS response; empty for queries and garbage.
fn parse_mdns(data: &[u8]) -> Vec<MdnsRecord> {
    let Ok(packet) = Packet::parse(data) else { return Vec::new() };
    if !packet.has_flags(PacketFlag::RESPONSE) {
        return Vec::new();
    }
    packet.answers.iter().chain(&packet.additional_records).filter_map(mdns_record).collect()
}

fn mdns_record(rr: &ResourceRecord<'_>) -> Option<MdnsRecord> {
    let owner = DnsName::from_name(&rr.name);
    Some(match &rr.rdata {
        RData::PTR(p) => MdnsRecord::Ptr { owner, target: DnsName::from_name(&p.0) },
        RData::SRV(s) => MdnsRecord::Srv { owner, target: DnsName::from_name(&s.target), port: s.port },
        RData::A(a) => MdnsRecord::A { owner, addr: Ipv4Addr::from(a.address) },
        RData::TXT(t) => {
            let mut txt = BTreeMap::new();
            for (key, value) in t.iter_raw() {
                if txt.len() >= MDNS_MAX_TXT {
                    break;
                }
                // Keys are case-insensitive; the first occurrence wins (RFC 6763 section 6.4).
                let Some(key) = clean(&String::from_utf8_lossy(key).to_lowercase()) else { continue };
                let value = value.map(|v| clean(&String::from_utf8_lossy(v)).unwrap_or_default()).unwrap_or_default();
                txt.entry(key).or_insert(value);
            }
            MdnsRecord::Txt { owner, txt }
        }
        _ => return None,
    })
}

/// Everything learned over mDNS, keyed by lowercase name.
#[derive(Debug, Default)]
struct MdnsStore {
    /// `(service type, instance)` pairs from PTR records.
    ptrs: Vec<(DnsName, DnsName)>,
    ptr_keys: HashSet<String>,
    /// Service types announced through `_services._dns-sd._udp.local`.
    enumerated: Vec<DnsName>,
    /// Instance -> (target host, port).
    srv: HashMap<String, (DnsName, u16)>,
    txt: HashMap<String, BTreeMap<String, String>>,
    /// Host -> (owner name, addresses).
    a: HashMap<String, (DnsName, Vec<Ipv4Addr>)>,
    /// Instance -> source IP of the first packet that mentioned it.
    origin: HashMap<String, Ipv4Addr>,
}

impl MdnsStore {
    fn ingest(&mut self, src: Ipv4Addr, records: Vec<MdnsRecord>) {
        let enum_key = DnsName::from_text(MDNS_ENUM).key();
        for record in records {
            match record {
                MdnsRecord::Ptr { owner, target } => {
                    if owner.key() == enum_key {
                        if target.service_type().is_some()
                            && self.enumerated.len() < MDNS_MAX_EXTRA_TYPES
                            && !self.enumerated.iter().any(|t| t.key() == target.key())
                        {
                            self.enumerated.push(target);
                        }
                    } else if owner.service_type().is_some() && target.is_instance_of(&owner) {
                        let key = target.key();
                        if self.ptrs.len() < MDNS_MAX_RECORDS && self.ptr_keys.insert(format!("{}\0{key}", owner.key())) {
                            self.ptrs.push((owner, target));
                        }
                        if self.origin.len() < MDNS_MAX_RECORDS {
                            self.origin.entry(key).or_insert(src);
                        }
                    }
                }
                MdnsRecord::Srv { owner, target, port } => {
                    let key = owner.key();
                    if self.srv.len() < MDNS_MAX_RECORDS || self.srv.contains_key(&key) {
                        if self.origin.len() < MDNS_MAX_RECORDS {
                            self.origin.entry(key.clone()).or_insert(src);
                        }
                        self.srv.insert(key, (target, port));
                    }
                }
                MdnsRecord::Txt { owner, txt } => {
                    let key = owner.key();
                    if self.txt.len() < MDNS_MAX_RECORDS || self.txt.contains_key(&key) {
                        let slot = self.txt.entry(key).or_default();
                        if slot.is_empty() {
                            *slot = txt;
                        }
                    }
                }
                MdnsRecord::A { owner, addr } => {
                    let key = owner.key();
                    if self.a.len() < MDNS_MAX_RECORDS || self.a.contains_key(&key) {
                        let (_, addrs) = self.a.entry(key).or_insert_with(|| (owner, Vec::new()));
                        if addrs.len() < 8 && !addrs.contains(&addr) {
                            addrs.push(addr);
                        }
                    }
                }
            }
        }
    }

    /// Queries still useful: the fixed service list, enumeration, learned types, missing SRV/TXT/A.
    fn wanted(&self, base: &[DnsName]) -> Vec<(DnsName, Qt)> {
        let mut out: Vec<(DnsName, Qt)> = base.iter().map(|n| (n.clone(), Qt::Ptr)).collect();
        let mut seen: HashSet<String> = base.iter().map(DnsName::key).collect();
        for t in &self.enumerated {
            if seen.insert(t.key()) {
                out.push((t.clone(), Qt::Ptr));
            }
        }
        let mut seen: HashSet<(String, Qt)> = HashSet::new();
        for (_, inst) in &self.ptrs {
            let key = inst.key();
            if !self.srv.contains_key(&key) && seen.insert((key.clone(), Qt::Srv)) {
                out.push((inst.clone(), Qt::Srv));
            }
            if !self.txt.contains_key(&key) && seen.insert((key, Qt::Txt)) {
                out.push((inst.clone(), Qt::Txt));
            }
        }
        for (target, _) in self.srv.values() {
            let key = target.key();
            if !self.a.contains_key(&key) && seen.insert((key, Qt::A)) {
                out.push((target.clone(), Qt::A));
            }
        }
        out
    }

    /// Resolves PTR -> SRV -> TXT -> A into per-IP host names and services.
    fn into_info(self, subnet: &Subnet) -> HashMap<Ipv4Addr, DiscoveryInfo> {
        let mut out: HashMap<Ipv4Addr, DiscoveryInfo> = HashMap::new();
        for (owner, addrs) in self.a.values() {
            for ip in addrs.iter().copied().filter(|ip| subnet.contains(*ip)) {
                if out.len() < MAX_HOSTS || out.contains_key(&ip) {
                    if let Some(name) = clean(&owner.text()) {
                        push_unique(&mut out.entry(ip).or_default().mdns_names, name);
                    }
                }
            }
        }
        for (stype, inst) in &self.ptrs {
            let Some(service) = stype.service_type() else { continue };
            let key = inst.key();
            let (port, mut ips) = match self.srv.get(&key) {
                Some((target, port)) => {
                    let ips = self.a.get(&target.key()).map(|(_, v)| v.clone()).unwrap_or_default();
                    (*port, ips)
                }
                None => (0, Vec::new()),
            };
            ips.retain(|ip| subnet.contains(*ip));
            if ips.is_empty() {
                ips.extend(self.origin.get(&key).copied().filter(|ip| subnet.contains(*ip)));
            }
            let instance = clean(&inst.first_label()).unwrap_or_default();
            let txt = self.txt.get(&key).cloned().unwrap_or_default();
            for ip in ips {
                if out.len() >= MAX_HOSTS && !out.contains_key(&ip) {
                    continue;
                }
                let services = &mut out.entry(ip).or_default().mdns_services;
                let dup = services.iter().any(|s| s.service == service && s.instance == instance);
                if !dup && services.len() < MAX_ITEMS * 2 {
                    services.push(MdnsService { service: service.clone(), instance: instance.clone(), port, txt: txt.clone() });
                }
            }
        }
        out
    }
}

async fn run_mdns(local: Ipv4Addr, subnet: Subnet, deadline: Instant, cancel: &CancellationToken) -> MdnsStore {
    let mut store = MdnsStore::default();
    let Ok(sock) = multicast_socket(local) else { return store };
    let base: Vec<DnsName> = std::iter::once(MDNS_ENUM.to_string())
        .chain(MDNS_SERVICES.iter().map(|s| format!("{s}.local")))
        .map(|s| DnsName::from_text(&s))
        .collect();
    // (name key, type) -> (times asked, last time).
    let mut asked: HashMap<(String, Qt), (u8, Instant)> = HashMap::new();
    let mut sent = 0usize;
    let mut buf = vec![0u8; RECV_BUF];
    let (mut packets, mut errors) = (0usize, 0u32);
    let mut tick = tokio::time::interval(MDNS_TICK);
    tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            biased;
            _ = cancel.cancelled() => break,
            _ = sleep_until(deadline) => break,
            r = sock.recv_from(&mut buf) => match classify(r, &buf, &mut packets, &mut errors) {
                Recv::Packet(src, data) if subnet.contains(src) => store.ingest(src, parse_mdns(data)),
                Recv::Fatal => break,
                _ => {}
            },
            _ = tick.tick() => {
                let now = Instant::now();
                if deadline.saturating_duration_since(now) < MDNS_MIN_ANSWER_TIME {
                    continue;
                }
                let mut this_tick = 0;
                for (name, qt) in store.wanted(&base) {
                    if sent >= MDNS_MAX_QUERIES || this_tick >= MDNS_MAX_PER_TICK {
                        break;
                    }
                    let slot = asked.entry((name.key(), qt)).or_insert((0, now));
                    let due = slot.0 == 0 || (slot.0 == 1 && now.duration_since(slot.1) >= RESEND_AFTER);
                    if !due {
                        continue;
                    }
                    *slot = (slot.0 + 1, now);
                    if let Some(bytes) = mdns_query(&name, qt) {
                        let _ = sock.send_to(&bytes, MDNS_GROUP).await;
                        sent += 1;
                        this_tick += 1;
                    }
                }
            }
        }
    }
    store
}

/* ------------------------------------------------------------------ */
/* SSDP / UPnP                                                         */
/* ------------------------------------------------------------------ */

/// Headers of one M-SEARCH response.
#[derive(Debug, Default, Clone, PartialEq)]
struct SsdpResponse {
    server: Option<String>,
    st: Option<String>,
    usn: Option<String>,
    location: Option<String>,
}

/// Parses an `HTTP/1.1 200 OK` M-SEARCH response; `None` for anything else.
fn parse_ssdp(data: &[u8]) -> Option<SsdpResponse> {
    let text = String::from_utf8_lossy(data.get(..data.len().min(8192))?);
    let mut lines = text.split('\n').map(|l| l.trim_end_matches('\r'));
    let mut status = lines.next()?.split_whitespace();
    let version = status.next()?;
    if !version.to_ascii_uppercase().starts_with("HTTP/1.") || status.next()? != "200" {
        return None;
    }
    let mut r = SsdpResponse::default();
    for line in lines {
        if line.trim().is_empty() {
            break;
        }
        let Some((name, value)) = line.split_once(':') else { continue };
        let slot = match name.trim().to_ascii_lowercase().as_str() {
            "server" => &mut r.server,
            "st" => &mut r.st,
            "usn" => &mut r.usn,
            "location" => &mut r.location,
            _ => continue,
        };
        if slot.is_none() {
            *slot = clean(value);
        }
    }
    Some(r)
}

/// How informative an ST value is: a device type beats a service type, the root device, a UUID.
fn st_rank(st: &str) -> u8 {
    let st = st.to_ascii_lowercase();
    if st.contains(":device:") {
        3
    } else if st.starts_with("urn:") {
        2
    } else if st == "upnp:rootdevice" {
        1
    } else {
        0
    }
}

/// Folds a response into the host's entries: one per LOCATION, or per SERVER without LOCATION.
fn merge_ssdp(list: &mut Vec<UpnpInfo>, r: SsdpResponse) {
    if r.location.is_none() && r.server.is_none() {
        return;
    }
    // Without ST, the type is the part of the USN after "::".
    let st = r.st.or_else(|| r.usn.as_deref().and_then(|u| u.split_once("::")).and_then(|(_, t)| clean(t)));
    let pos = list.iter().position(|u| match &r.location {
        Some(loc) => u.location.as_ref() == Some(loc),
        None => u.location.is_none() && u.server == r.server,
    });
    let entry = match pos {
        Some(i) => &mut list[i],
        None if list.len() < MAX_ITEMS => {
            list.push(UpnpInfo { location: r.location, ..Default::default() });
            let last = list.len() - 1;
            &mut list[last]
        }
        None => return,
    };
    if entry.server.is_none() {
        entry.server = r.server;
    }
    // Keep every type seen (best ranked first, space separated): the signature rules look
    // for service types such as DigitalSecurityCamera that a device type would hide.
    if let Some(st) = st {
        entry.st = Some(match entry.st.take() {
            None => st,
            Some(old) if old.split(' ').any(|t| t == st) => old,
            Some(old) if old.len() + st.len() > 1024 => old,
            Some(old) if old.split(' ').next().is_some_and(|best| st_rank(&st) > st_rank(best)) => format!("{st} {old}"),
            Some(old) => format!("{old} {st}"),
        });
    }
}

/// `(host, port, path)` of an `http://a.b.c.d[:port]/path` URL; `None` for anything else.
fn parse_location(url: &str) -> Option<(Ipv4Addr, u16, String)> {
    let url = url.trim();
    let scheme = url.get(..7)?;
    if !scheme.eq_ignore_ascii_case("http://") {
        return None;
    }
    let rest = url.get(7..)?;
    let (authority, path) = match rest.find(['/', '?', '#']) {
        Some(i) => (rest.get(..i)?, rest.get(i..)?),
        None => (rest, "/"),
    };
    if authority.contains('@') {
        return None;
    }
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) => (h, p.parse::<u16>().ok()?),
        None => (authority, 80),
    };
    let ip: Ipv4Addr = host.parse().ok()?;
    let path = path.split('#').next().unwrap_or("/");
    let path = if path.starts_with('/') { path.to_string() } else { format!("/{path}") };
    let safe = path.len() <= 2048 && path.bytes().all(|b| b > 0x20 && b != 0x7F);
    (port != 0 && safe).then_some((ip, port, path))
}

/// Fields of a UPnP device description.
#[derive(Debug, Default, Clone, PartialEq)]
struct UpnpDesc {
    device_type: Option<String>,
    friendly_name: Option<String>,
    manufacturer: Option<String>,
    model_name: Option<String>,
    model_number: Option<String>,
}

impl UpnpDesc {
    fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    fn apply(self, u: &mut UpnpInfo) {
        u.device_type = u.device_type.take().or(self.device_type);
        u.friendly_name = u.friendly_name.take().or(self.friendly_name);
        u.manufacturer = u.manufacturer.take().or(self.manufacturer);
        u.model_name = u.model_name.take().or(self.model_name);
        u.model_number = u.model_number.take().or(self.model_number);
    }
}

/// Extracts the root device's fields (they come first in document order).
fn parse_upnp_description(xml: &str) -> UpnpDesc {
    UpnpDesc {
        device_type: xml_text(xml, "deviceType"),
        friendly_name: xml_text(xml, "friendlyName"),
        manufacturer: xml_text(xml, "manufacturer"),
        model_name: xml_text(xml, "modelName"),
        model_number: xml_text(xml, "modelNumber"),
    }
}

/// Status line and framing of an HTTP response.
#[derive(Debug, PartialEq)]
struct HttpHead {
    status: u16,
    chunked: bool,
    content_length: Option<usize>,
    body_start: usize,
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

fn parse_http_head(raw: &[u8]) -> Option<HttpHead> {
    let (head_len, sep) = match (find(raw, b"\r\n\r\n"), find(raw, b"\n\n")) {
        (Some(a), Some(b)) if b < a => (b, 2),
        (Some(a), _) => (a, 4),
        (None, Some(b)) => (b, 2),
        (None, None) => return None,
    };
    let head = String::from_utf8_lossy(raw.get(..head_len)?);
    let mut lines = head.lines();
    let mut status = lines.next()?.split_whitespace();
    if !status.next()?.to_ascii_uppercase().starts_with("HTTP/1.") {
        return None;
    }
    let status: u16 = status.next()?.parse().ok()?;
    let (mut chunked, mut content_length) = (false, None);
    for line in lines {
        let Some((name, value)) = line.split_once(':') else { continue };
        match name.trim().to_ascii_lowercase().as_str() {
            "transfer-encoding" => chunked |= value.to_ascii_lowercase().contains("chunked"),
            "content-length" => content_length = value.trim().parse().ok(),
            _ => {}
        }
    }
    Some(HttpHead { status, chunked, content_length, body_start: head_len + sep })
}

/// Decodes a chunked body, tolerating truncation; the flag is true once the last chunk was seen.
fn decode_chunked(mut data: &[u8]) -> (Vec<u8>, bool) {
    let mut out = Vec::new();
    loop {
        let Some(eol) = find(data, b"\r\n") else { return (out, false) };
        let line = String::from_utf8_lossy(&data[..eol]);
        let size = line.split(';').next().unwrap_or_default().trim();
        let Ok(size) = usize::from_str_radix(size, 16) else { return (out, false) };
        data = &data[eol + 2..];
        if size == 0 {
            return (out, true);
        }
        if data.len() < size {
            out.extend_from_slice(data);
            return (out, false);
        }
        out.extend_from_slice(&data[..size]);
        data = &data[size..];
        data = data.strip_prefix(b"\r\n").unwrap_or(data);
    }
}

/// Body of a 2xx response, decoded; `complete` tells whether all of it arrived.
fn http_body(raw: &[u8]) -> Option<(Vec<u8>, bool)> {
    let head = parse_http_head(raw)?;
    if !(200..300).contains(&head.status) {
        return None;
    }
    let body = raw.get(head.body_start..).unwrap_or_default();
    Some(if head.chunked {
        decode_chunked(body)
    } else if let Some(len) = head.content_length {
        (body[..len.min(body.len())].to_vec(), body.len() >= len)
    } else {
        (body.to_vec(), false)
    })
}

/// Minimal `GET` with a total timeout and a size cap; returns the body of a 2xx answer.
async fn http_get(ip: Ipv4Addr, port: u16, path: &str) -> Option<Vec<u8>> {
    let deadline = Instant::now() + FETCH_TIMEOUT;
    let mut stream = timeout_at(deadline, TcpStream::connect(SocketAddrV4::new(ip, port))).await.ok()?.ok()?;
    let host = if port == 80 { ip.to_string() } else { format!("{ip}:{port}") };
    let request = format!(
        "GET {path} HTTP/1.1\r\nHost: {host}\r\nUser-Agent: AirSafe/2.0 UPnP/1.1\r\nAccept: text/xml, application/xml, */*\r\nConnection: close\r\n\r\n"
    );
    timeout_at(deadline, stream.write_all(request.as_bytes())).await.ok()?.ok()?;
    let mut raw = Vec::with_capacity(8192);
    let mut chunk = [0u8; 4096];
    while raw.len() < MAX_HTTP {
        match timeout_at(deadline, stream.read(&mut chunk)).await {
            Ok(Ok(n)) if n > 0 => {
                let take = n.min(MAX_HTTP - raw.len());
                raw.extend_from_slice(&chunk[..take]);
                if http_body(&raw).is_some_and(|(_, complete)| complete) {
                    break;
                }
            }
            // EOF, error or timeout: use what arrived.
            _ => break,
        }
    }
    http_body(&raw).map(|(body, _)| body)
}

/// Fetches and parses the description at `location`, which must be hosted by `ip` itself.
async fn fetch_description(ip: Ipv4Addr, location: &str) -> Option<UpnpDesc> {
    let (host, port, path) = parse_location(location)?;
    if host != ip {
        return None;
    }
    let body = http_get(ip, port, &path).await?;
    let desc = parse_upnp_description(&String::from_utf8_lossy(&body));
    (!desc.is_empty()).then_some(desc)
}

async fn run_ssdp(
    local: Ipv4Addr,
    subnet: Subnet,
    deadline: Instant,
    cancel: &CancellationToken,
) -> HashMap<Ipv4Addr, Vec<UpnpInfo>> {
    let mut hosts: HashMap<Ipv4Addr, Vec<UpnpInfo>> = HashMap::new();
    let Ok(sock) = multicast_socket(local) else { return hosts };
    let hard_deadline = deadline + FETCH_GRACE;
    let mut queue: VecDeque<(Ipv4Addr, String)> = VecDeque::new();
    let mut requested: HashSet<String> = HashSet::new();
    let mut jobs: JoinSet<(Ipv4Addr, String, Option<UpnpDesc>)> = JoinSet::new();
    let (mut next_send, mut sends_left) = (Instant::now(), 2u8);
    let mut buf = vec![0u8; RECV_BUF];
    let (mut packets, mut errors) = (0usize, 0u32);
    let mut listening = true;
    loop {
        while jobs.len() < FETCH_PARALLEL {
            let Some((ip, location)) = queue.pop_front() else { break };
            jobs.spawn(async move {
                let desc = fetch_description(ip, &location).await;
                (ip, location, desc)
            });
        }
        listening &= Instant::now() < deadline;
        if !listening && jobs.is_empty() {
            break;
        }
        tokio::select! {
            biased;
            _ = cancel.cancelled() => break,
            _ = sleep_until(hard_deadline) => break,
            Some(done) = jobs.join_next(), if !jobs.is_empty() => {
                if let Ok((ip, location, Some(desc))) = done {
                    if let Some(u) = hosts.get_mut(&ip).and_then(|l| l.iter_mut().find(|u| u.location.as_deref() == Some(location.as_str()))) {
                        desc.apply(u);
                    }
                }
            }
            _ = sleep_until(next_send), if listening && sends_left > 0 => {
                let _ = sock.send_to(SSDP_SEARCH.as_bytes(), SSDP_GROUP).await;
                sends_left -= 1;
                next_send = Instant::now() + RESEND_AFTER;
            }
            r = sock.recv_from(&mut buf), if listening => match classify(r, &buf, &mut packets, &mut errors) {
                Recv::Packet(ip, data) if subnet.contains(ip) => {
                    let Some(resp) = parse_ssdp(data) else { continue };
                    if hosts.len() >= MAX_HOSTS && !hosts.contains_key(&ip) {
                        continue;
                    }
                    if let Some(location) = &resp.location {
                        let own_host = parse_location(location).is_some_and(|(host, _, _)| host == ip);
                        if own_host && requested.len() < MAX_FETCHES && requested.insert(location.clone()) {
                            queue.push_back((ip, location.clone()));
                        }
                    }
                    merge_ssdp(hosts.entry(ip).or_default(), resp);
                }
                Recv::Fatal => listening = false,
                _ => {}
            },
            _ = sleep_until(deadline), if listening => listening = false,
        }
    }
    hosts
}

/* ------------------------------------------------------------------ */
/* ONVIF WS-Discovery                                                  */
/* ------------------------------------------------------------------ */

/// SOAP 1.2 WS-Discovery (2005/04) Probe, optionally restricted to ONVIF video transmitters.
fn wsd_probe(message_id: &str, video_only: bool) -> String {
    let probe = if video_only {
        "<d:Probe><d:Types>dn:NetworkVideoTransmitter</d:Types></d:Probe>"
    } else {
        "<d:Probe/>"
    };
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\
<s:Envelope xmlns:s=\"http://www.w3.org/2003/05/soap-envelope\" \
xmlns:a=\"http://schemas.xmlsoap.org/ws/2004/08/addressing\" \
xmlns:d=\"http://schemas.xmlsoap.org/ws/2005/04/discovery\" \
xmlns:dn=\"http://www.onvif.org/ver10/network/wsdl\">\
<s:Header>\
<a:Action s:mustUnderstand=\"1\">http://schemas.xmlsoap.org/ws/2005/04/discovery/Probe</a:Action>\
<a:MessageID>urn:uuid:{message_id}</a:MessageID>\
<a:ReplyTo><a:Address>http://schemas.xmlsoap.org/ws/2004/08/addressing/role/anonymous</a:Address></a:ReplyTo>\
<a:To s:mustUnderstand=\"1\">urn:schemas-xmlsoap-org:ws:2005:04:discovery</a:To>\
</s:Header>\
<s:Body>{probe}</s:Body>\
</s:Envelope>"
    )
}

/// Types, Scopes and XAddrs of every ProbeMatch; `None` when the message has none.
fn parse_probe_matches(xml: &str) -> Option<OnvifInfo> {
    let matches = xml_elements(xml, "ProbeMatch");
    if matches.is_empty() {
        return None;
    }
    let mut info = OnvifInfo::default();
    for m in matches {
        for (tag, list) in [("Types", &mut info.types), ("Scopes", &mut info.scopes), ("XAddrs", &mut info.xaddrs)] {
            for raw in xml_elements(m, tag) {
                for word in xml_decode(raw).split_whitespace() {
                    if let Some(word) = clean(word) {
                        push_unique(list, word);
                    }
                }
            }
        }
    }
    Some(info)
}

fn merge_onvif(dst: &mut OnvifInfo, src: OnvifInfo) {
    for (d, s) in [(&mut dst.types, src.types), (&mut dst.scopes, src.scopes), (&mut dst.xaddrs, src.xaddrs)] {
        for v in s {
            push_unique(d, v);
        }
    }
}

async fn run_onvif(
    local: Ipv4Addr,
    subnet: Subnet,
    deadline: Instant,
    cancel: &CancellationToken,
) -> HashMap<Ipv4Addr, OnvifInfo> {
    let mut hosts: HashMap<Ipv4Addr, OnvifInfo> = HashMap::new();
    let Ok(sock) = multicast_socket(local) else { return hosts };
    let (mut next_send, mut sends_left) = (Instant::now(), 2u8);
    let mut buf = vec![0u8; RECV_BUF];
    let (mut packets, mut errors) = (0usize, 0u32);
    loop {
        tokio::select! {
            biased;
            _ = cancel.cancelled() => break,
            _ = sleep_until(deadline) => break,
            _ = sleep_until(next_send), if sends_left > 0 => {
                for video_only in [true, false] {
                    let _ = sock.send_to(wsd_probe(&new_uuid(), video_only).as_bytes(), WSD_GROUP).await;
                }
                sends_left -= 1;
                next_send = Instant::now() + RESEND_AFTER;
            }
            r = sock.recv_from(&mut buf) => match classify(r, &buf, &mut packets, &mut errors) {
                Recv::Packet(ip, data) if subnet.contains(ip) => {
                    if hosts.len() >= MAX_HOSTS && !hosts.contains_key(&ip) {
                        continue;
                    }
                    if let Some(info) = parse_probe_matches(&String::from_utf8_lossy(data)) {
                        merge_onvif(hosts.entry(ip).or_default(), info);
                    }
                }
                Recv::Fatal => break,
                _ => {}
            },
        }
    }
    hosts
}

/* ------------------------------------------------------------------ */
/* Tolerant XML text extraction                                        */
/* ------------------------------------------------------------------ */

/// Elements returned per lookup.
const MAX_XML_ELEMENTS: usize = 64;

fn local_name(qname: &str) -> &str {
    qname.rsplit(':').next().unwrap_or(qname)
}

/// Raw contents of every `<local>` element (any namespace prefix, ASCII case-insensitive).
fn xml_elements<'a>(doc: &'a str, local: &str) -> Vec<&'a str> {
    let mut out = Vec::new();
    let mut pos = 0;
    while out.len() < MAX_XML_ELEMENTS {
        let Some(start) = doc.get(pos..).and_then(|d| d.find('<')).map(|o| pos + o) else { break };
        let Some(end) = doc.get(start..).and_then(|d| d.find('>')).map(|o| start + o) else { break };
        let tag = doc.get(start + 1..end).unwrap_or_default();
        pos = end + 1;
        if tag.starts_with(['/', '?', '!']) || tag.ends_with('/') {
            continue;
        }
        let name = tag.split(|c: char| c.is_whitespace()).next().unwrap_or_default();
        if !local_name(name).eq_ignore_ascii_case(local) {
            continue;
        }
        // First closing tag with the same local name.
        let mut search = pos;
        let mut close = None;
        while let Some(cs) = doc.get(search..).and_then(|d| d.find("</")).map(|o| search + o) {
            let Some(ce) = doc.get(cs..).and_then(|d| d.find('>')).map(|o| cs + o) else { break };
            let cname = doc.get(cs + 2..ce).unwrap_or_default().trim();
            if local_name(cname).eq_ignore_ascii_case(local) {
                close = Some((cs, ce + 1));
                break;
            }
            search = cs + 2;
        }
        let Some((cs, after)) = close else { break };
        out.push(doc.get(pos..cs).unwrap_or_default());
        pos = after;
    }
    out
}

/// Decodes CDATA and the XML entities (named and numeric).
fn xml_decode(raw: &str) -> String {
    let t = raw.trim();
    if let Some(inner) = t.strip_prefix("<![CDATA[").and_then(|s| s.strip_suffix("]]>")) {
        return inner.to_string();
    }
    let mut out = String::with_capacity(t.len());
    let mut rest = t;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        // Entity names are short: only look at the next few bytes. ';' is ASCII, so the
        // slice below ends on a char boundary.
        let semi = rest.bytes().skip(1).take(11).position(|b| b == b';');
        let decoded = semi.and_then(|semi| {
            let ent = &rest[1..1 + semi];
            let c = match ent {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                _ => {
                    let num = ent.strip_prefix('#')?;
                    let code = match num.strip_prefix(['x', 'X']) {
                        Some(hex) => u32::from_str_radix(hex, 16).ok(),
                        None => num.parse().ok(),
                    };
                    code.and_then(char::from_u32)
                }
            }?;
            Some((c, semi + 2))
        });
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

/// Decoded, whitespace-normalised text of the first non-empty `<local>` element.
fn xml_text(doc: &str, local: &str) -> Option<String> {
    xml_elements(doc, local)
        .into_iter()
        .find_map(|raw| clean(&xml_decode(raw).split_whitespace().collect::<Vec<_>>().join(" ")))
}

/* ------------------------------------------------------------------ */
/* Tests                                                               */
/* ------------------------------------------------------------------ */

#[cfg(test)]
mod tests {
    use super::*;
    use simple_dns::rdata::{A, PTR, SRV, TXT};

    fn subnet() -> Subnet {
        Subnet::new(Ipv4Addr::new(192, 168, 1, 10), 24)
    }

    #[test]
    fn subnet_membership() {
        let s = subnet();
        assert!(s.contains(Ipv4Addr::new(192, 168, 1, 37)));
        assert!(!s.contains(Ipv4Addr::new(192, 168, 1, 10)), "own address");
        assert!(!s.contains(Ipv4Addr::new(192, 168, 1, 0)), "network");
        assert!(!s.contains(Ipv4Addr::new(192, 168, 1, 255)), "broadcast");
        assert!(!s.contains(Ipv4Addr::new(192, 168, 2, 37)), "other subnet");
        assert!(!s.contains(Ipv4Addr::new(8, 8, 8, 8)), "public");
        let host = Subnet::new(Ipv4Addr::new(10, 0, 0, 1), 32);
        assert!(!host.contains(Ipv4Addr::new(10, 0, 0, 2)));
        let wide = Subnet::new(Ipv4Addr::new(10, 1, 2, 3), 0);
        assert!(wide.contains(Ipv4Addr::new(172, 16, 0, 5)));
        assert!(!wide.contains(Ipv4Addr::new(1, 1, 1, 1)));
    }

    #[test]
    fn rdns_cleanup() {
        let ip = Ipv4Addr::new(192, 168, 1, 37);
        assert_eq!(clean_rdns("cam.home.", ip).as_deref(), Some("cam.home"));
        assert_eq!(clean_rdns("192.168.1.37", ip), None);
        assert_eq!(clean_rdns("  ", ip), None);
        assert_eq!(clean_rdns("bad\nname", ip), None);
    }

    #[test]
    fn uuid_is_v4() {
        let a = new_uuid();
        assert_eq!(a.len(), 36);
        assert_eq!(a.as_bytes()[14], b'4');
        assert_ne!(a, new_uuid());
    }

    fn mdns_response() -> Vec<u8> {
        let svc = Name::new("_hap._tcp.local").unwrap();
        let inst = Name::new_with_labels(&[
            Label::new_unchecked(&b"Living.Room Cam"[..]),
            Label::new_unchecked(&b"_hap"[..]),
            Label::new_unchecked(&b"_tcp"[..]),
            Label::new_unchecked(&b"local"[..]),
        ]);
        let host = Name::new("Cam-01.local").unwrap();
        let mut p = Packet::new_reply(0);
        p.answers.push(ResourceRecord::new(svc, CLASS::IN, 10, RData::PTR(PTR(inst.clone()))));
        p.additional_records.push(ResourceRecord::new(
            inst.clone(),
            CLASS::IN,
            10,
            RData::SRV(SRV { priority: 0, weight: 0, port: 8080, target: host.clone() }),
        ));
        let txt = TXT::new().with_string("md=IPC-G22").unwrap().with_string("MD=ignored").unwrap().with_string("flag").unwrap();
        p.additional_records.push(ResourceRecord::new(inst, CLASS::IN, 10, RData::TXT(txt)));
        p.additional_records.push(ResourceRecord::new(host, CLASS::IN, 10, RData::A(A::from(Ipv4Addr::new(192, 168, 1, 50)))));
        p.build_bytes_vec().unwrap()
    }

    #[test]
    fn mdns_response_resolves_to_a_record_ip() {
        let records = parse_mdns(&mdns_response());
        assert_eq!(records.len(), 4);
        let mut store = MdnsStore::default();
        // Sent by a sleep proxy: the A record wins over the source address.
        store.ingest(Ipv4Addr::new(192, 168, 1, 2), records);
        assert!(store.wanted(&[]).is_empty(), "nothing missing");
        let info = store.into_info(&subnet());
        let cam = info.get(&Ipv4Addr::new(192, 168, 1, 50)).expect("camera entry");
        assert_eq!(cam.mdns_names, vec!["Cam-01.local".to_string()]);
        assert_eq!(cam.mdns_services.len(), 1);
        let s = &cam.mdns_services[0];
        assert_eq!(s.service, "_hap._tcp");
        assert_eq!(s.instance, "Living.Room Cam");
        assert_eq!(s.port, 8080);
        assert_eq!(s.txt.get("md").map(String::as_str), Some("IPC-G22"));
        assert_eq!(s.txt.get("flag").map(String::as_str), Some(""));
        assert_eq!(s.txt.len(), 2);
        assert!(!info.contains_key(&Ipv4Addr::new(192, 168, 1, 2)));
    }

    #[test]
    fn mdns_enumeration_and_follow_ups() {
        let mut p = Packet::new_reply(0);
        let enum_name = Name::new(MDNS_ENUM).unwrap();
        for t in ["_ipcam._tcp.local", "_hap._tcp.local", "not-a-service.local"] {
            p.answers.push(ResourceRecord::new(enum_name.clone(), CLASS::IN, 10, RData::PTR(PTR(Name::new(t).unwrap()))));
        }
        p.answers.push(ResourceRecord::new(
            Name::new("_ipcam._tcp.local").unwrap(),
            CLASS::IN,
            10,
            RData::PTR(PTR(Name::new("Door._ipcam._tcp.local").unwrap())),
        ));
        let bytes = p.build_bytes_vec().unwrap();
        let src = Ipv4Addr::new(192, 168, 1, 60);
        let mut store = MdnsStore::default();
        store.ingest(src, parse_mdns(&bytes));
        assert_eq!(store.enumerated.len(), 2);

        let base = vec![DnsName::from_text("_hap._tcp.local")];
        let wanted: Vec<(String, Qt)> = store.wanted(&base).into_iter().map(|(n, q)| (n.key(), q)).collect();
        assert!(wanted.contains(&("_hap._tcp.local".into(), Qt::Ptr)));
        assert!(wanted.contains(&("_ipcam._tcp.local".into(), Qt::Ptr)));
        assert!(wanted.contains(&("door._ipcam._tcp.local".into(), Qt::Srv)));
        assert!(wanted.contains(&("door._ipcam._tcp.local".into(), Qt::Txt)));
        assert_eq!(wanted.iter().filter(|(k, _)| k == "_hap._tcp.local").count(), 1);

        // No SRV/A: the service is attributed to the packet's source.
        let info = store.into_info(&subnet());
        let s = &info[&src].mdns_services[0];
        assert_eq!((s.service.as_str(), s.instance.as_str(), s.port), ("_ipcam._tcp", "Door", 0));
    }

    #[test]
    fn mdns_query_round_trip_and_garbage() {
        let name = DnsName::from_text("_rtsp._tcp.local");
        let bytes = mdns_query(&name, Qt::Ptr).unwrap();
        let p = Packet::parse(&bytes).unwrap();
        assert!(!p.has_flags(PacketFlag::RESPONSE));
        assert_eq!(p.questions.len(), 1);
        assert_eq!(p.questions[0].qname.to_string(), "_rtsp._tcp.local");
        assert!(parse_mdns(&bytes).is_empty(), "queries are not answers");
        assert!(parse_mdns(&[1, 2, 3]).is_empty());
        assert!(mdns_query(&DnsName(vec![vec![b'a'; 64]]), Qt::A).is_none());
    }

    #[test]
    fn ssdp_response() {
        let raw = b"HTTP/1.1 200 OK\r\nCACHE-CONTROL: max-age=1800\r\nEXT:\r\n\
Location: http://192.168.1.50:49152/rootDesc.xml\r\nSERVER: Linux/3.10 UPnP/1.0 IpCam/1.0\r\n\
ST: upnp:rootdevice\r\nUSN: uuid:abcd::upnp:rootdevice\r\n\r\n";
        let r = parse_ssdp(raw).unwrap();
        assert_eq!(r.location.as_deref(), Some("http://192.168.1.50:49152/rootDesc.xml"));
        assert_eq!(r.server.as_deref(), Some("Linux/3.10 UPnP/1.0 IpCam/1.0"));
        assert_eq!(r.st.as_deref(), Some("upnp:rootdevice"));
        assert_eq!(r.usn.as_deref(), Some("uuid:abcd::upnp:rootdevice"));
        assert!(parse_ssdp(b"M-SEARCH * HTTP/1.1\r\nST: ssdp:all\r\n\r\n").is_none());
        assert!(parse_ssdp(b"HTTP/1.1 404 Not Found\r\n\r\n").is_none());

        let mut list = Vec::new();
        merge_ssdp(&mut list, r.clone());
        let dev = SsdpResponse { st: Some("urn:schemas-upnp-org:device:MediaRenderer:1".into()), ..r };
        merge_ssdp(&mut list, dev);
        merge_ssdp(&mut list, SsdpResponse { server: Some("Other/1.0".into()), usn: Some("uuid:x::urn:a:service:b:1".into()), ..Default::default() });
        merge_ssdp(&mut list, SsdpResponse { st: Some("lonely".into()), ..Default::default() });
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].st.as_deref(), Some("urn:schemas-upnp-org:device:MediaRenderer:1 upnp:rootdevice"));
        assert_eq!(list[1].location, None);
        assert_eq!(list[1].st.as_deref(), Some("urn:a:service:b:1"));
    }

    #[test]
    fn location_parsing() {
        let ip = Ipv4Addr::new(192, 168, 1, 50);
        assert_eq!(parse_location("http://192.168.1.50:49152/desc.xml"), Some((ip, 49152, "/desc.xml".into())));
        assert_eq!(parse_location("HTTP://192.168.1.50"), Some((ip, 80, "/".into())));
        assert_eq!(parse_location("http://192.168.1.50?x=1"), Some((ip, 80, "/?x=1".into())));
        assert_eq!(parse_location("https://192.168.1.50/desc.xml"), None);
        assert_eq!(parse_location("http://cam.local/desc.xml"), None);
        assert_eq!(parse_location("http://u@192.168.1.50/"), None);
        assert_eq!(parse_location("http://192.168.1.50/a b"), None);
        assert_eq!(parse_location("http://192.168.1.50:0/"), None);
    }

    #[test]
    fn http_framing() {
        let raw = b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhelloEXTRA";
        assert_eq!(http_body(raw), Some((b"hello".to_vec(), true)));
        let raw = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n4;x=y\r\nWiki\r\n5\r\npedia\r\n0\r\n\r\n";
        assert_eq!(http_body(raw), Some((b"Wikipedia".to_vec(), true)));
        let raw = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n10\r\nshort";
        assert_eq!(http_body(raw), Some((b"short".to_vec(), false)));
        let raw = b"HTTP/1.0 200 OK\r\n\r\n<root/>";
        assert_eq!(http_body(raw), Some((b"<root/>".to_vec(), false)));
        assert_eq!(http_body(b"HTTP/1.1 401 Unauthorized\r\n\r\n"), None);
        assert_eq!(http_body(b"HTTP/1.1 200 OK\r\nContent-Le"), None);
    }

    #[test]
    fn upnp_description() {
        let xml = r#"<?xml version="1.0"?>
<root xmlns="urn:schemas-upnp-org:device-1-0">
 <device>
  <deviceType>urn:schemas-upnp-org:device:Basic:1</deviceType>
  <friendlyName>Cam &amp; Co &lt;Hall&gt;</friendlyName>
  <manufacturer><![CDATA[Hik & Co]]></manufacturer>
  <ns:modelName xmlns:ns="x">  DS-2CD2043G0-I </ns:modelName>
  <modelNumber/>
  <deviceList><device><modelNumber>embedded-1</modelNumber></device></deviceList>
 </device>
</root>"#;
        let d = parse_upnp_description(xml);
        assert_eq!(d.device_type.as_deref(), Some("urn:schemas-upnp-org:device:Basic:1"));
        assert_eq!(d.friendly_name.as_deref(), Some("Cam & Co <Hall>"));
        assert_eq!(d.manufacturer.as_deref(), Some("Hik & Co"));
        assert_eq!(d.model_name.as_deref(), Some("DS-2CD2043G0-I"));
        assert_eq!(d.model_number.as_deref(), Some("embedded-1"));
        assert!(parse_upnp_description("<html>nope</html>").is_empty());
    }

    #[test]
    fn entities() {
        assert_eq!(xml_decode("a &quot;b&quot; &apos;c&apos; &#65;&#x42; & d &unknown; &amp"), "a \"b\" 'c' AB & d &unknown; &amp");
    }

    #[test]
    fn probe_match_parsing() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<SOAP-ENV:Envelope xmlns:SOAP-ENV="http://www.w3.org/2003/05/soap-envelope" xmlns:wsdd="http://schemas.xmlsoap.org/ws/2005/04/discovery">
<SOAP-ENV:Header><wsa:RelatesTo>urn:uuid:1</wsa:RelatesTo></SOAP-ENV:Header>
<SOAP-ENV:Body><wsdd:ProbeMatches><wsdd:ProbeMatch>
<wsa:EndpointReference><wsa:Address>urn:uuid:5f5a69c2</wsa:Address></wsa:EndpointReference>
<wsdd:Types>dn:NetworkVideoTransmitter tds:Device</wsdd:Types>
<wsdd:Scopes>onvif://www.onvif.org/type/video_encoder
 onvif://www.onvif.org/hardware/DS-2CD2043G0-I onvif://www.onvif.org/name/HIKVISION</wsdd:Scopes>
<wsdd:XAddrs>http://192.168.1.64/onvif/device_service</wsdd:XAddrs>
<wsdd:MetadataVersion>10</wsdd:MetadataVersion>
</wsdd:ProbeMatch></wsdd:ProbeMatches></SOAP-ENV:Body></SOAP-ENV:Envelope>"#;
        let info = parse_probe_matches(xml).unwrap();
        assert_eq!(info.types, vec!["dn:NetworkVideoTransmitter", "tds:Device"]);
        assert_eq!(info.scopes.len(), 3);
        assert_eq!(info.scopes[1], "onvif://www.onvif.org/hardware/DS-2CD2043G0-I");
        assert_eq!(info.xaddrs, vec!["http://192.168.1.64/onvif/device_service"]);
        assert!(parse_probe_matches("<Envelope><Body><Hello/></Body></Envelope>").is_none());

        let mut merged = info.clone();
        merge_onvif(&mut merged, info);
        assert_eq!(merged.types.len(), 2);
        assert_eq!(merged.scopes.len(), 3);
    }

    #[test]
    fn probe_is_well_formed() {
        let id = new_uuid();
        for video_only in [true, false] {
            let msg = wsd_probe(&id, video_only);
            assert!(msg.starts_with("<?xml"));
            assert_eq!(xml_elements(&msg, "Envelope").len(), 1);
            assert_eq!(xml_elements(&msg, "Header").len(), 1);
            assert_eq!(xml_elements(&msg, "Body").len(), 1);
            assert_eq!(xml_text(&msg, "Action").as_deref(), Some("http://schemas.xmlsoap.org/ws/2005/04/discovery/Probe"));
            assert_eq!(xml_text(&msg, "MessageID"), Some(format!("urn:uuid:{id}")));
            assert_eq!(xml_text(&msg, "To").as_deref(), Some("urn:schemas-xmlsoap-org:ws:2005:04:discovery"));
            assert!(msg.contains("xmlns:d=\"http://schemas.xmlsoap.org/ws/2005/04/discovery\""));
            assert!(msg.contains("xmlns:dn=\"http://www.onvif.org/ver10/network/wsdl\""));
            assert!(msg.contains("xmlns:s=\"http://www.w3.org/2003/05/soap-envelope\""));
            assert_eq!(xml_text(&msg, "Types").as_deref(), video_only.then_some("dn:NetworkVideoTransmitter"));
            // Every opening tag has a matching closing tag.
            let opens = msg.matches('<').count() - msg.matches("</").count() - msg.matches("/>").count() - 1;
            assert_eq!(opens, msg.matches("</").count());
        }
    }
}
