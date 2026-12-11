//! Signature engine: turns raw observations into a kind, a verdict and evidence lines.
//!
//! Rules live in `data/signatures.json` (embedded at build time). Each matching rule adds a
//! weighted evidence line; the sum gives the score, the verdict and the probable kind.

use crate::model::*;
use crate::registry;
use regex_lite::Regex;
use serde::Deserialize;
use std::collections::HashMap;
use std::sync::OnceLock;

const DB: &str = include_str!("../data/signatures.json");

const SUSPECT_AT: i32 = 60;
const CHECK_AT: i32 = 25;
const DETAIL_MAX: usize = 120;

// ---------------------------------------------------------------- rule database

#[derive(Deserialize)]
struct RawDb {
    texts: HashMap<String, (String, String)>,
    labels: HashMap<String, (String, String)>,
    rules: Vec<RawRule>,
}

#[derive(Deserialize)]
struct RawRule {
    id: String,
    on: String,
    #[serde(default)]
    re: Option<String>,
    #[serde(default)]
    ports: Vec<u16>,
    #[serde(default)]
    svc: Option<String>,
    #[serde(default)]
    key: Option<String>,
    #[serde(default)]
    vals: Vec<String>,
    #[serde(default)]
    co: Vec<String>,
    #[serde(default)]
    u: Vec<String>,
    #[serde(default)]
    u_all: Vec<String>,
    #[serde(default)]
    tlv: Vec<String>,
    #[serde(default)]
    uuid: Option<String>,
    #[serde(default)]
    pre: Option<String>,
    #[serde(default)]
    len: Vec<usize>,
    #[serde(default)]
    minlen: Option<usize>,
    #[serde(default)]
    b: Vec<String>,
    #[serde(default)]
    vp: Vec<String>,
    kind: Kind,
    lvl: String,
    #[serde(default)]
    w: Option<i32>,
    t: String,
    #[serde(default)]
    l: Option<String>,
    #[serde(default)]
    brand: Option<String>,
}

/// Byte-level conditions on an advertisement payload.
#[derive(Default)]
struct Bytes {
    pre: Vec<u8>,
    len: Vec<usize>,
    minlen: usize,
    /// (index, mask, value)
    bits: Vec<(usize, u8, u8)>,
}

impl Bytes {
    fn test(&self, p: &[u8]) -> bool {
        p.starts_with(&self.pre)
            && p.len() >= self.minlen
            && (self.len.is_empty() || self.len.contains(&p.len()))
            && self.bits.iter().all(|&(i, m, v)| p.get(i).is_some_and(|&x| x & m == v))
    }
}

enum M {
    HttpServer(Regex),
    Realm(Regex),
    HttpTitle(Regex),
    RtspServer(Regex),
    RtspPublic(Regex),
    Port(Vec<u16>),
    MdnsService(Regex),
    MdnsInstance(Regex),
    MdnsTxt { svc: Regex, key: String, vals: Vec<String> },
    Onvif(Regex),
    Upnp(Regex),
    Vendor(Regex),
    BleMfr { co: Vec<u16>, bytes: Bytes, tlv: Vec<u8> },
    BleCompany { co: Vec<u16>, u: Vec<u16>, u_all: Vec<u16> },
    BleUuid(Vec<u16>),
    BleUuid128(Vec<String>),
    BleSvc { uuid: u16, bytes: Bytes },
    BleName(Regex),
    Matter(Vec<(u16, u16)>),
    Ssid(Regex),
    WifiVendor(Regex),
}

struct Rule {
    id: String,
    m: M,
    kind: Kind,
    level: Level,
    weight: i32,
    text: Txt,
    label: Option<Txt>,
    brand: Option<String>,
}

fn hex_u16(s: &str) -> Result<u16, String> {
    u16::from_str_radix(s, 16).map_err(|_| format!("bad hex {s}"))
}

fn hex_bytes(s: &str) -> Result<Vec<u8>, String> {
    if s.len() % 2 != 0 {
        return Err(format!("odd hex {s}"));
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).map_err(|_| format!("bad hex {s}"))).collect()
}

