//! Bluetooth Low Energy advertisement scanner (btleplug).
//!
//! Passive by design: the scanner only listens to advertisements (and scan
//! responses where the platform requests them) and never connects to a
//! peripheral.
use crate::model::{now_ms, BleObservation, BleState};
use btleplug::api::{
    BDAddr, Central, CentralEvent, CentralState, Manager as _, Peripheral as _, PeripheralProperties,
    ScanFilter,
};
use btleplug::platform::{Adapter, Manager, PeripheralId};
use futures::StreamExt;
use std::collections::{BTreeMap, HashMap};
use std::future::Future;
use std::hash::Hash;
use std::time::Duration;
use tokio::sync::mpsc::UnboundedSender;
use tokio::time::{sleep_until, timeout, Instant, MissedTickBehavior};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

/// Upper bound for `state()`.
const STATE_TIMEOUT: Duration = Duration::from_secs(3);
/// Upper bound for opening the adapter, subscribing to events and starting the scan.
const OP_TIMEOUT: Duration = Duration::from_secs(3);
/// Upper bound for reading the cached properties of one peripheral.
const PROPS_TIMEOUT: Duration = Duration::from_millis(800);
/// Upper bound for `stop_scan` during cleanup.
const STOP_TIMEOUT: Duration = Duration::from_secs(2);
/// Minimum delay between two sends caused only by an RSSI change (ms).
const RSSI_MIN_INTERVAL_MS: u64 = 400;
/// Maximum number of peripherals tracked at once (oldest evicted beyond).
const MAX_DEVICES: usize = 2048;
/// Maximum entries per manufacturer / service-data map and service list.
const MAX_ENTRIES: usize = 16;
/// Maximum stored payload length per manufacturer / service-data entry.
const MAX_PAYLOAD: usize = 512;
/// Maximum characters kept from an advertised name.
const MAX_NAME_CHARS: usize = 64;

/// Adapter availability and name, without scanning.
pub async fn state() -> (BleState, Option<String>) {
    timeout(STATE_TIMEOUT, probe()).await.unwrap_or((BleState::Unsupported, None))
}

/// Listens to advertisements for `duration` (until cancelled when `None`).
pub async fn scan(
    duration: Option<Duration>,
    tx: UnboundedSender<BleObservation>,
    cancel: CancellationToken,
) -> Result<(), BleState> {
    if cancel.is_cancelled() {
        return Ok(());
    }
    let deadline = duration.map(|d| Instant::now() + d);

    let adapter = match guarded(open_adapter(), OP_TIMEOUT, &cancel, deadline).await {
        Guard::Done(r) => r?,
        Guard::TimedOut => return Err(BleState::Unsupported),
        Guard::Stopped => return Ok(()),
    };
    // Subscribe before starting the scan so no early advertisement is lost.
    let events = match guarded(adapter.events(), OP_TIMEOUT, &cancel, deadline).await {
        Guard::Done(r) => r.map_err(|e| classify(&e))?,
        Guard::TimedOut => return Err(BleState::Unsupported),
        Guard::Stopped => return Ok(()),
    };
    // The default filter accepts everything; WinRT uses active scanning,
    // BlueZ and CoreBluetooth report scan responses as well.
    match guarded(adapter.start_scan(ScanFilter::default()), OP_TIMEOUT, &cancel, deadline).await {
        Guard::Done(r) => r.map_err(|e| classify(&e))?,
        Guard::TimedOut => {
            stop(&adapter).await;
            return Err(BleState::Unsupported);
        }
        Guard::Stopped => {
            stop(&adapter).await;
            return Ok(());
        }
    }

    let mut tracker = Tracker::new(MAX_DEVICES);
    let mut result = run(&adapter, events, &mut tracker, &tx, &cancel, deadline).await;
    stop(&adapter).await;
    // A radio switched off or an authorization refused while listening reports no error:
    // a silent, empty scan must not read as "no device around".
    if result.is_ok() && tracker.is_empty() && !cancel.is_cancelled() {
        if let Ok(st) = adapter.adapter_state().await {
            if st != CentralState::PoweredOn {
                result = Err(not_ready());
            }
        }
    }
    // Deliver the latest RSSI of devices whose last update was rate-limited.
    for obs in tracker.flush(now_ms(), true) {
        if tx.send(obs).is_err() {
            break;
        }
    }
    result
}

