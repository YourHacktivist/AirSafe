//! Host discovery on the local subnet (ARP based, no admin rights, no nmap).
//!
//! Windows resolves each target with `SendARP` (iphlpapi, unprivileged). Linux and macOS
//! offer no unprivileged ARP API: a one byte UDP datagram to the discard port makes the
//! kernel send an ARP request, and the neighbour table is read back.
use crate::model::{LanHost, Mac, NetIface, SweepEvent};
use std::collections::HashSet;
use std::net::Ipv4Addr;
use std::time::{Duration, Instant};
use tokio::sync::mpsc::UnboundedSender;
use tokio_util::sync::CancellationToken;

/// Longest gap between two progress events.
const PROGRESS_EVERY: Duration = Duration::from_millis(250);
/// Completions that trigger a progress event before `PROGRESS_EVERY` elapses.
const PROGRESS_STEP: u32 = 16;

/// Finds live hosts among `targets` and streams them through `tx` as soon as they answer.
pub async fn sweep(
    iface: &NetIface,
    targets: Vec<Ipv4Addr>,
    tx: UnboundedSender<SweepEvent>,
    cancel: CancellationToken,
) {
    let total = u32::try_from(targets.len()).unwrap_or(u32::MAX);
    let mut em = Emitter::new(tx, iface.ip, total);
    em.flush();

    // Instant results: what the OS already knows.
    let cached = {
        let iface = iface.clone();
        tokio::select! {
            biased;
            _ = cancel.cancelled() => return,
            r = tokio::task::spawn_blocking(move || neighbors(&iface)) => r.unwrap_or_default(),
        }
    };
    for h in cached {
        em.host(h.ip, h.mac);
    }

    let todo: Vec<Ipv4Addr> = targets.into_iter().filter(|ip| !em.known(*ip)).collect();
    em.advance(total.saturating_sub(u32::try_from(todo.len()).unwrap_or(u32::MAX)));
    os::active(iface, todo, &mut em, &cancel).await;
    if !cancel.is_cancelled() {
        em.finish();
    }
}

/// Snapshot of the OS neighbour (ARP) cache for `iface`, reachable entries only.
pub fn neighbors(iface: &NetIface) -> Vec<LanHost> {
    let mut seen = HashSet::new();
    os::table(iface, false)
        .into_iter()
        .filter(|(ip, mac)| usable_ip(iface, *ip) && usable_mac(mac) && seen.insert(*ip))
        .map(|(ip, mac)| LanHost { ip, mac: Some(mac) })
        .collect()
}

/// MAC address of an IPv4 neighbour, resolving it with ARP when needed.
/// Blocking: instant when cached, otherwise up to ~1 s (Linux, macOS) or ~3 s (Windows).
// Only the hardware test uses it now: scan.rs reads the neighbour cache instead.
#[cfg_attr(not(test), allow(dead_code))]
pub fn resolve_mac(iface: &NetIface, ip: Ipv4Addr) -> Option<Mac> {
    os::resolve(iface, ip)
}

/* ------------------------------------------------------------------ */
/* Shared helpers                                                      */
/* ------------------------------------------------------------------ */

/// Unicast, non-zero hardware address.
fn usable_mac(m: &Mac) -> bool {
    *m != [0; 6] && m[0] & 0x01 == 0
}

/// True when `ip` is a unicast host of the subnet of `iface`, other than `iface` itself.
fn usable_ip(iface: &NetIface, ip: Ipv4Addr) -> bool {
    let prefix = iface.prefix.min(32);
    let mask = u32::MAX.checked_shl(32 - u32::from(prefix)).unwrap_or(0);
    let (net, host) = (u32::from(iface.ip) & mask, u32::from(ip));
    if host & mask != net || ip == iface.ip || ip.is_multicast() || ip.is_broadcast() || ip.is_unspecified() {
        return false;
    }
    // Network and broadcast addresses only exist on subnets larger than /31.
    prefix >= 31 || (host != net && host != net | !mask)
}

/// Deduplicates hosts and throttles progress events.
struct Emitter {
    tx: UnboundedSender<SweepEvent>,
    seen: HashSet<Ipv4Addr>,
    done: u32,
    total: u32,
    reported: u32,
    reported_at: Instant,
}