fn compile(r: RawRule, texts: &HashMap<String, (String, String)>, labels: &HashMap<String, (String, String)>) -> Result<Rule, String> {
    let re = || -> Result<Regex, String> {
        let p = r.re.as_deref().ok_or("missing re")?;
        Regex::new(p).map_err(|e| e.to_string())
    };
    let u16s = |v: &[String]| v.iter().map(|s| hex_u16(s)).collect::<Result<Vec<_>, _>>();
    let bytes = || -> Result<Bytes, String> {
        let bits = r
            .b
            .iter()
            .map(|s| {
                let mut it = s.split(':');
                let (Some(i), Some(m), Some(v)) = (it.next(), it.next(), it.next()) else {
                    return Err(format!("bad b {s}"));
                };
                let i = i.parse::<usize>().map_err(|_| format!("bad b {s}"))?;
                let m = u8::from_str_radix(m, 16).map_err(|_| format!("bad b {s}"))?;
                let v = u8::from_str_radix(v, 16).map_err(|_| format!("bad b {s}"))?;
                Ok((i, m, v))
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Bytes { pre: hex_bytes(r.pre.as_deref().unwrap_or(""))?, len: r.len.clone(), minlen: r.minlen.unwrap_or(0), bits })
    };
    let m = match r.on.as_str() {
        "http_server" => M::HttpServer(re()?),
        "realm" => M::Realm(re()?),
        "http_title" => M::HttpTitle(re()?),
        "rtsp_server" => M::RtspServer(re()?),
        "rtsp_public" => M::RtspPublic(re()?),
        "port" => M::Port(r.ports.clone()),
        "mdns_service" => M::MdnsService(re()?),
        "mdns_instance" => M::MdnsInstance(re()?),
        "mdns_txt" => M::MdnsTxt {
            svc: Regex::new(r.svc.as_deref().ok_or("missing svc")?).map_err(|e| e.to_string())?,
            key: r.key.clone().ok_or("missing key")?.to_ascii_lowercase(),
            vals: r.vals.clone(),
        },
        "onvif" => M::Onvif(re()?),
        "upnp" => M::Upnp(re()?),
        "vendor" => M::Vendor(re()?),
        "ble_mfr" => M::BleMfr {
            co: u16s(&r.co)?,
            bytes: bytes()?,
            tlv: r.tlv.iter().map(|s| hex_bytes(s).map(|v| v.first().copied().unwrap_or(0))).collect::<Result<_, _>>()?,
        },
        "ble_company" => M::BleCompany { co: u16s(&r.co)?, u: u16s(&r.u)?, u_all: u16s(&r.u_all)? },
        "ble_uuid" => M::BleUuid(u16s(&r.u)?),
        "ble_uuid128" => M::BleUuid128(r.u.iter().map(|s| s.to_ascii_lowercase()).collect()),
        "ble_svc" => M::BleSvc { uuid: hex_u16(r.uuid.as_deref().ok_or("missing uuid")?)?, bytes: bytes()? },
        "ble_name" => M::BleName(re()?),
        "matter" => M::Matter(
            r.vp.iter()
                .map(|s| {
                    let (v, p) = s.split_once(':').ok_or(format!("bad vp {s}"))?;
                    Ok((hex_u16(v)?, hex_u16(p)?))
                })
                .collect::<Result<_, String>>()?,
        ),
        "ssid" => M::Ssid(re()?),
        "wifi_vendor" => M::WifiVendor(re()?),
        other => return Err(format!("unknown matcher {other}")),
    };
    let (level, base) = match r.lvl.as_str() {
        "s" => (Level::Strong, 60),
        "m" => (Level::Medium, 30),
        "w" => (Level::Weak, 10),
        "r" => (Level::Reassuring, -40),
        other => return Err(format!("unknown level {other}")),
    };
    let (fr, en) = texts.get(&r.t).ok_or(format!("missing text {}", r.t))?;
    let label = match &r.l {
        Some(k) => {
            let (fr, en) = labels.get(k).ok_or(format!("missing label {k}"))?;
            Some(Txt::new(fr, en))
        }
        None => None,
    };
    Ok(Rule { id: r.id, m, kind: r.kind, level, weight: r.w.unwrap_or(base), text: Txt::new(fr, en), label, brand: r.brand })
}

fn load() -> Result<Vec<Rule>, String> {
    let raw: RawDb = serde_json::from_str(DB).map_err(|e| e.to_string())?;
    raw.rules
        .into_iter()
        .map(|r| {
            let id = r.id.clone();
            compile(r, &raw.texts, &raw.labels).map_err(|e| format!("{id}: {e}"))
        })
        .collect()
}

fn rules() -> &'static [Rule] {
    static RULES: OnceLock<Vec<Rule>> = OnceLock::new();
    // The file is embedded and validated by the `database_compiles` test, so an error here
    // can only come from a broken build: degrade to "no signatures" instead of crashing.
    RULES.get_or_init(|| load().unwrap_or_default())
}