/* ------------------------------------------------------------------ */
/* Adapter plumbing                                                    */
/* ------------------------------------------------------------------ */

async fn probe() -> (BleState, Option<String>) {
    let adapter = match first_adapter().await {
        Ok(a) => a,
        Err(s) => return (s, None),
    };
    let name = adapter.adapter_info().await.ok().and_then(|i| adapter_label(&i));
    let state = match adapter.adapter_state().await {
        Ok(s) => central_state(&s),
        Err(e) => classify(&e),
    };
    (state, name)
}

async fn first_adapter() -> Result<Adapter, BleState> {
    let manager = Manager::new().await.map_err(|e| classify(&e))?;
    let adapters = manager.adapters().await.map_err(|e| classify(&e))?;
    adapters.into_iter().next().ok_or(BleState::NoAdapter)
}

async fn open_adapter() -> Result<Adapter, BleState> {
    let adapter = first_adapter().await?;
    // A failing state query is not fatal: start_scan reports the real error.
    if let Ok(st) = adapter.adapter_state().await {
        match central_state(&st) {
            BleState::Ready => {}
            other => return Err(other),
        }
    }
    Ok(adapter)
}

async fn stop(adapter: &Adapter) {
    let _ = timeout(STOP_TIMEOUT, adapter.stop_scan()).await;
}

/// Cached properties of a peripheral; `None` when unknown to the adapter.
async fn fetch_props(adapter: &Adapter, id: &PeripheralId) -> Option<PeripheralProperties> {
    let peripheral = adapter.peripheral(id).await.ok()?;
    peripheral.properties().await.ok().flatten()
}

/// Event loop: merges advertisements until the deadline, cancellation,
/// the end of the event stream or the receiver going away.
async fn run<S>(
    adapter: &Adapter,
    mut events: S,
    tracker: &mut Tracker<PeripheralId>,
    tx: &UnboundedSender<BleObservation>,
    cancel: &CancellationToken,
    deadline: Option<Instant>,
) -> Result<(), BleState>
where
    S: futures::Stream<Item = CentralEvent> + Unpin,
{
    let mut flush = tokio::time::interval(Duration::from_millis(RSSI_MIN_INTERVAL_MS));
    flush.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        let event = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Ok(()),
            _ = sleep_opt(deadline) => return Ok(()),
            _ = flush.tick() => {
                for obs in tracker.flush(now_ms(), false) {
                    if tx.send(obs).is_err() {
                        return Ok(());
                    }
                }
                continue;
            }
            ev = events.next() => match ev {
                Some(ev) => ev,
                None => return Ok(()),
            },
        };
        let (pid, update) = match event {
            CentralEvent::DeviceDiscovered(id) | CentralEvent::DeviceUpdated(id) => (id, None),
            CentralEvent::ManufacturerDataAdvertisement { id, manufacturer_data } => {
                (id, Some(Update::Manufacturer(manufacturer_data)))
            }
            CentralEvent::ServiceDataAdvertisement { id, service_data } => {
                (id, Some(Update::ServiceData(service_data)))
            }
            CentralEvent::ServicesAdvertisement { id, services } => (id, Some(Update::Services(services))),
            CentralEvent::RssiUpdate { id, rssi } => (id, Some(Update::Rssi(rssi))),
            CentralEvent::StateUpdate(CentralState::PoweredOff) => return Err(BleState::Off),
            _ => continue,
        };
        let known = tracker.contains(&pid);
        // Properties are re-read on discovery/update events and on first
        // sight, so the stable id can use the hardware address.
        let props = if update.is_none() || !known {
            match guarded(fetch_props(adapter, &pid), PROPS_TIMEOUT, cancel, deadline).await {
                Guard::Done(p) => p,
                Guard::TimedOut => None,
                Guard::Stopped => return Ok(()),
            }
        } else {
            None
        };
        let now = now_ms();
        if !known {
            let addr = props.as_ref().map(|p| p.address).unwrap_or_default();
            tracker.insert(pid.clone(), choose_id(addr, &pid.to_string()), now);
        }
        let updates = props.map(|p| Update::Props(Box::new(p))).into_iter().chain(update);
        if let Some(obs) = tracker.apply(&pid, updates, now) {
            if tx.send(obs).is_err() {
                return Ok(());
            }
        }
    }
}

/// Outcome of an await bounded by a timeout, a deadline and a token.
enum Guard<T> {
    Done(T),
    TimedOut,
    /// Cancelled or scan deadline reached.
    Stopped,
}

