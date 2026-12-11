//! Nearby Wi-Fi access points.
//!
//! Windows uses the Native Wifi API (no admin rights needed), Linux asks NetworkManager
//! through `nmcli`. macOS is not supported.
#[cfg(any(windows, target_os = "linux", test))]
use crate::model::Mac;
use crate::model::{WifiObservation, WifiState};
#[cfg(any(windows, target_os = "linux", test))]
use std::collections::BTreeMap;

#[cfg(target_os = "linux")]
use linux as sys;
#[cfg(windows)]
use win as sys;

/// Upper bound on access points kept from one scan.
#[cfg(any(windows, target_os = "linux", test))]
const MAX_BSS: usize = 1024;

/// Triggers a fresh scan and lists every BSS in range.
pub async fn scan() -> Result<Vec<WifiObservation>, WifiState> {
    #[cfg(any(windows, target_os = "linux"))]
    {
        tokio::task::spawn_blocking(sys::scan)
            .await
            .unwrap_or(Err(WifiState::NoAdapter))
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        Err(WifiState::Unsupported)
    }
}

/// Whether listing networks is possible right now, without scanning.
pub async fn state() -> WifiState {
    #[cfg(any(windows, target_os = "linux"))]
    {
        tokio::task::spawn_blocking(sys::state)
            .await
            .unwrap_or(WifiState::NoAdapter)
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        WifiState::Unsupported
    }
}

/// SSID of the network a Wi-Fi adapter is connected to.
pub fn current_ssid() -> Option<String> {
    #[cfg(any(windows, target_os = "linux"))]
    {
        sys::current_ssid()
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        None
    }
}

/// Opens the OS page where the user grants location access (Windows).
pub fn open_location_settings() -> bool {
    #[cfg(windows)]
    {
        std::process::Command::new("explorer.exe")
            .arg("ms-settings:privacy-location")
            .spawn()
            .is_ok()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/* ------------------------------------------------------------------ */
/* Pure helpers                                                        */
/* ------------------------------------------------------------------ */

/// Adds `o` to the set keyed by BSSID, keeping the strongest RSSI and the connected flag.
#[cfg(any(windows, target_os = "linux", test))]
fn merge(map: &mut BTreeMap<Mac, WifiObservation>, o: WifiObservation) {
    if let Some(prev) = map.get_mut(&o.bssid) {
        prev.connected |= o.connected;
        if o.rssi > prev.rssi {
            prev.rssi = o.rssi;
        }
        if prev.ssid.is_empty() {
            prev.ssid = o.ssid;
        }
    } else if map.len() < MAX_BSS {
        map.insert(o.bssid, o);
    }
}

/// Decodes raw SSID bytes (lossy UTF-8); empty for hidden networks (no or all-zero bytes).
#[cfg(any(windows, test))]
fn decode_ssid(raw: &[u8]) -> String {
    let end = raw.iter().rposition(|&b| b != 0).map_or(0, |i| i + 1);
    raw.get(..end)
        .map(|s| String::from_utf8_lossy(s).into_owned())
        .unwrap_or_default()
}

#[cfg(any(windows, test))]
const IE_RSN: u8 = 48;
#[cfg(any(windows, test))]
const IE_VENDOR: u8 = 221;
/// Microsoft OUI 00-50-F2, vendor type 1: legacy WPA.
#[cfg(any(windows, test))]
const WPA_VENDOR_PREFIX: [u8; 4] = [0x00, 0x50, 0xF2, 0x01];
/// Capability information "Privacy" bit: WEP when no RSN/WPA element is present.
#[cfg(any(windows, test))]
const CAP_PRIVACY: u16 = 0x0010;

/// Security label ("Open", "WEP", "WPA", "WPA2", "WPA3") from beacon information elements.
#[cfg(any(windows, test))]
fn auth_from_ies(ies: &[u8], capability: u16) -> &'static str {
    let mut rsn = None;
    let mut wpa = false;
    let mut rest = ies;
    while let [id, len, tail @ ..] = rest {
        let Some((body, next)) = tail.split_at_checked(usize::from(*len)) else {
            break;
        };
        match *id {
            IE_RSN if rsn.is_none() => rsn = Some(rsn_auth(body)),
            IE_VENDOR if body.starts_with(&WPA_VENDOR_PREFIX) => wpa = true,
            _ => {}
        }
        rest = next;
    }
    match rsn {
        Some(a) => a,
        None if wpa => "WPA",
        None if capability & CAP_PRIVACY != 0 => "WEP",
        None => "Open",
    }
}

/// "WPA3" when the RSN element advertises SAE without any PSK suite, else "WPA2".
#[cfg(any(windows, test))]
fn rsn_auth(body: &[u8]) -> &'static str {
    let (mut sae, mut psk) = (false, false);
    if let Some((list, count)) = rsn_akm_suites(body) {
        for suite in list.chunks_exact(4).take(count) {
            if let [0x00, 0x0F, 0xAC, kind] = suite {
                match kind {
                    2 | 4 | 6 => psk = true,       // PSK, FT-PSK, PSK-SHA256
                    8 | 9 | 24 | 25 => sae = true, // SAE, FT-SAE, SAE-EXT-KEY, FT-SAE-EXT-KEY
                    _ => {}
                }
            }
        }
    }
    if sae && !psk {
        "WPA3"
    } else {
        "WPA2"
    }
}