// ---------------------------------------------------------------- scoring

struct Hit {
    id: String,
    kind: Kind,
    level: Level,
    weight: i32,
    text: Txt,
    detail: Option<String>,
    label: Option<Txt>,
    brand: Option<String>,
}

#[derive(Default)]
struct Acc {
    hits: Vec<Hit>,
}

impl Acc {
    fn rule(&mut self, r: &Rule, detail: impl Into<String>) {
        if self.hits.iter().any(|h| h.id == r.id) {
            return;
        }
        self.hits.push(Hit {
            id: r.id.clone(),
            kind: r.kind,
            level: r.level,
            weight: r.weight,
            text: r.text.clone(),
            detail: Some(clip(&detail.into())),
            label: r.label.clone(),
            brand: r.brand.clone(),
        });
    }

    fn add(&mut self, id: &str, kind: Kind, level: Level, weight: i32, text: Txt, detail: Option<String>) {
        if self.hits.iter().any(|h| h.id == id) {
            return;
        }
        let detail = detail.map(|d| clip(&d));
        self.hits.push(Hit { id: id.into(), kind, level, weight, text, detail, label: None, brand: None });
    }

    fn apply(mut self, d: &mut Device) {
        self.hits.sort_by_key(|h| (h.level == Level::Reassuring, -h.weight.abs()));
        let score = self.hits.iter().map(|h| h.weight).sum::<i32>().clamp(0, 100);
        let risky = |k: Kind| matches!(k, Kind::Camera | Kind::Tracker);

        let positive = self.hits.iter().filter(|h| h.weight > 0 && h.kind != Kind::Unknown);
        let reassuring = self.hits.iter().find(|h| h.weight < 0 && h.kind != Kind::Unknown).map(|h| h.kind);
        let mut kind = Kind::Unknown;
        for h in positive {
            // A weak camera hint alone (an open port) does not make a device a camera;
            // tracker payloads are unambiguous, so they always name the kind.
            if !risky(h.kind) || h.kind == Kind::Tracker || score >= CHECK_AT {
                kind = h.kind;
                break;
            }
        }
        if score < CHECK_AT && kind != Kind::Tracker {
            kind = reassuring.unwrap_or(kind);
        }

        let verdict = if d.pending {
            Verdict::Unknown
        } else if score >= SUSPECT_AT && risky(kind) {
            Verdict::Suspect
        } else if score >= CHECK_AT {
            Verdict::Check
        } else if !self.hits.is_empty() && (kind != Kind::Unknown || reassuring.is_some()) {
            Verdict::Known
        } else {
            Verdict::Unknown
        };

        let top = self.hits.iter().filter(|h| h.weight > 0);
        let mut label = top.clone().find_map(|h| h.label.clone());
        if score < CHECK_AT {
            // Labels name worrying states ("AirTag away from its owner"): keep them for weak
            // identifications only when they describe the same kind.
            label = self.hits.iter().filter(|h| h.kind == kind).find_map(|h| h.label.clone());
        }
        if label.is_none() && kind == Kind::Camera && d.source == Source::Lan && verdict >= Verdict::Check {
            label = Some(if verdict == Verdict::Suspect {
                Txt::new("Caméra IP probable", "Likely IP camera")
            } else {
                Txt::new("Caméra IP possible", "Possible IP camera")
            });
        }
        if d.vendor.is_none() {
            d.vendor = self.hits.iter().find_map(|h| h.brand.clone());
        }

        d.kind = kind;
        d.verdict = verdict;
        d.score = score;
        d.label = label;
        d.evidence = self.hits.into_iter().map(|h| Evidence { level: h.level, text: h.text, detail: h.detail }).collect();
    }
}

fn clip(s: &str) -> String {
    let s = s.trim();
    match s.char_indices().nth(DETAIL_MAX) {
        Some((i, _)) => format!("{}...", &s[..i]),
        None => s.to_owned(),
    }
}

fn hex(p: &[u8], n: usize) -> String {
    let mut out: Vec<String> = p.iter().take(n).map(|b| format!("{b:02X}")).collect();
    if p.len() > n {
        out.push("..".into());
    }
    out.join(" ")
}

// ---------------------------------------------------------------- local network