impl Emitter {
    /// `own` is never reported.
    fn new(tx: UnboundedSender<SweepEvent>, own: Ipv4Addr, total: u32) -> Self {
        Self { tx, seen: HashSet::from([own]), done: 0, total, reported: 0, reported_at: Instant::now() }
    }

    fn known(&self, ip: Ipv4Addr) -> bool {
        self.seen.contains(&ip)
    }

    /// The receiver is gone: nobody listens any more.
    fn closed(&self) -> bool {
        self.tx.is_closed()
    }

    /// Reports a live host, once per address.
    fn host(&mut self, ip: Ipv4Addr, mac: Option<Mac>) {
        if self.seen.insert(ip) {
            let _ = self.tx.send(SweepEvent::Host(LanHost { ip, mac }));
        }
    }

    fn advance(&mut self, n: u32) {
        self.set_done(self.done.saturating_add(n));
    }

    /// Moves progress forward (never backwards) and reports it when due.
    fn set_done(&mut self, done: u32) {
        self.done = done.min(self.total).max(self.done);
        if self.done >= self.reported.saturating_add(PROGRESS_STEP) || self.reported_at.elapsed() >= PROGRESS_EVERY {
            self.flush();
        }
    }

    fn flush(&mut self) {
        let _ = self.tx.send(SweepEvent::Progress { done: self.done, total: self.total });
        self.reported = self.done;
        self.reported_at = Instant::now();
    }

    fn finish(&mut self) {
        self.done = self.total;
        self.flush();
    }
}

/// Keeps only complete lines when `buf` was cut at `cap` bytes.
#[cfg(any(unix, test))]
fn whole_lines(mut buf: Vec<u8>, cap: usize) -> String {
    if buf.len() >= cap {
        let keep = buf.iter().rposition(|&c| c == b'\n').map_or(0, |p| p + 1);
        buf.truncate(keep);
    }
    String::from_utf8_lossy(&buf).into_owned()
}

/// Parses `/proc/net/arp`, keeping complete entries (flag `ATF_COM`).
#[cfg(any(target_os = "linux", target_os = "android", test))]
fn parse_proc_arp(text: &str) -> Vec<(Ipv4Addr, Mac)> {
    const ATF_COM: u32 = 0x2;
    text.lines()
        .filter_map(|line| {
            let mut f = line.split_whitespace();
            let ip = f.next()?.parse().ok()?;
            let _hw_type = f.next()?;
            let flags = f.next()?;
            let flags = u32::from_str_radix(flags.strip_prefix("0x").unwrap_or(flags), 16).ok()?;
            let mac = crate::model::parse_mac(f.next()?)?;
            (flags & ATF_COM != 0).then_some((ip, mac))
        })
        .collect()
}

/// Parses BSD/macOS `arp -an` lines: `? (192.168.1.1) at 0:11:22:33:44:55 on en0 ifscope [ethernet]`.
/// Unresolved entries (`(incomplete)`) are skipped.
#[cfg(any(all(unix, not(any(target_os = "linux", target_os = "android"))), test))]
fn parse_arp_an(text: &str) -> Vec<(Ipv4Addr, Mac)> {
    text.lines()
        .filter_map(|line| {
            let open = line.find('(')?;
            let close = open + line[open..].find(')')?;
            let ip = line[open + 1..close].parse().ok()?;
            let rest = line[close + 1..].trim_start().strip_prefix("at ")?;
            let mac = crate::model::parse_mac(rest.split_whitespace().next()?)?;
            Some((ip, mac))
        })
        .collect()
}

/* ------------------------------------------------------------------ */
/* Windows: SendARP and GetIpNetTable2                                 */
/* ------------------------------------------------------------------ */

#[cfg(windows)]
mod os {
    use super::{usable_mac, Emitter, PROGRESS_EVERY};
    use crate::model::{Mac, NetIface};
    use futures::StreamExt;
    use std::net::Ipv4Addr;
    use std::ptr::NonNull;
    use tokio_util::sync::CancellationToken;
    use windows::Win32::NetworkManagement::IpHelper::{
        FreeMibTable, GetIpNetTable2, SendARP, MIB_IPNET_ROW2, MIB_IPNET_TABLE2,
    };
    use windows::Win32::Networking::WinSock::{
        NlnsDelay, NlnsPermanent, NlnsProbe, NlnsReachable, NlnsStale, AF_INET, NL_NEIGHBOR_STATE,
    };

