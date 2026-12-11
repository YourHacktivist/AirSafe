//! Shared data model.
//!
//! Sensors (`lan`, `ble`, `wifi`) produce raw *observations*. The `score` module turns
//! them into [`Device`] values, which are the only thing the UI receives.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::net::Ipv4Addr;

pub type Mac = [u8; 6];

/// Formats a MAC address as `AA:BB:CC:DD:EE:FF`.
pub fn fmt_mac(m: &Mac) -> String {
    format!(
        "{:02X}:{:02X}:{:02X}:{:02X}:{:02X}:{:02X}",
        m[0], m[1], m[2], m[3], m[4], m[5]
    )
}

/// Parses `AA:BB:CC:DD:EE:FF` or `aa-bb-cc-dd-ee-ff`.
pub fn parse_mac(s: &str) -> Option<Mac> {
    let mut out = [0u8; 6];
    let mut n = 0;
    for part in s.split([':', '-']) {
        if n == 6 {
            return None;
        }
        out[n] = u8::from_str_radix(part.trim(), 16).ok()?;
        n += 1;
    }
    (n == 6).then_some(out)
}

/// A locally administered address is usually a randomized "private" address (phones, laptops).
pub fn mac_is_random(m: &Mac) -> bool {
    m[0] & 0x02 != 0
}

pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// UI text in both supported languages.
#[derive(Debug, Clone, Serialize, PartialEq, Eq, Default)]
pub struct Txt {
    pub fr: String,
    pub en: String,
}

impl Txt {
    pub fn new(fr: impl Into<String>, en: impl Into<String>) -> Self {
        Self { fr: fr.into(), en: en.into() }
    }
}

/* ------------------------------------------------------------------ */
/* Network interface                                                   */
/* ------------------------------------------------------------------ */

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum IfKind {
    Wifi,
    Ethernet,
    Other,
}

/// The interface used for the LAN scan.
#[derive(Debug, Clone, Serialize)]
pub struct NetIface {
    /// Friendly name ("Wi-Fi", "Ethernet 2").
    pub name: String,
    /// OS interface index (Windows `IfIndex`).
    pub index: u32,
    pub kind: IfKind,
    pub ip: Ipv4Addr,
    pub prefix: u8,
    #[serde(skip)]
    pub mac: Option<Mac>,
    pub gateway: Option<Ipv4Addr>,
    #[serde(skip)]
    pub gateway_mac: Option<Mac>,
    /// SSID of the Wi-Fi network this interface is connected to.
    pub ssid: Option<String>,
}

/* ------------------------------------------------------------------ */
/* Raw observations: LAN                                               */
/* ------------------------------------------------------------------ */

/// A host that answered on the local network.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LanHost {
    pub ip: Ipv4Addr,
    pub mac: Option<Mac>,
}