/// AKM suite bytes and declared suite count of an RSN element body.
#[cfg(any(windows, test))]
fn rsn_akm_suites(body: &[u8]) -> Option<(&[u8], usize)> {
    // version(2) group cipher(4) pairwise count(2) pairwise(4n) AKM count(2) AKM(4m)
    let pairwise = usize::from(u16::from_le_bytes([*body.get(6)?, *body.get(7)?]));
    let at = 8 + pairwise * 4;
    let count = usize::from(u16::from_le_bytes([*body.get(at)?, *body.get(at + 1)?]));
    Some((body.get(at + 2..)?, count))
}

/* ------------------------------------------------------------------ */
/* Windows: Native Wifi API                                            */
/* ------------------------------------------------------------------ */

#[cfg(windows)]
mod win {
    use super::{auth_from_ies, decode_ssid, merge, MAX_BSS};
    use crate::model::{Mac, WifiObservation, WifiState};
    use std::collections::BTreeMap;
    use std::ffi::c_void;
    use std::mem::{offset_of, size_of};
    use std::ptr::null_mut;
    use std::sync::{Condvar, Mutex};
    use std::time::{Duration, Instant};
    use windows::core::GUID;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::NetworkManagement::WiFi::{
        dot11_BSS_type_any, dot11_radio_state_off, wlan_interface_state_connected,
        wlan_intf_opcode_current_connection, wlan_intf_opcode_radio_state,
        wlan_notification_acm_scan_complete, wlan_notification_acm_scan_fail, WlanCloseHandle,
        WlanEnumInterfaces, WlanFreeMemory, WlanGetNetworkBssList, WlanOpenHandle,
        WlanQueryInterface, WlanRegisterNotification, WlanScan, DOT11_SSID, L2_NOTIFICATION_DATA,
        WLAN_API_VERSION_2_0, WLAN_BSS_ENTRY, WLAN_BSS_LIST, WLAN_CONNECTION_ATTRIBUTES,
        WLAN_INTERFACE_INFO, WLAN_INTERFACE_INFO_LIST, WLAN_INTF_OPCODE,
        WLAN_NOTIFICATION_SOURCE_ACM, WLAN_PHY_RADIO_STATE, WLAN_RADIO_STATE,
    };

    const ERROR_ACCESS_DENIED: u32 = 5;
    /// Returned while the radio is switched off.
    const ERROR_NDIS_DOT11_POWER_STATE_INVALID: u32 = 0x8034_2002;
    const MAX_IFACES: usize = 16;
    const SCAN_TIMEOUT: Duration = Duration::from_secs(4);
    const SCAN_FALLBACK_WAIT: Duration = Duration::from_millis(3500);

    /// WLAN client handle, closed on drop.
    struct Client(HANDLE);

    impl Client {
        fn open() -> Result<Self, u32> {
            let mut version = 0u32;
            let mut handle = HANDLE(null_mut());
            // SAFETY: both out pointers are valid locals.
            let rc =
                unsafe { WlanOpenHandle(WLAN_API_VERSION_2_0, None, &mut version, &mut handle) };
            if rc == 0 && !handle.0.is_null() {
                Ok(Self(handle))
            } else {
                Err(rc)
            }
        }
    }

    impl Drop for Client {
        fn drop(&mut self) {
            // SAFETY: the handle came from WlanOpenHandle and is closed once. This also waits for
            // any notification callback still running on it.
            unsafe { WlanCloseHandle(self.0, None) };
        }
    }

    /// Buffer allocated by the WLAN service, released with WlanFreeMemory on drop.
    struct WlanMem<T>(*mut T);

    impl<T> WlanMem<T> {
        fn null() -> Self {
            Self(null_mut())
        }
    }