pub fn this_device(iface: &NetIface) -> Device {
    let mut d = Device::new(format!("lan:{}", iface.ip), Source::Lan);
    d.kind = Kind::ThisDevice;
    d.verdict = Verdict::Known;
    d.ip = Some(iface.ip.to_string());
    d.mac = iface.mac.as_ref().map(fmt_mac);
    d.vendor = iface.mac.as_ref().and_then(registry::mac_vendor).map(str::to_owned);
    d.this_device = true;
    d.label = Some(Txt::new("Cet ordinateur", "This computer"));
    d
}

pub fn lan(
    host: &LanHost,
    iface: &NetIface,
    probe: Option<&ProbeResult>,
    disc: Option<&DiscoveryInfo>,
    rdns: Option<&str>,
    pending: bool,
) -> Device {
    let mut d = Device::new(format!("lan:{}", host.ip), Source::Lan);
    d.ip = Some(host.ip.to_string());
    d.mac = host.mac.as_ref().map(fmt_mac);
    d.mac_random = host.mac.as_ref().is_some_and(mac_is_random);
    d.vendor = host.mac.as_ref().and_then(registry::mac_vendor).map(str::to_owned);
    d.gateway = Some(host.ip) == iface.gateway;
    d.pending = pending;

    let mut acc = Acc::default();
    if d.gateway {
        let text = Txt::new("Passerelle du réseau, c'est-à-dire la box ou le routeur du logement.", "Network gateway, that is, the rental's internet router.");
        acc.add("gateway", Kind::Router, Level::Reassuring, -40, text, None);
    }
    if d.mac_random {
        let text = Txt::new("Adresse MAC privée, comme celles des téléphones et des ordinateurs récents.", "Private MAC address, like those of recent phones and computers.");
        acc.add("mac-private", Kind::Unknown, Level::Reassuring, -15, text, None);
    }

    for r in rules() {
        match &r.m {
            M::Vendor(re) => {
                if let Some(v) = d.vendor.as_deref().filter(|v| re.is_match(v)) {
                    acc.rule(r, format!("OUI {v}"));
                }
            }
            M::Port(ports) => {
                if let Some(p) = probe.and_then(|p| p.open_ports.iter().find(|p| ports.contains(p))) {
                    acc.rule(r, format!("TCP {p}"));
                }
            }
            M::HttpServer(re) => {
                if let Some(h) = probe.and_then(|p| p.http.iter().find(|h| h.server.as_deref().is_some_and(|s| re.is_match(s)))) {
                    acc.rule(r, format!("Server: {} ({})", h.server.as_deref().unwrap_or(""), h.port));
                }
            }
            M::Realm(re) => {
                if let Some(p) = probe {
                    let http = p.http.iter().filter_map(|h| h.realm.as_deref().map(|x| (x, "HTTP", h.port)));
                    let rtsp = p.rtsp.iter().filter_map(|h| h.realm.as_deref().map(|x| (x, "RTSP", h.port)));
                    if let Some((realm, proto, port)) = http.chain(rtsp).find(|(x, _, _)| re.is_match(x)) {
                        acc.rule(r, format!("{proto} {port} realm=\"{realm}\""));
                    }
                }
            }
            M::HttpTitle(re) => {
                if let Some(h) = probe.and_then(|p| p.http.iter().find(|h| h.title.as_deref().is_some_and(|s| re.is_match(s)))) {
                    acc.rule(r, format!("<title>{}</title> ({})", h.title.as_deref().unwrap_or(""), h.port));
                }
            }
            M::RtspServer(re) => {
                if let Some(h) = probe.and_then(|p| p.rtsp.iter().find(|h| h.server.as_deref().is_some_and(|s| re.is_match(s)))) {
                    acc.rule(r, format!("RTSP {} Server: {}", h.port, h.server.as_deref().unwrap_or("")));
                }
            }
            M::RtspPublic(re) => {
                let hit = probe.and_then(|p| {
                    p.rtsp.iter().find(|h| h.server.is_none() && h.public.as_deref().is_some_and(|s| re.is_match(s)))
                });
                if let Some(h) = hit {
                    acc.rule(r, format!("RTSP {} Public: {}", h.port, h.public.as_deref().unwrap_or("")));
                }
            }
            M::MdnsService(re) => {
                if let Some(s) = disc.and_then(|i| i.mdns_services.iter().find(|s| re.is_match(&s.service))) {
                    acc.rule(r, format!("{} \"{}\" port {}", s.service, s.instance, s.port));
                }
            }
            M::MdnsInstance(re) => {
                if let Some(s) = disc.and_then(|i| i.mdns_services.iter().find(|s| re.is_match(&s.instance))) {
                    acc.rule(r, format!("{} \"{}\"", s.service, s.instance));
                }
            }
            M::MdnsTxt { svc, key, vals } => {
                let hit = disc.and_then(|i| {
                    i.mdns_services.iter().filter(|s| svc.is_match(&s.service)).find_map(|s| {
                        s.txt
                            .iter()
                            .find(|(k, v)| k.eq_ignore_ascii_case(key) && vals.iter().any(|x| x == v.trim()))
                            .map(|(k, v)| format!("{} {k}={v}", s.service))
                    })
                });
                if let Some(detail) = hit {
                    acc.rule(r, detail);
                }
            }
            M::Onvif(re) => {
                if let Some(o) = disc.and_then(|i| i.onvif.as_ref()) {
                    let all = o.types.iter().chain(&o.scopes).map(String::as_str).collect::<Vec<_>>().join(" ");
                    if let Some(m) = re.find(&all) {
                        acc.rule(r, format!("WS-Discovery {}", m.as_str()));
                    }
                }
            }
            M::Upnp(re) => {
                let hit = disc.and_then(|i| {
                    i.upnp.iter().find_map(|u| {
                        [&u.device_type, &u.st, &u.server].into_iter().flatten().find(|s| re.is_match(s)).cloned()
                    })
                });
                if let Some(s) = hit {
                    acc.rule(r, format!("UPnP {s}"));
                }
            }
            _ => {}
        }
    }

    if let Some(p) = probe {
        if let Some(h) = p.rtsp.first() {
            let text = Txt::new(
                "Le port RTSP répond. Ce protocole sert à diffuser un flux vidéo en direct.",
                "The RTSP port answers. This protocol carries live video streams.",
            );
            acc.add("rtsp-open", Kind::Camera, Level::Medium, 30, text, Some(format!("RTSP {} port {}", h.status, h.port)));
        }
        d.ports = p.open_ports.clone();
        d.web = web_url(host, p);
    }

    if let Some(i) = disc {
        d.name = i.mdns_names.first().map(|n| n.trim_end_matches('.').trim_end_matches(".local").to_owned());
        if d.name.is_none() {
            d.name = i.upnp.iter().find_map(|u| u.friendly_name.clone());
        }
        if d.name.is_none() {
            d.name = i.onvif.as_ref().and_then(|o| onvif_scope(&o.scopes, "name"));
        }
        if d.vendor.is_none() {
            d.vendor = i.upnp.iter().find_map(|u| u.manufacturer.clone());
        }
        if d.vendor.is_none() {
            d.vendor = i.onvif.as_ref().and_then(|o| onvif_scope(&o.scopes, "hardware"));
        }
    }
    if d.name.is_none() {
        d.name = rdns.map(str::to_owned);
    }

    acc.apply(&mut d);
    if d.gateway {
        d.kind = Kind::Router;
    }
    d
}