    /// Concurrent `SendARP` calls. A miss blocks its thread for ~3.2 s (measured), so a /24 takes
    /// two rounds (~7 s).
    const SENDARP_PARALLEL: usize = 128;
    /// Neighbour states whose MAC address is known.
    const LIVE_STATES: [NL_NEIGHBOR_STATE; 5] = [NlnsReachable, NlnsStale, NlnsDelay, NlnsProbe, NlnsPermanent];

    /// Resolves every target with `SendARP`, bounded and cancellable.
    pub(super) async fn active(
        iface: &NetIface,
        targets: Vec<Ipv4Addr>,
        em: &mut Emitter,
        cancel: &CancellationToken,
    ) {
        let src = iface.ip;
        // Dropping the stream on cancel stops new calls; running ones finish on their own (<= ~3 s).
        let mut replies = futures::stream::iter(targets)
            .map(|ip| async move { (ip, tokio::task::spawn_blocking(move || send_arp(src, ip)).await.ok().flatten()) })
            .buffer_unordered(SENDARP_PARALLEL);
        let mut tick = tokio::time::interval(PROGRESS_EVERY);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                biased;
                _ = cancel.cancelled() => return,
                r = replies.next() => match r {
                    Some((ip, mac)) => {
                        if mac.is_some() {
                            em.host(ip, mac);
                        }
                        em.advance(1);
                    }
                    None => return,
                },
                _ = tick.tick() => {
                    if em.closed() {
                        return;
                    }
                    em.flush();
                }
            }
        }
    }

    /// Cached neighbours of `iface` (any interface when its index is unknown).
    /// Stale entries can be hours old: they give a MAC, never proof that a host is present.
    pub(super) fn table(iface: &NetIface, stale: bool) -> Vec<(Ipv4Addr, Mac)> {
        let Some(t) = IpNetTable::load() else { return Vec::new() };
        t.rows()
            .iter()
            .filter(|r| iface.index == 0 || r.InterfaceIndex == iface.index)
            .filter(|r| LIVE_STATES.contains(&r.State) && (stale || r.State != NlnsStale))
            .filter_map(row_entry)
            .collect()
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(super) fn resolve(iface: &NetIface, ip: Ipv4Addr) -> Option<Mac> {
        table(iface, true)
            .into_iter()
            .find(|(i, m)| *i == ip && usable_mac(m))
            .map(|(_, m)| m)
            .or_else(|| send_arp(iface.ip, ip))
    }

    /// One blocking ARP resolution from `src` (which selects the interface). ~3 s on a miss.
    pub(super) fn send_arp(src: Ipv4Addr, dst: Ipv4Addr) -> Option<Mac> {
        let mut buf = [0u32; 2];
        let mut len = 8u32;
        // SAFETY: `buf` provides 8 writable, ULONG-aligned bytes and `len` holds that size;
        // both outlive the call. IPv4 addresses are passed in network byte order.
        let rc = unsafe {
            SendARP(u32::from_ne_bytes(dst.octets()), u32::from_ne_bytes(src.octets()), buf.as_mut_ptr().cast(), &mut len)
        };
        if rc != 0 || len != 6 {
            return None;
        }
        let (a, b) = (buf[0].to_ne_bytes(), buf[1].to_ne_bytes());
        let mac = [a[0], a[1], a[2], a[3], b[0], b[1]];
        usable_mac(&mac).then_some(mac)
    }

    /// IPv4 address and 6-byte MAC of a neighbour row.
    fn row_entry(r: &MIB_IPNET_ROW2) -> Option<(Ipv4Addr, Mac)> {
        // SAFETY: SOCKADDR_INET is a union of plain integers filled by the OS. `si_family` overlays
        // the family field of every variant, and `Ipv4` is read only when the family is AF_INET.
        let ip = unsafe {
            if r.Address.si_family != AF_INET {
                return None;
            }
            Ipv4Addr::from(r.Address.Ipv4.sin_addr.S_un.S_addr.to_ne_bytes())
        };
        if r.PhysicalAddressLength != 6 {
            return None;
        }
        let mut mac = [0u8; 6];
        mac.copy_from_slice(&r.PhysicalAddress[..6]);
        Some((ip, mac))
    }

    /// Owned result of `GetIpNetTable2`, released with `FreeMibTable`.
    struct IpNetTable(NonNull<MIB_IPNET_TABLE2>);

    impl IpNetTable {
        fn load() -> Option<Self> {
            let mut p: *mut MIB_IPNET_TABLE2 = std::ptr::null_mut();
            // SAFETY: `p` is a valid out-pointer; any table written there is owned by `Self`.
            let rc = unsafe { GetIpNetTable2(AF_INET, &mut p) };
            let table = NonNull::new(p).map(Self);
            if rc.0 != 0 {
                return None;
            }
            table
        }

        fn rows(&self) -> &[MIB_IPNET_ROW2] {
            let t = self.0.as_ptr();
            // SAFETY: the OS stores `NumEntries` rows contiguously from `Table`, inside the
            // allocation owned by `self`; the slice borrows `self` so it cannot outlive it.
            unsafe {
                let first = (&raw const (*t).Table).cast::<MIB_IPNET_ROW2>();
                std::slice::from_raw_parts(first, (*t).NumEntries as usize)
            }
        }
    }

    impl Drop for IpNetTable {
        fn drop(&mut self) {
            // SAFETY: the pointer came from GetIpNetTable2 and is freed exactly once.
            unsafe { FreeMibTable(self.0.as_ptr().cast_const().cast()) }
        }
    }
}