    impl<T> Drop for WlanMem<T> {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: non-null pointers stored here are only ever set by WLAN API out parameters.
                unsafe { WlanFreeMemory(self.0 as *const c_void) };
            }
        }
    }

    /// Scan completion state shared with the notification callback.
    #[derive(Default)]
    struct ScanSignal {
        done: Mutex<Vec<GUID>>,
        cv: Condvar,
    }

    impl ScanSignal {
        /// Blocks until every interface in `pending` reported completion or failure, or `deadline`.
        fn wait(&self, pending: &[GUID], deadline: Instant) {
            let Ok(mut done) = self.done.lock() else {
                return;
            };
            loop {
                if pending.iter().all(|g| done.contains(g)) {
                    return;
                }
                let Some(left) = deadline
                    .checked_duration_since(Instant::now())
                    .filter(|d| !d.is_zero())
                else {
                    return;
                };
                match self.cv.wait_timeout(done, left) {
                    Ok((guard, _)) => done = guard,
                    Err(_) => return,
                }
            }
        }
    }

    /// Called by the WLAN service on its own thread. Must not panic or block.
    unsafe extern "system" fn on_notification(data: *mut L2_NOTIFICATION_DATA, ctx: *mut c_void) {
        if data.is_null() || ctx.is_null() {
            return;
        }
        // SAFETY: the service passes a valid notification for the duration of the call.
        let (source, code, guid) = unsafe {
            (
                (*data).NotificationSource,
                (*data).NotificationCode,
                (*data).InterfaceGuid,
            )
        };
        let done_codes = [
            wlan_notification_acm_scan_complete.0 as u32,
            wlan_notification_acm_scan_fail.0 as u32,
        ];
        if source != WLAN_NOTIFICATION_SOURCE_ACM || !done_codes.contains(&code) {
            return;
        }
        // SAFETY: ctx is the ScanSignal owned by `Notifier`, which outlives its client handle.
        let signal = unsafe { &*(ctx as *const ScanSignal) };
        if let Ok(mut done) = signal.done.lock() {
            if !done.contains(&guid) && done.len() < MAX_IFACES {
                done.push(guid);
            }
            signal.cv.notify_all();
        }
    }

    /// ACM notification registration on a dedicated client handle.
    /// Field order matters: `client` is closed (waiting for running callbacks) before `signal` is freed.
    struct Notifier {
        _client: Client,
        signal: Box<ScanSignal>,
    }

    impl Notifier {
        fn register() -> Option<Self> {
            let client = Client::open().ok()?;
            let signal = Box::<ScanSignal>::default();
            let ctx = &*signal as *const ScanSignal as *const c_void;
            // SAFETY: valid handle; ctx stays alive until after the handle is closed (see field order).
            let rc = unsafe {
                WlanRegisterNotification(
                    client.0,
                    WLAN_NOTIFICATION_SOURCE_ACM,
                    true,
                    Some(on_notification),
                    Some(ctx),
                    None,
                    None,
                )
            };
            (rc == 0).then_some(Self {
                _client: client,
                signal,
            })
        }
    }

    fn interfaces(c: &Client) -> Result<Vec<GUID>, u32> {
        let mut list = WlanMem::<WLAN_INTERFACE_INFO_LIST>::null();
        // SAFETY: valid handle and out pointer.
        let rc = unsafe { WlanEnumInterfaces(c.0, None, &mut list.0) };
        if rc != 0 {
            return Err(rc);
        }
        if list.0.is_null() {
            return Ok(Vec::new());
        }
        let p = list.0;
        // SAFETY: on success the buffer holds dwNumberOfItems WLAN_INTERFACE_INFO entries.
        let n = (unsafe { (*p).dwNumberOfItems } as usize).min(MAX_IFACES);
        let base = unsafe { &raw const (*p).InterfaceInfo } as *const WLAN_INTERFACE_INFO;
        Ok((0..n)
            .map(|i| unsafe { (*base.add(i)).InterfaceGuid })
            .collect())
    }

    /// Raw WlanQueryInterface result and its size in bytes.
    fn query(c: &Client, guid: &GUID, op: WLAN_INTF_OPCODE) -> Option<(WlanMem<c_void>, usize)> {
        let mut size = 0u32;
        let mut data = WlanMem::<c_void>::null();
        // SAFETY: valid handle, GUID and out pointers.
        let rc = unsafe { WlanQueryInterface(c.0, guid, op, None, &mut size, &mut data.0, None) };
        (rc == 0 && !data.0.is_null()).then_some((data, size as usize))
    }

    /// False only when every PHY reports its radio off (software or hardware switch).
    fn radio_on(c: &Client, guid: &GUID) -> bool {
        let Some((data, size)) = query(c, guid, wlan_intf_opcode_radio_state) else {
            return true;
        };
        let header = offset_of!(WLAN_RADIO_STATE, PhyRadioState);
        if size < header {
            return true;
        }
        let p = data.0 as *const WLAN_RADIO_STATE;
        // SAFETY: size covers the count; entries read are bounded by both the count and the size.
        let count = unsafe { (*p).dwNumberOfPhys } as usize;
        let n = count
            .min((size - header) / size_of::<WLAN_PHY_RADIO_STATE>())
            .min(64);
        if n == 0 {
            return true;
        }
        let phys = unsafe { &raw const (*p).PhyRadioState } as *const WLAN_PHY_RADIO_STATE;
        (0..n).any(|i| {
            let s = unsafe { phys.add(i).read() };
            s.dot11SoftwareRadioState != dot11_radio_state_off
                && s.dot11HardwareRadioState != dot11_radio_state_off
        })
    }

    fn ssid_string(s: &DOT11_SSID) -> String {
        let len = (s.uSSIDLength as usize).min(s.ucSSID.len());
        decode_ssid(s.ucSSID.get(..len).unwrap_or_default())
    }

    /// SSID and BSSID of the interface's current association.
    fn connection(c: &Client, guid: &GUID) -> Option<(String, Mac)> {
        let (data, size) = query(c, guid, wlan_intf_opcode_current_connection)?;
        if size < size_of::<WLAN_CONNECTION_ATTRIBUTES>() {
            return None;
        }
        let p = data.0 as *const WLAN_CONNECTION_ATTRIBUTES;
        // SAFETY: the buffer holds a full WLAN_CONNECTION_ATTRIBUTES (size checked).
        let (state, ssid, bssid) = unsafe {
            (
                (*p).isState,
                (*p).wlanAssociationAttributes.dot11Ssid,
                (*p).wlanAssociationAttributes.dot11Bssid,
            )
        };
        (state == wlan_interface_state_connected).then(|| (ssid_string(&ssid), bssid))
    }

    fn bss_list(c: &Client, guid: &GUID) -> Result<WlanMem<WLAN_BSS_LIST>, u32> {
        let mut list = WlanMem::<WLAN_BSS_LIST>::null();
        // SAFETY: valid handle, GUID and out pointer; no SSID filter.
        let rc = unsafe {
            WlanGetNetworkBssList(
                c.0,
                guid,
                None,
                dot11_BSS_type_any,
                false,
                None,
                &mut list.0,
            )
        };
        if rc == 0 {
            Ok(list)
        } else {
            Err(rc)
        }
    }

    /// Converts a BSS list buffer to observations (`connected` left false).
    ///
    /// # Safety
    /// `p` must be null or point to `dwTotalSize` readable bytes laid out as a WLAN_BSS_LIST.
    unsafe fn read_bss_list(p: *const WLAN_BSS_LIST) -> Vec<WifiObservation> {
        if p.is_null() {
            return Vec::new();
        }
        let (total, count) = unsafe { ((*p).dwTotalSize as usize, (*p).dwNumberOfItems as usize) };
        let start = offset_of!(WLAN_BSS_LIST, wlanBssEntries);
        let stride = size_of::<WLAN_BSS_ENTRY>();
        let n = count.min(total.saturating_sub(start) / stride).min(MAX_BSS);
        let base = p as *const u8;
        let mut out = Vec::with_capacity(n);
        for i in 0..n {
            let off = start + i * stride;
            // Fields are read one by one: the struct holds a `bool` mapped from a C BOOLEAN.
            let e = unsafe { base.add(off) } as *const WLAN_BSS_ENTRY;
            let (ssid, bssid, rssi, khz, cap, ie_off, ie_len) = unsafe {
                (
                    (*e).dot11Ssid,
                    (*e).dot11Bssid,
                    (*e).lRssi,
                    (*e).ulChCenterFrequency,
                    (*e).usCapabilityInformation,
                    (*e).ulIeOffset as usize,
                    (*e).ulIeSize as usize,
                )
            };
            let ie_start = off
                .checked_add(ie_off)
                .filter(|s| s.checked_add(ie_len).is_some_and(|end| end <= total));
            let ies: &[u8] = match ie_start {
                Some(s) if ie_len > 0 => {
                    // SAFETY: [s, s + ie_len) lies inside the dwTotalSize-byte buffer.
                    unsafe { std::slice::from_raw_parts(base.add(s), ie_len) }
                }
                _ => &[],
            };
            out.push(WifiObservation {
                ssid: ssid_string(&ssid),
                bssid,
                rssi: rssi.clamp(-128, 0) as i16,
                freq_mhz: khz / 1000,
                auth: auth_from_ies(ies, cap).to_string(),
                connected: false,
            });
        }
        out
    }

    fn list_error(code: u32) -> Option<WifiState> {
        match code {
            ERROR_ACCESS_DENIED => Some(WifiState::LocationDenied),
            ERROR_NDIS_DOT11_POWER_STATE_INVALID => Some(WifiState::Off),
            _ => None,
        }
    }

    /// Interfaces whose radio is on; NoAdapter or Off when there are none.
    fn usable_interfaces(c: &Client) -> Result<Vec<GUID>, WifiState> {
        let all = interfaces(c).map_err(|_| WifiState::NoAdapter)?;
        if all.is_empty() {
            return Err(WifiState::NoAdapter);
        }
        let on: Vec<GUID> = all.into_iter().filter(|g| radio_on(c, g)).collect();
        if on.is_empty() {
            Err(WifiState::Off)
        } else {
            Ok(on)
        }
    }

    pub fn scan() -> Result<Vec<WifiObservation>, WifiState> {
        let client = Client::open().map_err(|_| WifiState::NoAdapter)?;
        let ifaces = usable_interfaces(&client)?;
        // Register before triggering so that no completion is missed.
        let notifier = Notifier::register();
        let pending: Vec<GUID> = ifaces
            .iter()
            // SAFETY: valid handle and GUID; no SSID or IE filter.
            .filter(|g| unsafe { WlanScan(client.0, *g, None, None, None) } == 0)
            .copied()
            .collect();
        if !pending.is_empty() {
            match &notifier {
                Some(n) => n.signal.wait(&pending, Instant::now() + SCAN_TIMEOUT),
                None => std::thread::sleep(SCAN_FALLBACK_WAIT),
            }
        }
        drop(notifier);
        collect(&client, &ifaces)
    }

    fn collect(c: &Client, ifaces: &[GUID]) -> Result<Vec<WifiObservation>, WifiState> {
        let connected: Vec<Mac> = ifaces
            .iter()
            .filter_map(|g| connection(c, g))
            .map(|(_, b)| b)
            .collect();
        let mut map = BTreeMap::new();
        let (mut any_ok, mut denied, mut off) = (false, false, false);
        for g in ifaces {
            match bss_list(c, g) {
                Ok(list) => {
                    any_ok = true;
                    // SAFETY: the buffer comes from a successful WlanGetNetworkBssList call.
                    for mut o in unsafe { read_bss_list(list.0) } {
                        o.connected = connected.contains(&o.bssid);
                        merge(&mut map, o);
                    }
                }
                Err(code) => match list_error(code) {
                    Some(WifiState::LocationDenied) => denied = true,
                    Some(WifiState::Off) => off = true,
                    _ => {}
                },
            }
        }
        match (any_ok, denied, off) {
            (true, ..) => Ok(map.into_values().collect()),
            (false, true, _) => Err(WifiState::LocationDenied),
            (false, false, true) => Err(WifiState::Off),
            _ => Err(WifiState::NoAdapter),
        }
    }

    pub fn state() -> WifiState {
        let Ok(client) = Client::open() else {
            return WifiState::NoAdapter;
        };
        let ifaces = match usable_interfaces(&client) {
            Ok(v) => v,
            Err(s) => return s,
        };
        let Some(first) = ifaces.first() else {
            return WifiState::NoAdapter;
        };
        match bss_list(&client, first) {
            Ok(_) => WifiState::Ready,
            Err(code) => list_error(code).unwrap_or(WifiState::Ready),
        }
    }

    pub fn current_ssid() -> Option<String> {
        let client = Client::open().ok()?;
        interfaces(&client)
            .ok()?
            .iter()
            .filter_map(|g| connection(&client, g))
            .map(|(ssid, _)| ssid)
            .find(|s| !s.is_empty())
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn reads_synthetic_bss_list() {
            let start = offset_of!(WLAN_BSS_LIST, wlanBssEntries);
            let stride = size_of::<WLAN_BSS_ENTRY>();
            let ies = [
                48u8, 20, 1, 0, 0, 0x0F, 0xAC, 4, 1, 0, 0, 0x0F, 0xAC, 4, 1, 0, 0, 0x0F, 0xAC, 8,
                0, 0,
            ];
            let total = start + 2 * stride + ies.len();
            let mut buf = vec![0u64; total.div_ceil(8)];
            let p = buf.as_mut_ptr() as *mut u8;
            let mut e = WLAN_BSS_ENTRY::default();
            e.dot11Ssid.uSSIDLength = 4;
            e.dot11Ssid.ucSSID[..4].copy_from_slice(b"Home");
            e.dot11Bssid = [1, 2, 3, 4, 5, 6];
            e.lRssi = -55;
            e.ulChCenterFrequency = 5_180_000;
            e.ulIeOffset = (2 * stride) as u32; // relative to this (first) entry
            e.ulIeSize = ies.len() as u32;
            let mut bad = e;
            bad.dot11Bssid = [6, 5, 4, 3, 2, 1];
            bad.usCapabilityInformation = crate::wifi::CAP_PRIVACY;
            bad.ulIeSize = 10_000; // out of bounds: ignored
            unsafe {
                let list = p as *mut WLAN_BSS_LIST;
                (*list).dwTotalSize = total as u32;
                (*list).dwNumberOfItems = 5; // more than fit: clamped to 2
                (p.add(start) as *mut WLAN_BSS_ENTRY).write(e);
                (p.add(start + stride) as *mut WLAN_BSS_ENTRY).write(bad);
                std::ptr::copy_nonoverlapping(ies.as_ptr(), p.add(start + 2 * stride), ies.len());
                let got = read_bss_list(list);
                assert_eq!(got.len(), 2);
                assert_eq!(got[0].ssid, "Home");
                assert_eq!(got[0].bssid, [1, 2, 3, 4, 5, 6]);
                assert_eq!(got[0].rssi, -55);
                assert_eq!(got[0].freq_mhz, 5180);
                assert_eq!(got[0].auth, "WPA3");
                assert_eq!(got[1].auth, "WEP");
            }
        }
    }
}