/// First plain HTTP page (or HTTPS port) the user can open.
fn web_url(host: &LanHost, p: &ProbeResult) -> Option<String> {
    if let Some(h) = p.http.iter().find(|h| !h.tls && h.status > 0) {
        return Some(if h.port == 80 { format!("http://{}/", host.ip) } else { format!("http://{}:{}/", host.ip, h.port) });
    }
    [443u16, 8443, 4443, 9443]
        .into_iter()
        .find(|port| p.open_ports.contains(port))
        .map(|port| if port == 443 { format!("https://{}/", host.ip) } else { format!("https://{}:{port}/", host.ip) })
}

/// Value of an `onvif://www.onvif.org/<kind>/<value>` scope, percent-decoded.
fn onvif_scope(scopes: &[String], kind: &str) -> Option<String> {
    let prefix = format!("onvif://www.onvif.org/{kind}/");
    let raw = scopes.iter().find_map(|s| {
        let lower = s.to_ascii_lowercase();
        lower.starts_with(&prefix).then(|| s[prefix.len()..].to_owned())
    })?;
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' => match raw.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok()) {
                Some(b) => {
                    out.push(b);
                    i += 3;
                }
                None => {
                    out.push(b'%');
                    i += 1;
                }
            },
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    let s = String::from_utf8_lossy(&out).trim().to_owned();
    (!s.is_empty()).then_some(s)
}