async fn guarded<F: Future>(
    fut: F,
    limit: Duration,
    cancel: &CancellationToken,
    deadline: Option<Instant>,
) -> Guard<F::Output> {
    tokio::select! {
        biased;
        _ = cancel.cancelled() => Guard::Stopped,
        _ = sleep_opt(deadline) => Guard::Stopped,
        r = timeout(limit, fut) => r.map_or(Guard::TimedOut, Guard::Done),
    }
}

async fn sleep_opt(deadline: Option<Instant>) {
    match deadline {
        Some(d) => sleep_until(d).await,
        None => std::future::pending().await,
    }
}

/* ------------------------------------------------------------------ */
/* Pure helpers                                                        */
/* ------------------------------------------------------------------ */

fn central_state(s: &CentralState) -> BleState {
    match s {
        CentralState::PoweredOn => BleState::Ready,
        CentralState::PoweredOff => BleState::Off,
        // CoreBluetooth reports Unknown while the permission prompt is pending, so it may
        // still work there. WinRT uses it for a radio disabled by a switch or flight mode.
        CentralState::Unknown if cfg!(target_vendor = "apple") => BleState::Ready,
        CentralState::Unknown => BleState::Off,
    }
}

/// State to report when the adapter is not powered on after a scan that saw nothing.
fn not_ready() -> BleState {
    if cfg!(target_vendor = "apple") { BleState::Denied } else { BleState::Off }
}

fn classify(e: &btleplug::Error) -> BleState {
    match e {
        btleplug::Error::PermissionDenied => BleState::Denied,
        btleplug::Error::NoAdapterAvailable => BleState::NoAdapter,
        other => classify_text(&other.to_string()),
    }
}

/// Maps an OS / D-Bus error message to a state.
fn classify_text(msg: &str) -> BleState {
    let m = msg.to_ascii_lowercase();
    // WinRT messages are localized: match the language-neutral HRESULT first.
    if m.contains("0x80070005") {
        return BleState::Denied;
    }
    if m.contains("0x80070015") || m.contains("0x8007048f") {
        return BleState::Off;
    }
    let has = |keys: &[&str]| keys.iter().any(|k| m.contains(k));
    if has(&["denied", "not authorized", "notauthorized", "notpermitted", "not permitted", "permission", "unauthorized"]) {
        BleState::Denied
    } else if has(&["notready", "not ready", "powered off", "poweredoff", "rfkill"]) {
        BleState::Off
    } else if has(&["no adapter", "no bluetooth adapter", "no such adapter", "adapter not found"]) {
        BleState::NoAdapter
    } else {
        BleState::Unsupported
    }
}

/// Human label for `adapter_info()` output.
fn adapter_label(info: &str) -> Option<String> {
    let info = info.trim();
    match info {
        "" => None,
        // WinRT backend returns a fixed placeholder.
        "WinRT" => Some("Windows Bluetooth".to_string()),
        _ => Some(info.chars().filter(|c| !c.is_control()).take(MAX_NAME_CHARS).collect()),
    }
}

/// Address text when the platform exposes one, otherwise the peripheral id.
fn choose_id(addr: BDAddr, fallback: &str) -> String {
    if addr == BDAddr::default() {
        fallback.to_string()
    } else {
        addr.to_string()
    }
}

/// Strips control characters and bounds the length of an advertised name.
fn clean_name(raw: &str) -> Option<String> {
    let s: String = raw.chars().filter(|c| !c.is_control()).take(MAX_NAME_CHARS).collect();
    let s = s.trim();
    (!s.is_empty()).then(|| s.to_string())
}

/// RSSI values 0 and <= -127 / >= 127 mean "unavailable" on several stacks.
fn valid_rssi(r: i16) -> bool {
    r != 0 && (-126..=20).contains(&r)
}

fn uuid_text(u: &Uuid) -> String {
    u.hyphenated().to_string()
}

/// One piece of advertisement data for a peripheral.
#[derive(Debug)]
enum Update {
    Props(Box<PeripheralProperties>),
    Manufacturer(HashMap<u16, Vec<u8>>),
    ServiceData(HashMap<Uuid, Vec<u8>>),
    Services(Vec<Uuid>),
    Rssi(i16),
}

/// What a merge changed, ordered by importance.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Change {
    None,
    Rssi,
    Content,
}