/* ------------------------------------------------------------------ */
/* Linux: NetworkManager CLI                                           */
/* ------------------------------------------------------------------ */

/// Parsers for `nmcli -t` (terse) output.
#[cfg(any(target_os = "linux", test))]
mod nmcli {
    use super::merge;
    use crate::model::{parse_mac, WifiObservation};
    use std::collections::BTreeMap;

    /// Splits one terse line on ':' honouring the `\:` and `\\` escapes.
    pub(super) fn split_terse(line: &str) -> Vec<String> {
        let mut out = Vec::new();
        let mut cur = String::new();
        let mut chars = line.chars();
        while let Some(c) = chars.next() {
            match c {
                '\\' => cur.push(chars.next().unwrap_or('\\')),
                ':' => out.push(std::mem::take(&mut cur)),
                _ => cur.push(c),
            }
        }
        out.push(cur);
        out
    }

    /// dBm from NetworkManager's 0-100 signal quality, which maps -100..-40 dBm linearly.
    pub(super) fn signal_to_dbm(s: &str) -> i16 {
        let pct = s.trim().parse::<i16>().unwrap_or(0).clamp(0, 100);
        pct * 3 / 5 - 100
    }

    /// "2437 MHz" -> 2437; 0 when unknown.
    pub(super) fn parse_freq(s: &str) -> u32 {
        let s = s.trim();
        let digits = s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len());
        s.get(..digits).and_then(|d| d.parse().ok()).unwrap_or(0)
    }

    /// Strongest protocol in a SECURITY field such as "WPA1 WPA2" or "WPA2 WPA3".
    pub(super) fn strongest_security(s: &str) -> &'static str {
        let s = s.trim();
        if s.is_empty() || s == "--" {
            return "Open";
        }
        let rank = s
            .split_whitespace()
            .map(|t| match t {
                "WPA3" => 4,
                "WPA2" => 3,
                "WPA1" | "WPA" => 2,
                "WEP" | "802.1X" => 1,
                _ => 0,
            })
            .max()
            .unwrap_or(0);
        match rank {
            4 => "WPA3",
            3 => "WPA2",
            2 => "WPA",
            1 => "WEP",
            _ => "",
        }
    }

    /// One line of `-f IN-USE,SSID,BSSID,SIGNAL,FREQ,SECURITY`.
    pub(super) fn parse_list_line(line: &str) -> Option<WifiObservation> {
        let fields = split_terse(line);
        let [in_use, ssid, bssid, signal, freq, security] = fields.as_slice() else {
            return None;
        };
        Some(WifiObservation {
            ssid: ssid.clone(),
            bssid: parse_mac(bssid)?,
            rssi: signal_to_dbm(signal),
            freq_mhz: parse_freq(freq),
            auth: strongest_security(security).to_string(),
            connected: in_use.trim() == "*",
        })
    }

    pub(super) fn parse_list(out: &str) -> Vec<WifiObservation> {
        let mut map = BTreeMap::new();
        for o in out.lines().filter_map(parse_list_line) {
            merge(&mut map, o);
        }
        map.into_values().collect()
    }

    /// SSID from `-f ACTIVE,SSID device wifi list`.
    pub(super) fn active_ssid(out: &str) -> Option<String> {
        out.lines().find_map(|l| match split_terse(l).as_slice() {
            [active, ssid] if active == "yes" && !ssid.is_empty() => Some(ssid.clone()),
            _ => None,
        })
    }

    /// Whether `-f TYPE device` lists a Wi-Fi device.
    pub(super) fn has_wifi_device(out: &str) -> bool {
        out.lines()
            .any(|l| split_terse(l).first().is_some_and(|t| t == "wifi"))
    }
}