/// Streamed by `lan::sys::sweep`.
#[derive(Debug, Clone)]
pub enum SweepEvent {
    Host(LanHost),
    Progress { done: u32, total: u32 },
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct HttpInfo {
    pub port: u16,
    pub tls: bool,
    pub status: u16,
    pub server: Option<String>,
    /// Realm of a `WWW-Authenticate` header.
    pub realm: Option<String>,
    /// Text of the HTML `<title>`.
    pub title: Option<String>,
    pub powered_by: Option<String>,
    /// `Location` header of a redirect.
    pub location: Option<String>,
    /// Up to 2 KiB of the body, lowercased, for keyword matching.
    #[serde(skip)]
    pub body_head: String,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct RtspInfo {
    pub port: u16,
    pub status: u16,
    pub server: Option<String>,
    /// `Public:` header (supported methods).
    pub public: Option<String>,
    pub realm: Option<String>,
}

/// Result of `lan::probe::probe` for one host.
#[derive(Debug, Clone, Default)]
pub struct ProbeResult {
    pub open_ports: Vec<u16>,
    pub http: Vec<HttpInfo>,
    pub rtsp: Vec<RtspInfo>,
    /// First line sent by the server on connect (FTP, Telnet, SSH...).
    pub banners: Vec<(u16, String)>,
}

#[derive(Debug, Clone, Default)]
pub struct MdnsService {
    /// Service type without domain, e.g. `_hap._tcp`.
    pub service: String,
    /// Instance name, e.g. `Living Room`.
    pub instance: String,
    pub port: u16,
    pub txt: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Default)]
pub struct UpnpInfo {
    pub server: Option<String>,
    pub st: Option<String>,
    pub location: Option<String>,
    pub device_type: Option<String>,
    pub friendly_name: Option<String>,
    pub manufacturer: Option<String>,
    pub model_name: Option<String>,
    pub model_number: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct OnvifInfo {
    /// `d:Types` values, e.g. `dn:NetworkVideoTransmitter`.
    pub types: Vec<String>,
    /// `d:Scopes` values, e.g. `onvif://www.onvif.org/hardware/DS-2CD2043G0-I`.
    pub scopes: Vec<String>,
    pub xaddrs: Vec<String>,
}

/// What multicast discovery protocols revealed about one IP.
#[derive(Debug, Clone, Default)]
pub struct DiscoveryInfo {
    /// Host names announced over mDNS, e.g. `Galaxy-S21.local`.
    pub mdns_names: Vec<String>,
    pub mdns_services: Vec<MdnsService>,
    pub upnp: Vec<UpnpInfo>,
    pub onvif: Option<OnvifInfo>,
}

/* ------------------------------------------------------------------ */
/* Raw observations: Bluetooth LE and Wi-Fi                            */
/* ------------------------------------------------------------------ */

/// Aggregated advertisement data of one BLE peripheral.
#[derive(Debug, Clone, Default)]
pub struct BleObservation {
    /// Stable identifier for the session (MAC on Windows/Linux, UUID on macOS).
    pub id: String,
    /// `AA:BB:CC:DD:EE:FF` when the platform exposes it.
    pub address: Option<String>,
    pub name: Option<String>,
    pub rssi: Option<i16>,
    pub tx_power: Option<i16>,
    /// Company identifier -> payload after the company id.
    pub manufacturer: BTreeMap<u16, Vec<u8>>,
    /// Advertised service UUIDs, lowercase 128-bit form.
    pub services: Vec<String>,
    /// Service UUID (lowercase 128-bit form) -> service data.
    pub service_data: BTreeMap<String, Vec<u8>>,
    pub first_seen: u64,
    pub last_seen: u64,
}

/// One access point seen in a Wi-Fi scan.
#[derive(Debug, Clone, Default)]
pub struct WifiObservation {
    /// Empty when the SSID is hidden.
    pub ssid: String,
    pub bssid: Mac,
    pub rssi: i16,
    /// Centre frequency in MHz, 0 when unknown.
    pub freq_mhz: u32,
    /// "Open", "WEP", "WPA", "WPA2", "WPA3" or "".
    pub auth: String,
    /// True for the BSS this computer is associated with.
    pub connected: bool,
}

/* ------------------------------------------------------------------ */
/* What the UI receives                                                */
/* ------------------------------------------------------------------ */

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    Lan,
    Ble,
    Wifi,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    Camera,
    Tracker,
    Router,
    Phone,
    Computer,
    Tv,
    Speaker,
    Printer,
    Iot,
    Audio,
    Wearable,
    Nas,
    Console,
    ThisDevice,
    Unknown,
}

/// Ordered from least to most worrying.
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[serde(rename_all = "kebab-case")]
pub enum Verdict {
    /// Nothing recognised ("Sans signature").
    Unknown,
    /// Recognised and harmless ("Identifié").
    Known,
    /// Needs a human look ("À vérifier").
    Check,
    /// Strong camera or tracker indicators ("Suspect").
    Suspect,
}

/// How an evidence line weighs on the verdict (drives its colour in the UI).
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Level {
    Strong,
    Medium,
    Weak,
    Reassuring,
}

#[derive(Debug, Clone, Serialize)]
pub struct Evidence {
    pub level: Level,
    pub text: Txt,
    /// Raw technical detail shown in monospace (banner, header, payload).
    pub detail: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Device {
    /// `lan:192.168.1.37`, `ble:AA:BB:..`, `wifi:AA:BB:..`
    pub id: String,
    pub source: Source,
    pub kind: Kind,
    pub verdict: Verdict,
    pub score: i32,
    /// What the device probably is ("Caméra IP probable").
    pub label: Option<Txt>,
    /// Name published by the device itself (host name, BLE name, SSID).
    pub name: Option<String>,
    pub vendor: Option<String>,
    pub ip: Option<String>,
    pub mac: Option<String>,
    pub mac_random: bool,
    pub rssi: Option<i16>,
    pub ports: Vec<u16>,
    pub evidence: Vec<Evidence>,
    /// URL of a web interface the user can open to check the device.
    pub web: Option<String>,
    pub gateway: bool,
    pub this_device: bool,
    pub connected: bool,
    /// Wi-Fi security of an access point ("WPA2", "Open").
    #[serde(skip_serializing_if = "Option::is_none")]
    pub security: Option<String>,
    /// Still being examined.
    pub pending: bool,
    pub first_seen: u64,
    pub last_seen: u64,
}

impl Device {
    pub fn new(id: String, source: Source) -> Self {
        let now = now_ms();
        Self {
            id,
            source,
            kind: Kind::Unknown,
            verdict: Verdict::Unknown,
            score: 0,
            label: None,
            name: None,
            vendor: None,
            ip: None,
            mac: None,
            mac_random: false,
            rssi: None,
            ports: Vec::new(),
            evidence: Vec::new(),
            web: None,
            gateway: false,
            this_device: false,
            connected: false,
            security: None,
            pending: false,
            first_seen: now,
            last_seen: now,
        }
    }
}

/* ------------------------------------------------------------------ */
/* Sensor states                                                       */
/* ------------------------------------------------------------------ */

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum BleState {
    Ready,
    /// Adapter present but radio switched off.
    Off,
    NoAdapter,
    /// The OS refused access (macOS privacy prompt, Linux permissions).
    Denied,
    Unsupported,
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum WifiState {
    Ready,
    /// Windows 11 24H2+ requires location access to list nearby networks.
    LocationDenied,
    NoAdapter,
    Off,
    /// Only built on Linux and macOS.
    #[cfg_attr(windows, allow(dead_code))]
    Unsupported,
}

/// Why the LAN scan cannot run.
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum NetError {
    /// No IPv4 interface is up.
    Disconnected,
    /// Only a 169.254.x.x address: DHCP failed.
    LinkLocal,
    /// Only virtual adapters (VPN, Hyper-V, VirtualBox, WSL).
    VirtualOnly,
    /// The address is not in a private range.
    NotPrivate,
}