fn set_opt<T: PartialEq>(slot: &mut Option<T>, v: T) -> bool {
    if slot.as_ref() == Some(&v) {
        false
    } else {
        *slot = Some(v);
        true
    }
}

fn content(changed: bool) -> Change {
    if changed {
        Change::Content
    } else {
        Change::None
    }
}

fn merge_map<K: Ord>(map: &mut BTreeMap<K, Vec<u8>>, entries: impl IntoIterator<Item = (K, Vec<u8>)>) -> Change {
    let mut changed = false;
    for (k, mut v) in entries {
        v.truncate(MAX_PAYLOAD);
        let full = map.len() >= MAX_ENTRIES;
        match map.get_mut(&k) {
            Some(old) if *old == v => {}
            Some(old) => {
                *old = v;
                changed = true;
            }
            None if !full => {
                map.insert(k, v);
                changed = true;
            }
            None => {}
        }
    }
    content(changed)
}

fn merge_services(list: &mut Vec<String>, services: &[Uuid]) -> Change {
    let mut changed = false;
    for u in services {
        let s = uuid_text(u);
        if list.len() < MAX_ENTRIES && !list.contains(&s) {
            list.push(s);
            changed = true;
        }
    }
    content(changed)
}

fn merge_rssi(obs: &mut BleObservation, rssi: i16) -> Change {
    if valid_rssi(rssi) && set_opt(&mut obs.rssi, rssi) {
        Change::Rssi
    } else {
        Change::None
    }
}

/// Merges one update into `obs`; never erases known data.
fn merge(obs: &mut BleObservation, update: Update, now: u64) -> Change {
    obs.last_seen = obs.last_seen.max(now);
    match update {
        Update::Props(p) => {
            let mut c = Change::None;
            if p.address != BDAddr::default() {
                c = c.max(content(set_opt(&mut obs.address, p.address.to_string())));
            }
            // BlueZ fills local_name with the alias, which falls back to the address
            // ("AA-BB-..."): prefer the advertised name and drop that placeholder.
            let dashed = p.address.to_string().replace(':', "-");
            let name = p.advertisement_name.as_deref().and_then(clean_name).or_else(|| {
                p.local_name.as_deref().filter(|n| !n.eq_ignore_ascii_case(&dashed)).and_then(clean_name)
            });
            if let Some(n) = name {
                c = c.max(content(set_opt(&mut obs.name, n)));
            }
            if let Some(t) = p.tx_power_level {
                c = c.max(content(set_opt(&mut obs.tx_power, t)));
            }
            let p = *p;
            c = c.max(merge_map(&mut obs.manufacturer, p.manufacturer_data));
            c = c.max(merge_map(&mut obs.service_data, p.service_data.into_iter().map(|(k, v)| (uuid_text(&k), v))));
            c = c.max(merge_services(&mut obs.services, &p.services));
            if let Some(r) = p.rssi {
                c = c.max(merge_rssi(obs, r));
            }
            c
        }
        Update::Manufacturer(m) => merge_map(&mut obs.manufacturer, m),
        Update::ServiceData(d) => merge_map(&mut obs.service_data, d.into_iter().map(|(k, v)| (uuid_text(&k), v))),
        Update::Services(s) => merge_services(&mut obs.services, &s),
        Update::Rssi(r) => merge_rssi(obs, r),
    }
}

/// Send decision: always on first sight and content changes; RSSI-only
/// changes at most once per `RSSI_MIN_INTERVAL_MS`.
fn should_send(change: Change, last_sent: Option<u64>, now: u64) -> bool {
    match (change, last_sent) {
        (_, None) | (Change::Content, _) => true,
        (Change::Rssi, Some(t)) => now.saturating_sub(t) >= RSSI_MIN_INTERVAL_MS,
        (Change::None, Some(_)) => false,
    }
}

struct Entry {
    obs: BleObservation,
    last_sent: Option<u64>,
    /// An RSSI change was rate-limited and not delivered yet.
    pending: bool,
}

/// Bounded per-peripheral state with send rate limiting.
struct Tracker<K> {
    entries: HashMap<K, Entry>,
    cap: usize,
}

impl<K: Hash + Eq + Clone> Tracker<K> {
    fn new(cap: usize) -> Self {
        Self { entries: HashMap::new(), cap: cap.max(1) }
    }

    fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    fn contains(&self, key: &K) -> bool {
        self.entries.contains_key(key)
    }