/// Runs a command with a hard timeout.
#[cfg(any(target_os = "linux", test))]
mod cmd {
    use std::io::{ErrorKind, Read};
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    const MAX_OUTPUT: u64 = 1 << 20;

    #[derive(Debug, PartialEq, Eq)]
    pub(super) enum CmdError {
        NotFound,
        Failed,
    }

    /// Stdout of a successful run (C locale, capped at 1 MiB); the child is killed on timeout.
    pub(super) fn run(program: &str, args: &[&str], timeout: Duration) -> Result<String, CmdError> {
        let mut child = Command::new(program)
            .args(args)
            .env("LC_ALL", "C.UTF-8")
            .env("LANGUAGE", "C")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| {
                if e.kind() == ErrorKind::NotFound {
                    CmdError::NotFound
                } else {
                    CmdError::Failed
                }
            })?;
        let reader = child.stdout.take().map(|out| {
            std::thread::spawn(move || {
                let mut buf = Vec::new();
                let _ = out.take(MAX_OUTPUT).read_to_end(&mut buf);
                buf
            })
        });
        let deadline = Instant::now() + timeout;
        let status = loop {
            match child.try_wait() {
                Ok(Some(st)) => break Some(st),
                Ok(None) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(50))
                }
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
            }
        };
        let out = reader.and_then(|r| r.join().ok()).unwrap_or_default();
        match status {
            Some(st) if st.success() => Ok(String::from_utf8_lossy(&out).into_owned()),
            _ => Err(CmdError::Failed),
        }
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use super::cmd::{run, CmdError};
    use super::nmcli;
    use crate::model::{WifiObservation, WifiState};
    use std::time::Duration;

    const NMCLI: &str = "nmcli";
    const SCAN_TIMEOUT: Duration = Duration::from_secs(8);
    const QUERY_TIMEOUT: Duration = Duration::from_secs(3);

    pub fn scan() -> Result<Vec<WifiObservation>, WifiState> {
        let args = [
            "-t",
            "-f",
            "IN-USE,SSID,BSSID,SIGNAL,FREQ,SECURITY",
            "device",
            "wifi",
            "list",
            "--rescan",
            "auto",
        ];
        let list = match run(NMCLI, &args, SCAN_TIMEOUT) {
            Ok(out) => nmcli::parse_list(&out),
            Err(CmdError::NotFound) => return Err(WifiState::Unsupported),
            // A rescan can outlast the timeout on dual-band adapters: fall back to NM's cache.
            Err(CmdError::Failed) => {
                let cached: Vec<&str> = args[..6].iter().copied().chain(["--rescan", "no"]).collect();
                match run(NMCLI, &cached, QUERY_TIMEOUT) {
                    Ok(out) => nmcli::parse_list(&out),
                    Err(_) => {
                        return Err(match state() {
                            WifiState::Ready => WifiState::NoAdapter,
                            s => s,
                        })
                    }
                }
            }
        };
        if !list.is_empty() {
            return Ok(list);
        }
        match state() {
            WifiState::Ready => Ok(list),
            s => Err(s),
        }
    }

    pub fn state() -> WifiState {
        let devices = match run(NMCLI, &["-t", "-f", "TYPE", "device"], QUERY_TIMEOUT) {
            Ok(out) => out,
            // nmcli is installed but NetworkManager does not run (exit code 8).
            Err(_) => return WifiState::Unsupported,
        };
        if !nmcli::has_wifi_device(&devices) {
            return WifiState::NoAdapter;
        }
        // Hardware switch (rfkill) and software switch.
        match run(NMCLI, &["-t", "-f", "WIFI-HW,WIFI", "radio"], QUERY_TIMEOUT) {
            Ok(out) if out.trim().split(':').any(|f| f == "disabled") => WifiState::Off,
            _ => WifiState::Ready,
        }
    }

    pub fn current_ssid() -> Option<String> {
        let args = [
            "-t",
            "-f",
            "ACTIVE,SSID",
            "device",
            "wifi",
            "list",
            "--rescan",
            "no",
        ];
        nmcli::active_ssid(&run(NMCLI, &args, QUERY_TIMEOUT).ok()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rsn(akms: &[u8]) -> Vec<u8> {
        // version 1, group CCMP, 1 pairwise CCMP, then the AKM suites, then capabilities.
        let mut body = vec![1, 0, 0x00, 0x0F, 0xAC, 4, 1, 0, 0x00, 0x0F, 0xAC, 4];
        body.extend_from_slice(&u16::try_from(akms.len()).unwrap().to_le_bytes());
        for &k in akms {
            body.extend_from_slice(&[0x00, 0x0F, 0xAC, k]);
        }
        body.extend_from_slice(&[0, 0]);
        let mut ie = vec![IE_RSN, u8::try_from(body.len()).unwrap()];
        ie.extend(body);
        ie
    }

    #[test]
    fn ie_rsn_psk_is_wpa2() {
        let mut ies = vec![0, 4, b'H', b'o', b'm', b'e'];
        ies.extend(rsn(&[2]));
        assert_eq!(auth_from_ies(&ies, CAP_PRIVACY), "WPA2");
    }

    #[test]
    fn ie_rsn_sae_is_wpa3() {
        assert_eq!(auth_from_ies(&rsn(&[8]), CAP_PRIVACY), "WPA3");
        assert_eq!(auth_from_ies(&rsn(&[8, 9]), CAP_PRIVACY), "WPA3");
        // Transition mode (SAE + PSK) still accepts WPA2 clients.
        assert_eq!(auth_from_ies(&rsn(&[2, 8]), CAP_PRIVACY), "WPA2");
    }

    #[test]
    fn ie_rsn_truncated_defaults_to_wpa2() {
        assert_eq!(auth_from_ies(&[IE_RSN, 2, 1, 0], 0), "WPA2");
    }

    #[test]
    fn ie_wpa_vendor() {
        let ies = [IE_VENDOR, 6, 0x00, 0x50, 0xF2, 0x01, 1, 0];
        assert_eq!(auth_from_ies(&ies, CAP_PRIVACY), "WPA");
        // WMM (type 2) is not WPA.
        let wmm = [IE_VENDOR, 6, 0x00, 0x50, 0xF2, 0x02, 1, 0];
        assert_eq!(auth_from_ies(&wmm, 0), "Open");
    }

    #[test]
    fn ie_rsn_wins_over_wpa() {
        let mut ies = vec![IE_VENDOR, 4, 0x00, 0x50, 0xF2, 0x01];
        ies.extend(rsn(&[2]));
        assert_eq!(auth_from_ies(&ies, CAP_PRIVACY), "WPA2");
    }

    #[test]
    fn ie_wep_and_open() {
        assert_eq!(auth_from_ies(&[0, 0], CAP_PRIVACY), "WEP");
        assert_eq!(auth_from_ies(&[0, 0], 0), "Open");
        assert_eq!(auth_from_ies(&[], 0x0001), "Open");
        // Truncated element: parsing stops without panicking.
        assert_eq!(auth_from_ies(&[IE_RSN, 200, 1], 0), "Open");
    }

    #[test]
    fn ssid_decoding() {
        assert_eq!(decode_ssid(b"Cafe"), "Cafe");
        assert_eq!(decode_ssid(&[]), "");
        assert_eq!(decode_ssid(&[0, 0, 0]), "");
        assert_eq!(decode_ssid(b"Net\0\0"), "Net");
        assert_eq!(decode_ssid("Café".as_bytes()), "Café");
        assert_eq!(decode_ssid(&[b'A', 0xFF]), "A\u{FFFD}");
    }

    #[test]
    fn merge_dedups_by_bssid() {
        let mut map = BTreeMap::new();
        let a = WifiObservation {
            bssid: [1; 6],
            rssi: -70,
            ..Default::default()
        };
        let b = WifiObservation {
            bssid: [1; 6],
            rssi: -50,
            ssid: "X".into(),
            connected: true,
            ..Default::default()
        };
        merge(&mut map, a);
        merge(&mut map, b);
        let v: Vec<_> = map.into_values().collect();
        assert_eq!(v.len(), 1);
        assert_eq!(
            (v[0].rssi, v[0].connected, v[0].ssid.as_str()),
            (-50, true, "X")
        );
    }

    #[test]
    fn nmcli_split_escapes() {
        assert_eq!(
            nmcli::split_terse(r"*:My\:Net:AA\:BB"),
            ["*", "My:Net", "AA:BB"]
        );
        assert_eq!(nmcli::split_terse(r"a\\:b"), [r"a\", "b"]);
        assert_eq!(nmcli::split_terse(":"), ["", ""]);
    }

    #[test]
    fn nmcli_list_line() {
        let o = nmcli::parse_list_line(r"*:Bar\:Wifi:AA\:BB\:CC\:DD\:EE\:0F:70:2437 MHz:WPA1 WPA2")
            .unwrap();
        assert_eq!(o.ssid, "Bar:Wifi");
        assert_eq!(o.bssid, [0xAA, 0xBB, 0xCC, 0xDD, 0xEE, 0x0F]);
        assert_eq!(o.rssi, -58);
        assert_eq!(o.freq_mhz, 2437);
        assert_eq!(o.auth, "WPA2");
        assert!(o.connected);

        let hidden = nmcli::parse_list_line(r" ::11\:22\:33\:44\:55\:66:100:5180 MHz:").unwrap();
        assert_eq!(
            (hidden.ssid.as_str(), hidden.rssi, hidden.auth.as_str()),
            ("", -40, "Open")
        );
        assert!(!hidden.connected);

        assert!(nmcli::parse_list_line("garbage").is_none());
        assert!(nmcli::parse_list_line(r" :x:11\:22:50:2412 MHz:WPA2").is_none());
    }

    #[test]
    fn nmcli_fields() {
        assert_eq!(nmcli::signal_to_dbm("0"), -100);
        assert_eq!(nmcli::signal_to_dbm("250"), -40);
        assert_eq!(nmcli::signal_to_dbm("?"), -100);
        assert_eq!(nmcli::parse_freq("5745 MHz"), 5745);
        assert_eq!(nmcli::parse_freq(""), 0);
        assert_eq!(nmcli::strongest_security("WPA2 WPA3"), "WPA3");
        assert_eq!(nmcli::strongest_security("WEP"), "WEP");
        assert_eq!(nmcli::strongest_security("--"), "Open");
        assert_eq!(nmcli::strongest_security("OWE"), "");
    }

    #[test]
    fn nmcli_list_dedups() {
        let out = "*:A:11\\:22\\:33\\:44\\:55\\:66:40:2412 MHz:WPA2\n :A:11\\:22\\:33\\:44\\:55\\:66:80:2412 MHz:WPA2\n";
        let v = nmcli::parse_list(out);
        assert_eq!(v.len(), 1);
        assert_eq!((v[0].rssi, v[0].connected), (-52, true));
    }

    #[test]
    fn nmcli_active_and_devices() {
        assert_eq!(
            nmcli::active_ssid("no:Other\nyes:Home\\:5G\n").as_deref(),
            Some("Home:5G")
        );
        assert_eq!(nmcli::active_ssid("no:Other\n"), None);
        assert!(nmcli::has_wifi_device("ethernet\nwifi\nloopback\n"));
        assert!(!nmcli::has_wifi_device("ethernet\nwifi-p2p\n"));
    }

    #[test]
    fn cmd_missing_program() {
        let r = cmd::run(
            "airsafe-no-such-program-xyz",
            &[],
            std::time::Duration::from_secs(1),
        );
        assert_eq!(r, Err(cmd::CmdError::NotFound));
    }

    #[cfg(windows)]
    #[test]
    fn cmd_timeout_kills_child() {
        let t = std::time::Instant::now();
        let r = cmd::run(
            "ping",
            &["-n", "6", "127.0.0.1"],
            std::time::Duration::from_millis(300),
        );
        assert_eq!(r, Err(cmd::CmdError::Failed));
        assert!(t.elapsed() < std::time::Duration::from_secs(3));
    }
}