// ---------------------------------------------------------------- Bluetooth

pub fn ble(obs: &BleObservation) -> Device {
    let mut d = Device::new(format!("ble:{}", obs.id), Source::Ble);
    d.name = obs.name.clone().filter(|n| !n.trim().is_empty());
    d.mac = obs.address.clone();
    d.rssi = obs.rssi;
    d.first_seen = obs.first_seen;
    d.last_seen = obs.last_seen;

    let uuids: Vec<u16> = obs.services.iter().chain(obs.service_data.keys()).filter_map(|u| registry::uuid16(u)).collect();
    let svc_data: Vec<(u16, &[u8])> =
        obs.service_data.iter().filter_map(|(k, v)| registry::uuid16(k).map(|u| (u, v.as_slice()))).collect();

    d.vendor = obs
        .manufacturer
        .keys()
        .find_map(|&c| registry::bt_company(c))
        .or_else(|| uuids.iter().find_map(|&u| registry::bt_member_uuid(u)))
        .map(str::to_owned)
        .or_else(|| obs.address.as_deref().and_then(parse_mac).and_then(|m| registry::mac_vendor(&m)).map(str::to_owned));

    let mut acc = Acc::default();
    for r in rules() {
        match &r.m {
            M::BleMfr { co, bytes, tlv } => {
                let hit = obs.manufacturer.iter().find(|(c, p)| {
                    co.contains(c) && (if tlv.is_empty() { bytes.test(p) } else { apple_tlvs(p).any(|t| tlv.contains(&t)) })
                });
                if let Some((c, p)) = hit {
                    acc.rule(r, format!("0x{c:04X} {}", hex(p, 10)));
                }
            }
            M::BleCompany { co, u, u_all } => {
                let company = obs.manufacturer.keys().find(|c| co.contains(c));
                let any_uuid = uuids.iter().find(|x| u.contains(x));
                let all_ok = u_all.iter().all(|x| uuids.contains(x));
                let hit = if u_all.is_empty() { company.is_some() || any_uuid.is_some() } else { company.is_some() && all_ok };
                if hit {
                    let detail = match (company, any_uuid) {
                        (Some(c), _) => format!("company 0x{c:04X}"),
                        (None, Some(x)) => format!("UUID 0x{x:04X}"),
                        _ => String::new(),
                    };
                    acc.rule(r, detail);
                }
            }
            M::BleUuid(list) => {
                if let Some(x) = uuids.iter().find(|x| list.contains(x)) {
                    acc.rule(r, format!("UUID 0x{x:04X}"));
                }
            }
            M::BleUuid128(list) => {
                if let Some(x) = obs.services.iter().find(|s| list.iter().any(|l| l.eq_ignore_ascii_case(s))) {
                    acc.rule(r, format!("UUID {x}"));
                }
            }
            M::BleSvc { uuid, bytes } => {
                if let Some((u, p)) = svc_data.iter().find(|(u, p)| u == uuid && bytes.test(p)) {
                    acc.rule(r, format!("0x{u:04X} {}", hex(p, 10)));
                }
            }
            M::BleName(re) => {
                if let Some(n) = d.name.as_deref().filter(|n| re.is_match(n)) {
                    acc.rule(r, format!("\"{n}\""));
                }
            }
            M::Matter(list) => {
                let hit = svc_data.iter().find_map(|&(u, p)| {
                    if u != 0xFFF6 || p.len() < 7 || p[0] != 0 {
                        return None;
                    }
                    let vid = u16::from_le_bytes([p[3], p[4]]);
                    let pid = u16::from_le_bytes([p[5], p[6]]);
                    (list.is_empty() || list.contains(&(vid, pid))).then_some((vid, pid))
                });
                if let Some((vid, pid)) = hit {
                    acc.rule(r, format!("Matter VID 0x{vid:04X} PID 0x{pid:04X}"));
                }
            }
            _ => {}
        }
    }
    acc.apply(&mut d);
    d
}

/// Types of the TLV records of an Apple Continuity payload (type, length, data...).
fn apple_tlvs(p: &[u8]) -> impl Iterator<Item = u8> + '_ {
    let mut i = 0;
    std::iter::from_fn(move || {
        let t = *p.get(i)?;
        let len = *p.get(i + 1)? as usize;
        i += 2 + len;
        Some(t)
    })
}

// ---------------------------------------------------------------- Wi-Fi