/* ------------------------------------------------------------------ */
/* Linux and macOS: UDP poke and neighbour table                      */
/* ------------------------------------------------------------------ */

#[cfg(unix)]
mod os {
    use super::{neighbors, usable_mac, whole_lines, Emitter, PROGRESS_EVERY};
    use crate::model::{Mac, NetIface};
    use std::net::{Ipv4Addr, SocketAddrV4, UdpSocket};
    use std::time::{Duration, Instant};
    use tokio_util::sync::CancellationToken;

    const DISCARD_PORT: u16 = 9;
    /// Datagrams sent before pausing `POKE_GAP`.
    const POKE_BATCH: usize = 64;
    const POKE_GAP: Duration = Duration::from_millis(15);
    /// Wait after the last poke: Linux gives up on ARP after 3 tries at 1 s intervals.
    const SETTLE_STEPS: u64 = 12;
    const RESOLVE_WAIT: Duration = Duration::from_secs(1);
    const RESOLVE_POLL: Duration = Duration::from_millis(150);
    /// Cap on the neighbour table text read.
    const MAX_TABLE_BYTES: usize = 1 << 20;

    /// Pokes every target, then polls the neighbour table for ~3 s.
    pub(super) async fn active(
        iface: &NetIface,
        targets: Vec<Ipv4Addr>,
        em: &mut Emitter,
        cancel: &CancellationToken,
    ) {
        let sock = poke_socket(iface.ip);
        let n = u32::try_from(targets.len()).unwrap_or(u32::MAX);
        let (base, half) = (em.done, n / 2);
        let mut sent = 0u64;
        let mut polled = Instant::now();
        for batch in targets.chunks(POKE_BATCH) {
            if let Some(s) = &sock {
                for ip in batch {
                    let _ = s.send_to(&[0u8], SocketAddrV4::new(*ip, DISCARD_PORT));
                }
            }
            sent += batch.len() as u64;
            em.set_done(base.saturating_add(share(half, sent, targets.len() as u64)));
            if polled.elapsed() >= PROGRESS_EVERY {
                if !poll(iface, em, cancel).await {
                    return;
                }
                polled = Instant::now();
            }
            if !pause(POKE_GAP, cancel).await || em.closed() {
                return;
            }
        }
        for step in 1..=SETTLE_STEPS {
            if !pause(PROGRESS_EVERY, cancel).await || em.closed() || !poll(iface, em, cancel).await {
                return;
            }
            em.set_done(base.saturating_add(half).saturating_add(share(n - half, step, SETTLE_STEPS)));
            em.flush();
        }
    }