    /// Starts tracking `key`, evicting the least recently seen entry when full.
    fn insert(&mut self, key: K, id: String, now: u64) {
        if self.entries.contains_key(&key) {
            return;
        }
        if self.entries.len() >= self.cap {
            let oldest = self.entries.iter().min_by_key(|(_, e)| e.obs.last_seen).map(|(k, _)| k.clone());
            if let Some(k) = oldest {
                self.entries.remove(&k);
            }
        }
        let obs = BleObservation { id, first_seen: now, last_seen: now, ..Default::default() };
        self.entries.insert(key, Entry { obs, last_sent: None, pending: false });
    }

    /// Merges `updates`; returns the observation when it must be sent.
    fn apply(&mut self, key: &K, updates: impl IntoIterator<Item = Update>, now: u64) -> Option<BleObservation> {
        let e = self.entries.get_mut(key)?;
        let mut change = Change::None;
        for u in updates {
            change = change.max(merge(&mut e.obs, u, now));
        }
        if should_send(change, e.last_sent, now) {
            e.last_sent = Some(now);
            e.pending = false;
            Some(e.obs.clone())
        } else {
            e.pending |= change == Change::Rssi;
            None
        }
    }

    /// Rate-limited observations now due (all pending ones when `force`).
    fn flush(&mut self, now: u64, force: bool) -> Vec<BleObservation> {
        let mut out = Vec::new();
        for e in self.entries.values_mut() {
            if e.pending && (force || should_send(Change::Rssi, e.last_sent, now)) {
                e.pending = false;
                e.last_sent = Some(now);
                out.push(e.obs.clone());
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: [u8; 6] = [0xAA, 0xBB, 0xCC, 0xDD, 0xEE, 0xFF];

    fn props(name: Option<&str>, rssi: Option<i16>) -> Update {
        Update::Props(Box::new(PeripheralProperties {
            address: BDAddr::from(A),
            local_name: name.map(str::to_string),
            rssi,
            tx_power_level: Some(-8),
            ..Default::default()
        }))
    }

    #[test]
    fn id_prefers_non_zero_address() {
        assert_eq!(choose_id(BDAddr::from(A), "fallback"), "AA:BB:CC:DD:EE:FF");
        assert_eq!(choose_id(BDAddr::default(), "1234-uuid"), "1234-uuid");
    }

    #[test]
    fn merge_props_and_keep_known_data() {
        let mut o = BleObservation::default();
        assert_eq!(merge(&mut o, props(Some(" Tile\u{0} "), Some(-60)), 10), Change::Content);
        assert_eq!(o.name.as_deref(), Some("Tile"));
        assert_eq!(o.address.as_deref(), Some("AA:BB:CC:DD:EE:FF"));
        assert_eq!((o.rssi, o.tx_power, o.last_seen), (Some(-60), Some(-8), 10));
        assert_eq!(merge(&mut o, props(Some("Tile"), Some(-60)), 20), Change::None);
        assert_eq!(merge(&mut o, props(None, Some(-70)), 30), Change::Rssi);
        assert_eq!(o.name.as_deref(), Some("Tile"), "missing name must not erase");
        assert_eq!(merge(&mut o, Update::Rssi(127), 40), Change::None);
        assert_eq!(merge(&mut o, Update::Rssi(0), 40), Change::None);
        assert_eq!(o.rssi, Some(-70));
        assert_eq!(o.last_seen, 40);
    }

    #[test]
    fn merge_advertisement_maps() {
        let mut o = BleObservation::default();
        let m = HashMap::from([(0x004C_u16, vec![0x12, 0x19])]);
        assert_eq!(merge(&mut o, Update::Manufacturer(m.clone()), 1), Change::Content);
        assert_eq!(merge(&mut o, Update::Manufacturer(m), 2), Change::None);
        assert_eq!(o.manufacturer.get(&0x004C), Some(&vec![0x12, 0x19]));

        let u = Uuid::from_u128(0x0000FEED_0000_1000_8000_00805F9B34FB);
        let text = "0000feed-0000-1000-8000-00805f9b34fb";
        let d = HashMap::from([(u, vec![1, 2, 3])]);
        assert_eq!(merge(&mut o, Update::ServiceData(d), 3), Change::Content);
        assert_eq!(o.service_data.get(text), Some(&vec![1, 2, 3]));
        assert_eq!(merge(&mut o, Update::Services(vec![u, u]), 4), Change::Content);
        assert_eq!(merge(&mut o, Update::Services(vec![u]), 5), Change::None);
        assert_eq!(o.services, vec![text.to_string()]);
    }

    #[test]
    fn merge_is_bounded() {
        let mut o = BleObservation::default();
        let big: HashMap<u16, Vec<u8>> = (0..100).map(|i| (i, vec![0; 2000])).collect();
        merge(&mut o, Update::Manufacturer(big), 1);
        assert_eq!(o.manufacturer.len(), MAX_ENTRIES);
        assert!(o.manufacturer.values().all(|v| v.len() == MAX_PAYLOAD));
        let many: Vec<Uuid> = (0..100).map(Uuid::from_u128).collect();
        merge(&mut o, Update::Services(many), 1);
        assert_eq!(o.services.len(), MAX_ENTRIES);
        let long = "x".repeat(500);
        assert_eq!(clean_name(&long).map(|s| s.chars().count()), Some(MAX_NAME_CHARS));
        assert_eq!(clean_name(" \n "), None);
    }

    #[test]
    fn send_decision() {
        assert!(should_send(Change::None, None, 0));
        assert!(should_send(Change::Content, Some(1000), 1001));
        assert!(!should_send(Change::Rssi, Some(1000), 1399));
        assert!(should_send(Change::Rssi, Some(1000), 1400));
        assert!(!should_send(Change::None, Some(0), 10_000));
    }

    #[test]
    fn tracker_rate_limits_and_flushes() {
        let mut t = Tracker::new(8);
        t.insert("p1", "AA:BB:CC:DD:EE:FF".into(), 1000);
        let first = t.apply(&"p1", [props(Some("Cam"), Some(-50))], 1000);
        assert_eq!(first.map(|o| (o.id, o.first_seen)), Some(("AA:BB:CC:DD:EE:FF".to_string(), 1000)));
        assert!(t.apply(&"p1", [Update::Rssi(-55)], 1100).is_none());
        assert!(t.flush(1200, false).is_empty());
        let due = t.flush(1400, false);
        assert_eq!(due.first().and_then(|o| o.rssi), Some(-55));
        assert!(t.flush(5000, false).is_empty(), "nothing pending anymore");
        assert!(t.apply(&"p1", [Update::Rssi(-60)], 1500).is_none());
        let m = HashMap::from([(6_u16, vec![1])]);
        assert!(t.apply(&"p1", [Update::Manufacturer(m)], 1510).is_some(), "content bypasses limit");
        assert!(t.flush(9999, true).is_empty(), "content send cleared pending");
        assert!(t.apply(&"unknown", [Update::Rssi(-40)], 1).is_none());
    }

    #[test]
    fn tracker_evicts_least_recently_seen() {
        let mut t = Tracker::new(2);
        t.insert(1, "a".into(), 10);
        t.insert(2, "b".into(), 20);
        t.apply(&1, [Update::Rssi(-40)], 30);
        t.insert(3, "c".into(), 40);
        assert!(t.contains(&1) && t.contains(&3) && !t.contains(&2));
    }

    #[test]
    fn error_classification() {
        assert_eq!(classify(&btleplug::Error::PermissionDenied), BleState::Denied);
        assert_eq!(classify(&btleplug::Error::NoAdapterAvailable), BleState::NoAdapter);
        assert_eq!(classify_text("Access is denied. (0x80070005)"), BleState::Denied);
        assert_eq!(classify_text("org.bluez.Error.NotReady: Resource Not Ready"), BleState::Off);
        assert_eq!(classify_text("org.freedesktop.DBus.Error.ServiceUnknown"), BleState::Unsupported);
        assert_eq!(central_state(&CentralState::PoweredOff), BleState::Off);
        assert_eq!(central_state(&CentralState::PoweredOn), BleState::Ready);
        #[cfg(windows)]
        assert_eq!(central_state(&CentralState::Unknown), BleState::Off);
        assert_eq!(classify_text("Error { code: HRESULT(0x80070005), message: \"Accès refusé.\" }"), BleState::Denied);
    }

    #[test]
    fn adapter_labels() {
        assert_eq!(adapter_label("WinRT").as_deref(), Some("Windows Bluetooth"));
        assert_eq!(adapter_label(" hci0 (usb:v1D6Bp0246d0540) ").as_deref(), Some("hci0 (usb:v1D6Bp0246d0540)"));
        assert_eq!(adapter_label("  "), None);
    }
}