pub fn wifi(obs: &WifiObservation) -> Device {
    let mut d = Device::new(format!("wifi:{}", fmt_mac(&obs.bssid)), Source::Wifi);
    d.name = (!obs.ssid.is_empty()).then(|| obs.ssid.clone());
    d.mac = Some(fmt_mac(&obs.bssid));
    d.mac_random = mac_is_random(&obs.bssid);
    d.rssi = Some(obs.rssi);
    d.vendor = registry::mac_vendor(&obs.bssid).map(str::to_owned);
    d.connected = obs.connected;
    d.security = (!obs.auth.is_empty()).then(|| obs.auth.clone());

    let mut acc = Acc::default();
    if obs.connected {
        let text = Txt::new("Réseau auquel cet ordinateur est connecté.", "Network this computer is connected to.");
        acc.add("connected", Kind::Router, Level::Reassuring, -40, text, None);
    }
    for r in rules() {
        match &r.m {
            M::Ssid(re) => {
                if re.is_match(&obs.ssid) {
                    acc.rule(r, format!("{} ({} MHz)", obs.ssid, obs.freq_mhz));
                }
            }
            M::WifiVendor(re) => {
                if let Some(v) = d.vendor.as_deref().filter(|v| re.is_match(v)) {
                    acc.rule(r, format!("OUI {v}"));
                }
            }
            _ => {}
        }
    }
    if obs.ssid.is_empty() {
        let text = Txt::new("Nom de réseau non diffusé.", "Network name not broadcast.");
        acc.add("hidden", Kind::Unknown, Level::Weak, 0, text, None);
    }
    if obs.auth == "Open" && !obs.connected {
        let text = Txt::new("Réseau ouvert, sans mot de passe.", "Open network, no password.");
        acc.add("open", Kind::Unknown, Level::Weak, 10, text, None);
    }
    acc.apply(&mut d);
    if obs.connected {
        d.kind = Kind::Router;
    }
    d
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::net::Ipv4Addr;

    fn iface() -> NetIface {
        NetIface {
            name: "t".into(),
            index: 1,
            kind: IfKind::Wifi,
            ip: Ipv4Addr::new(192, 168, 1, 24),
            prefix: 24,
            mac: None,
            gateway: Some(Ipv4Addr::new(192, 168, 1, 254)),
            gateway_mac: None,
            ssid: None,
        }
    }

    fn host(last: u8) -> LanHost {
        LanHost { ip: Ipv4Addr::new(192, 168, 1, last), mac: None }
    }

    fn obs() -> BleObservation {
        BleObservation {
            id: "AA:BB:CC:DD:EE:FF".into(),
            address: Some("AA:BB:CC:DD:EE:FF".into()),
            name: None,
            rssi: Some(-60),
            tx_power: None,
            manufacturer: BTreeMap::new(),
            services: Vec::new(),
            service_data: BTreeMap::new(),
            first_seen: 0,
            last_seen: 0,
        }
    }

    #[test]
    fn database_compiles() {
        let raw: RawDb = serde_json::from_str(DB).unwrap();
        let n = raw.rules.len();
        let rules = load().unwrap();
        assert_eq!(rules.len(), n);
        let mut ids: Vec<_> = rules.iter().map(|r| r.id.as_str()).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), n, "rule ids are unique");
    }

    #[test]
    fn hikvision_server_is_suspect() {
        let probe = ProbeResult {
            open_ports: vec![80, 554, 8000],
            http: vec![HttpInfo { port: 80, server: Some("App-webs/".into()), status: 302, ..Default::default() }],
            rtsp: vec![RtspInfo { port: 554, status: 401, realm: Some("Hikvision".into()), ..Default::default() }],
            banners: vec![],
        };
        let d = lan(&host(37), &iface(), Some(&probe), None, None, false);
        assert_eq!(d.kind, Kind::Camera);
        assert_eq!(d.verdict, Verdict::Suspect);
        assert_eq!(d.vendor.as_deref(), Some("Hikvision"));
        assert_eq!(d.web.as_deref(), Some("http://192.168.1.37/"));
        assert_eq!(d.evidence[0].level, Level::Strong);
    }

    #[test]
    fn gateway_and_printer_are_known() {
        let d = lan(&host(254), &iface(), Some(&ProbeResult::default()), None, None, false);
        assert_eq!((d.kind, d.verdict), (Kind::Router, Verdict::Known));

        let disc = DiscoveryInfo {
            mdns_services: vec![MdnsService { service: "_ipp._tcp".into(), instance: "HP".into(), port: 631, txt: BTreeMap::new() }],
            ..Default::default()
        };
        let d = lan(&host(40), &iface(), Some(&ProbeResult::default()), Some(&disc), None, false);
        assert_eq!((d.kind, d.verdict), (Kind::Printer, Verdict::Known));
    }

    #[test]
    fn airplay_explains_rtsp() {
        let probe = ProbeResult {
            open_ports: vec![7000],
            rtsp: vec![RtspInfo { port: 7000, status: 200, ..Default::default() }],
            ..Default::default()
        };
        let disc = DiscoveryInfo {
            mdns_services: vec![MdnsService { service: "_airplay._tcp".into(), instance: "Salon".into(), port: 7000, txt: BTreeMap::new() }],
            ..Default::default()
        };
        let d = lan(&host(41), &iface(), Some(&probe), Some(&disc), None, false);
        assert_eq!(d.verdict, Verdict::Known);
        assert_eq!(d.kind, Kind::Tv);
    }

    #[test]
    fn separated_airtag_is_suspect() {
        let mut o = obs();
        let mut p = vec![0x12, 0x19, 0x10];
        p.resize(27, 0xAB);
        o.manufacturer.insert(0x004C, p);
        let d = ble(&o);
        assert_eq!((d.kind, d.verdict), (Kind::Tracker, Verdict::Suspect));
        assert_eq!(d.label.as_ref().map(|l| l.en.as_str()), Some("AirTag away from its owner"));
    }

    #[test]
    fn iphone_nearby_is_known_phone() {
        let mut o = obs();
        o.manufacturer.insert(0x004C, vec![0x10, 0x05, 0x01, 0x18, 0x44, 0x33, 0x22]);
        let d = ble(&o);
        assert_eq!((d.kind, d.verdict), (Kind::Phone, Verdict::Known));
    }

    #[test]
    fn smarttag_states() {
        let mut o = obs();
        o.service_data.insert("0000fd5a-0000-1000-8000-00805f9b34fb".into(), vec![0x03; 20]);
        assert_eq!(ble(&o).verdict, Verdict::Suspect);
        o.service_data.insert("0000fd5a-0000-1000-8000-00805f9b34fb".into(), vec![0x05; 20]);
        let d = ble(&o);
        assert_eq!((d.kind, d.verdict), (Kind::Tracker, Verdict::Known));
    }

    #[test]
    fn matter_camera_vid_pid() {
        let mut o = obs();
        o.service_data.insert("0000fff6-0000-1000-8000-00805f9b34fb".into(), vec![0x00, 0x01, 0x0F, 0x92, 0x13, 0x01, 0x08, 0x00]);
        let d = ble(&o);
        assert_eq!((d.kind, d.verdict), (Kind::Camera, Verdict::Suspect));
    }

    #[test]
    fn wifi_rules() {
        let ap = |ssid: &str, auth: &str, connected: bool| WifiObservation {
            ssid: ssid.into(),
            bssid: [0x02, 0x11, 0x22, 0x33, 0x44, 0x55],
            rssi: -60,
            freq_mhz: 2437,
            auth: auth.into(),
            connected,
        };
        let d = wifi(&ap("MV28604495", "Open", false));
        assert_eq!((d.kind, d.verdict), (Kind::Camera, Verdict::Suspect));
        let d = wifi(&ap("Livebox-91F0", "WPA2", false));
        assert_eq!((d.kind, d.verdict), (Kind::Router, Verdict::Known));
        let d = wifi(&ap("Freebox-7A3C2", "WPA3", true));
        assert_eq!((d.kind, d.verdict, d.connected), (Kind::Router, Verdict::Known, true));
        let d = wifi(&ap("DIRECT-6B-HP OfficeJet 8020", "WPA2", false));
        assert_eq!(d.kind, Kind::Printer);
        let d = wifi(&ap("", "WPA2", false));
        assert_eq!(d.verdict, Verdict::Unknown);
    }

    #[test]
    fn onvif_scope_decoding() {
        let scopes = vec!["onvif://www.onvif.org/name/Front%20Door".to_owned(), "onvif://www.onvif.org/hardware/DS-2CD2143G0-I".to_owned()];
        assert_eq!(onvif_scope(&scopes, "name").as_deref(), Some("Front Door"));
        assert_eq!(onvif_scope(&scopes, "hardware").as_deref(), Some("DS-2CD2143G0-I"));
    }
}