    pub(super) fn table(_iface: &NetIface, _stale: bool) -> Vec<(Ipv4Addr, Mac)> {
        read_table()
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(super) fn resolve(iface: &NetIface, ip: Ipv4Addr) -> Option<Mac> {
        let lookup = || read_table().into_iter().find(|(i, m)| *i == ip && usable_mac(m)).map(|(_, m)| m);
        if let Some(m) = lookup() {
            return Some(m);
        }
        let sock = poke_socket(iface.ip)?;
        let _ = sock.send_to(&[0u8], SocketAddrV4::new(ip, DISCARD_PORT));
        let deadline = Instant::now() + RESOLVE_WAIT;
        while Instant::now() < deadline {
            std::thread::sleep(RESOLVE_POLL);
            if let Some(m) = lookup() {
                return Some(m);
            }
        }
        None
    }

    /// `n * num / den` without overflow, capped at `n`.
    fn share(n: u32, num: u64, den: u64) -> u32 {
        if den == 0 {
            return n;
        }
        u32::try_from((u64::from(n) * num / den).min(u64::from(n))).unwrap_or(n)
    }

    /// Sleeps `d`; false when cancelled first.
    async fn pause(d: Duration, cancel: &CancellationToken) -> bool {
        tokio::select! {
            biased;
            _ = cancel.cancelled() => false,
            _ = tokio::time::sleep(d) => true,
        }
    }

    /// Reports new entries of the neighbour table; false when cancelled.
    async fn poll(iface: &NetIface, em: &mut Emitter, cancel: &CancellationToken) -> bool {
        let i = iface.clone();
        let hosts = tokio::select! {
            biased;
            _ = cancel.cancelled() => return false,
            r = tokio::task::spawn_blocking(move || neighbors(&i)) => r.unwrap_or_default(),
        };
        for h in hosts {
            em.host(h.ip, h.mac);
        }
        true
    }

    /// Non-blocking UDP socket bound to `src` when possible.
    fn poke_socket(src: Ipv4Addr) -> Option<UdpSocket> {
        let s = UdpSocket::bind((src, 0)).or_else(|_| UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))).ok()?;
        s.set_nonblocking(true).ok()?;
        Some(s)
    }

    #[cfg(any(target_os = "linux", target_os = "android"))]
    fn read_table() -> Vec<(Ipv4Addr, Mac)> {
        use std::io::Read;
        let Ok(f) = std::fs::File::open("/proc/net/arp") else { return Vec::new() };
        let mut buf = Vec::new();
        if f.take(MAX_TABLE_BYTES as u64).read_to_end(&mut buf).is_err() {
            return Vec::new();
        }
        super::parse_proc_arp(&whole_lines(buf, MAX_TABLE_BYTES))
    }

    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    fn read_table() -> Vec<(Ipv4Addr, Mac)> {
        arp_an().map(|t| super::parse_arp_an(&t)).unwrap_or_default()
    }

    /// Output of `/usr/sbin/arp -an`, killed after 2 s, capped at `MAX_TABLE_BYTES`.
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    fn arp_an() -> Option<String> {
        use std::io::Read;
        use std::process::{Child, Command, Stdio};
        fn reap(child: &mut Child) {
            let _ = child.kill();
            let _ = child.wait();
        }
        let mut child = Command::new("/usr/sbin/arp")
            .arg("-an")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let Some(out) = child.stdout.take() else {
            reap(&mut child);
            return None;
        };
        // Reading on a separate thread keeps a full pipe from stalling the timeout loop.
        let reader = std::thread::Builder::new().name("arp-read".into()).spawn(move || {
            let mut buf = Vec::new();
            let _ = out.take(MAX_TABLE_BYTES as u64).read_to_end(&mut buf);
            buf
        });
        let Ok(reader) = reader else {
            reap(&mut child);
            return None;
        };
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            match child.try_wait() {
                Ok(Some(_)) => break,
                Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(10)),
                _ => {
                    reap(&mut child);
                    break;
                }
            }
        }
        reader.join().ok().map(|buf| whole_lines(buf, MAX_TABLE_BYTES))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::IfKind;
    use tokio::sync::mpsc::unbounded_channel;

    fn iface(ip: [u8; 4], prefix: u8) -> NetIface {
        NetIface {
            name: "test".into(),
            index: 0,
            kind: IfKind::Ethernet,
            ip: Ipv4Addr::from(ip),
            prefix,
            mac: None,
            gateway: None,
            gateway_mac: None,
            ssid: None,
        }
    }

    #[test]
    fn mac_filter() {
        assert!(usable_mac(&[0x00, 0x11, 0x22, 0x33, 0x44, 0x55]));
        assert!(usable_mac(&[0x02, 0x11, 0x22, 0x33, 0x44, 0x55])); // locally administered is fine
        assert!(!usable_mac(&[0; 6]));
        assert!(!usable_mac(&[0xff; 6]));
        assert!(!usable_mac(&[0x01, 0x00, 0x5e, 0x00, 0x00, 0xfb])); // IPv4 multicast
        assert!(!usable_mac(&[0x33, 0x33, 0x00, 0x00, 0x00, 0x01])); // IPv6 multicast
    }

    #[test]
    fn ip_filter() {
        let i = iface([192, 168, 1, 10], 24);
        assert!(usable_ip(&i, Ipv4Addr::new(192, 168, 1, 1)));
        assert!(usable_ip(&i, Ipv4Addr::new(192, 168, 1, 254)));
        assert!(!usable_ip(&i, Ipv4Addr::new(192, 168, 1, 10))); // self
        assert!(!usable_ip(&i, Ipv4Addr::new(192, 168, 1, 0))); // network
        assert!(!usable_ip(&i, Ipv4Addr::new(192, 168, 1, 255))); // broadcast
        assert!(!usable_ip(&i, Ipv4Addr::new(192, 168, 2, 1))); // other subnet
        assert!(!usable_ip(&i, Ipv4Addr::new(224, 0, 0, 251)));
        let wide = iface([10, 0, 5, 7], 16);
        assert!(usable_ip(&wide, Ipv4Addr::new(10, 0, 200, 1)));
        assert!(!usable_ip(&wide, Ipv4Addr::new(10, 0, 255, 255)));
        let p2p = iface([10, 0, 0, 0], 31);
        assert!(usable_ip(&p2p, Ipv4Addr::new(10, 0, 0, 1)));
        assert!(!usable_ip(&iface([10, 0, 0, 1], 32), Ipv4Addr::new(10, 0, 0, 2)));
        // A nonsensical prefix is clamped instead of panicking.
        assert!(!usable_ip(&iface([10, 0, 0, 1], 40), Ipv4Addr::new(10, 0, 0, 2)));
        assert!(usable_ip(&iface([10, 0, 0, 1], 0), Ipv4Addr::new(8, 8, 8, 8)));
    }

    #[test]
    fn proc_net_arp() {
        let text = "IP address       HW type     Flags       HW address            Mask     Device\n\
                    192.168.1.1      0x1         0x2         aa:bb:cc:dd:ee:ff     *        wlan0\n\
                    192.168.1.23     0x1         0x0         00:00:00:00:00:00     *        wlan0\n\
                    192.168.1.40     0x1         0x6         00:11:22:33:44:55     *        eth0\n\
                    garbage line\n\
                    192.168.1.41     0x1         0x2         00:11:22:33:44\n";
        assert_eq!(
            parse_proc_arp(text),
            vec![
                (Ipv4Addr::new(192, 168, 1, 1), [0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0xff]),
                (Ipv4Addr::new(192, 168, 1, 40), [0x00, 0x11, 0x22, 0x33, 0x44, 0x55]),
            ]
        );
        assert!(parse_proc_arp("").is_empty());
    }

    #[test]
    fn arp_an_output() {
        let text = "? (192.168.1.1) at 0:11:22:33:44:5 on en0 ifscope [ethernet]\n\
                    ? (192.168.1.5) at (incomplete) on en0 ifscope [ethernet]\n\
                    router.lan (192.168.1.254) at aa:bb:cc:dd:ee:ff on en0 ifscope permanent [ethernet]\n\
                    ? (224.0.0.251) at 1:0:5e:0:0:fb on en0 ifscope permanent [ethernet]\n\
                    ? (10.0.0.2) at 00:11:22:33:44:55 [ether] on eth0\n\
                    ? (not an ip) at 00:11:22:33:44:55 on en0\n\
                    ? (10.0.0.3) at 00:11:22:33:44 on en0\n";
        assert_eq!(
            parse_arp_an(text),
            vec![
                (Ipv4Addr::new(192, 168, 1, 1), [0x00, 0x11, 0x22, 0x33, 0x44, 0x05]),
                (Ipv4Addr::new(192, 168, 1, 254), [0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0xff]),
                (Ipv4Addr::new(224, 0, 0, 251), [0x01, 0x00, 0x5e, 0x00, 0x00, 0xfb]),
                (Ipv4Addr::new(10, 0, 0, 2), [0x00, 0x11, 0x22, 0x33, 0x44, 0x55]),
            ]
        );
    }

    #[test]
    fn truncated_tables_drop_partial_line() {
        assert_eq!(whole_lines(b"a\nb\nc".to_vec(), 100), "a\nb\nc");
        assert_eq!(whole_lines(b"a\nb\nc".to_vec(), 5), "a\nb\n");
        assert_eq!(whole_lines(b"abc".to_vec(), 3), "");
    }

    #[test]
    fn emitter_dedupes_and_throttles() {
        let (tx, mut rx) = unbounded_channel();
        let own = Ipv4Addr::new(192, 168, 1, 10);
        let mut em = Emitter::new(tx, own, 100);
        let ip = Ipv4Addr::new(192, 168, 1, 1);
        em.host(own, None);
        em.host(ip, Some([0, 1, 2, 3, 4, 5]));
        em.host(ip, Some([0, 1, 2, 3, 4, 5]));
        assert!(em.known(ip) && em.known(own));
        em.advance(5); // below the step, too early: silent
        em.advance(11); // reaches 16
        em.set_done(3); // never goes backwards
        em.advance(500); // capped at total
        let events: Vec<SweepEvent> = std::iter::from_fn(|| rx.try_recv().ok()).collect();
        let hosts: Vec<Ipv4Addr> =
            events.iter().filter_map(|e| if let SweepEvent::Host(h) = e { Some(h.ip) } else { None }).collect();
        let progress: Vec<u32> =
            events.iter().filter_map(|e| if let SweepEvent::Progress { done, .. } = e { Some(*done) } else { None }).collect();
        assert_eq!(hosts, vec![ip]);
        assert_eq!(progress, vec![16, 100]);
        assert!(!em.closed());
        drop(rx);
        assert!(em.closed());
    }

    #[test]
    fn sweep_honours_cancellation() {
        let Ok(rt) = tokio::runtime::Builder::new_multi_thread().enable_all().build() else { return };
        let (tx, mut rx) = unbounded_channel();
        let cancel = CancellationToken::new();
        cancel.cancel();
        let i = iface([192, 0, 2, 10], 24);
        let targets = (1..=254).map(|h| Ipv4Addr::new(192, 0, 2, h)).collect();
        let t = Instant::now();
        rt.block_on(sweep(&i, targets, tx, cancel));
        assert!(t.elapsed() < Duration::from_secs(1));
        assert!(std::iter::from_fn(|| rx.try_recv().ok()).all(|e| !matches!(e, SweepEvent::Host(_))));
    }

    /// Times a real /24 sweep: `cargo test --lib lan::sys -- --ignored --nocapture`.
    /// `AIRSAFE_IF_INDEX` picks the interface (default route otherwise).
    #[test]
    #[ignore = "sends ARP requests on the real network"]
    fn measure_real_sweep() {
        let wanted = std::env::var("AIRSAFE_IF_INDEX").ok().and_then(|s| s.parse::<u32>().ok());
        let d = match wanted {
            Some(idx) => netdev::get_interfaces().into_iter().find(|i| i.index == idx),
            None => netdev::get_default_interface().ok(),
        };
        let Some(d) = d else { return };
        let Some(net) = d.ipv4.first() else { return };
        let mut i = iface(net.addr().octets(), net.prefix_len().max(24));
        i.index = d.index;
        let base = u32::from(i.ip) & 0xFFFF_FF00;
        let targets: Vec<Ipv4Addr> = (1..255).map(|h| Ipv4Addr::from(base | h)).collect();
        let cached: HashSet<Ipv4Addr> = neighbors(&i).iter().map(|h| h.ip).collect();
        eprintln!("{} cached neighbours on {} (index {})", cached.len(), i.ip, i.index);
        for ip in targets.iter().rev().filter(|ip| !cached.contains(ip) && **ip != i.ip).take(3) {
            let t = Instant::now();
            let mac = resolve_mac(&i, *ip);
            eprintln!("resolve_mac {ip} -> {:?} in {:?}", mac.map(|m| crate::model::fmt_mac(&m)), t.elapsed());
        }
        let Ok(rt) = tokio::runtime::Builder::new_multi_thread().enable_all().build() else { return };
        let (tx, mut rx) = unbounded_channel();
        let t = Instant::now();
        rt.block_on(sweep(&i, targets, tx, CancellationToken::new()));
        let events: Vec<SweepEvent> = std::iter::from_fn(|| rx.try_recv().ok()).collect();
        let hosts = events.iter().filter(|e| matches!(e, SweepEvent::Host(_))).count();
        eprintln!("sweep: {hosts} hosts, {} events in {:?}", events.len(), t.elapsed());
    }
}
