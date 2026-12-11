//! Scan orchestration: runs the three lanes in parallel and streams results to the UI.

use crate::model::*;
use crate::{ble, lan, netinfo, score, wifi};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::net::Ipv4Addr;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter};
use tokio::sync::{mpsc, watch, Mutex, Semaphore};
use tokio_util::sync::CancellationToken;

pub const EV_DEVICE: &str = "scan:device";
pub const EV_PROGRESS: &str = "scan:progress";
pub const EV_DONE: &str = "scan:done";

/// How long multicast discovery listens for answers.
const DISCOVERY_LISTEN: Duration = Duration::from_millis(4500);
/// Hosts probed at the same time.
const PROBE_PARALLEL: usize = 12;

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanOptions {
    pub lan: bool,
    pub ble: bool,
    pub wifi: bool,
    pub deep: bool,
    pub ble_seconds: u32,
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Lane {
    Lan,
    Ble,
    Wifi,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Progress {
    pub lane: Lane,
    pub done: u32,
    pub total: u32,
    pub label: Option<Txt>,
    pub finished: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct ScanDone {
    elapsed_ms: u64,
    cancelled: bool,
}

#[derive(Default)]
pub struct ScanState {
    scan: Mutex<Option<CancellationToken>>,
    locate: Mutex<Option<CancellationToken>>,
}

fn progress(app: &AppHandle, p: Progress) {
    let _ = app.emit(EV_PROGRESS, p);
}

fn emit_device(app: &AppHandle, d: &Device) {
    let _ = app.emit(EV_DEVICE, d);
}

fn err_code<T: Serialize>(v: T) -> Option<String> {
    serde_json::to_value(v).ok().and_then(|v| v.as_str().map(str::to_owned))
}

impl ScanState {
    /// Starts a full scan, cancelling the previous one.
    pub async fn start(&self, app: AppHandle, opts: ScanOptions) {
        let token = CancellationToken::new();
        if let Some(old) = self.scan.lock().await.replace(token.clone()) {
            old.cancel();
        }
        tauri::async_runtime::spawn(async move {
            let t0 = Instant::now();
            let lan = async {
                if opts.lan {
                    lan_lane(&app, opts.deep, token.clone()).await
                }
            };
            let ble = async {
                if opts.ble {
                    ble_lane(&app, opts.ble_seconds.clamp(5, 120), token.clone()).await
                }
            };
            let wifi = async {
                if opts.wifi {
                    wifi_lane(&app, token.clone()).await
                }
            };
            tokio::join!(lan, ble, wifi);
            let _ = app.emit(
                EV_DONE,
                ScanDone { elapsed_ms: t0.elapsed().as_millis() as u64, cancelled: token.is_cancelled() },
            );
        });
    }

    pub async fn cancel(&self) {
        if let Some(t) = self.scan.lock().await.take() {
            t.cancel();
        }
    }

    /// Continuous Bluetooth listening for the hot/cold locator. `None` stops it.
    pub async fn locate(&self, app: AppHandle, target: Option<String>) {
        // One guard for the whole swap: concurrent calls cannot cancel the new session
        // or leak an endless scan.
        let mut slot = self.locate.lock().await;
        if let Some(old) = slot.take() {
            old.cancel();
        }
        let Some(target) = target else { return };
        let token = CancellationToken::new();
        *slot = Some(token.clone());
        drop(slot);
        tauri::async_runtime::spawn(async move {
            let (tx, mut rx) = mpsc::unbounded_channel::<BleObservation>();
            let scan = ble::scan(None, tx, token.clone());
            let forward = async {
                while let Some(obs) = rx.recv().await {
                    let d = score::ble(&obs);
                    if d.id == target {
                        emit_device(&app, &d);
                    }
                }
            };
            let (res, _) = tokio::join!(scan, forward);
            if let Err(state) = res {
                progress(
                    &app,
                    Progress { lane: Lane::Ble, done: 0, total: 0, label: None, finished: true, error: err_code(state) },
                );
            }
        });
    }
}

/* ------------------------------------------------------------------ */
/* LAN                                                                 */
/* ------------------------------------------------------------------ */

async fn lan_lane(app: &AppHandle, deep: bool, cancel: CancellationToken) {
    let iface = match tokio::task::spawn_blocking(netinfo::current).await {
        Ok(Ok(i)) => i,
        Ok(Err(e)) => {
            progress(app, Progress { lane: Lane::Lan, done: 0, total: 0, label: None, finished: true, error: err_code(e) });
            return;
        }
        Err(_) => return,
    };
    let iface = Arc::new(iface);
    let (targets, _) = netinfo::targets(&iface);
    let total = targets.len() as u32;
    let subnet: HashSet<Ipv4Addr> = targets.iter().copied().collect();

    emit_device(app, &score::this_device(&iface));
    progress(app, Progress { lane: Lane::Lan, done: 0, total, label: None, finished: false, error: None });

    // Multicast discovery runs alongside the sweep; probes wait for it before the final verdict.
    let (disc_tx, disc_rx) = watch::channel::<Option<Arc<HashMap<Ipv4Addr, DiscoveryInfo>>>>(None);
    {
        let iface = iface.clone();
        let cancel = cancel.clone();
        tauri::async_runtime::spawn(async move {
            let map = lan::discover::discover(&iface, DISCOVERY_LISTEN, cancel).await;
            let _ = disc_tx.send(Some(Arc::new(map)));
        });
    }

    let ports: Arc<Vec<u16>> = Arc::new(if deep {
        lan::probe::FAST_PORTS.iter().chain(lan::probe::DEEP_PORTS).copied().collect()
    } else {
        lan::probe::FAST_PORTS.to_vec()
    });

    let seen: Arc<Mutex<HashSet<Ipv4Addr>>> = Arc::default();
    let probed = Arc::new(std::sync::atomic::AtomicU32::new(0));
    let found = Arc::new(std::sync::atomic::AtomicU32::new(0));
    let swept = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let sem = Arc::new(Semaphore::new(PROBE_PARALLEL));
    let mut jobs = tokio::task::JoinSet::new();

    let spawn_host = |host: LanHost, jobs: &mut tokio::task::JoinSet<()>| {
        let app = app.clone();
        let iface = iface.clone();
        let ports = ports.clone();
        let sem = sem.clone();
        let cancel = cancel.clone();
        let mut disc_rx = disc_rx.clone();
        let probed = probed.clone();
        let found = found.clone();
        let swept = swept.clone();
        found.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        emit_device(&app, &score::lan(&host, &iface, None, None, None, true));
        jobs.spawn(async move {
            // A host left in the queue by Stop must not keep its "pending" spinner.
            let unprobed = || emit_device(&app, &score::lan(&host, &iface, None, None, None, false));
            let Ok(_permit) = sem.acquire().await else { return unprobed() };
            if cancel.is_cancelled() {
                return unprobed();
            }
            // Until the sweep ends, the lane reports sweep progress only.
            if swept.load(std::sync::atomic::Ordering::Relaxed) {
                let label = Txt::new(format!("Examen de {}", host.ip), format!("Examining {}", host.ip));
                let n = probed.load(std::sync::atomic::Ordering::Relaxed);
                let f = found.load(std::sync::atomic::Ordering::Relaxed);
                progress(&app, Progress { lane: Lane::Lan, done: n, total: f, label: Some(label), finished: false, error: None });
            }
            let (probe, name) =
                tokio::join!(lan::probe::probe(host.ip, &ports, cancel.clone()), lan::discover::reverse_dns(host.ip));
            let disc = tokio::select! {
                _ = cancel.cancelled() => None,
                r = disc_rx.wait_for(|m| m.is_some()) => r.ok().and_then(|m| m.clone()),
            };
            let info = disc.as_ref().and_then(|m| m.get(&host.ip));
            emit_device(&app, &score::lan(&host, &iface, Some(&probe), info, name.as_deref(), false));
            probed.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        });
    };

    // The gateway is known from the routing table: examine it right away.
    if let (Some(ip), Some(mac)) = (iface.gateway, iface.gateway_mac) {
        if seen.lock().await.insert(ip) {
            spawn_host(LanHost { ip, mac: Some(mac) }, &mut jobs);
        }
    }

    // Sweep.
    let (tx, mut rx) = mpsc::unbounded_channel();
    let sweep = {
        let iface = iface.clone();
        let cancel = cancel.clone();
        tauri::async_runtime::spawn(async move { lan::sys::sweep(&iface, targets, tx, cancel).await })
    };
    while let Some(ev) = rx.recv().await {
        match ev {
            SweepEvent::Host(h) => {
                if h.ip != iface.ip && seen.lock().await.insert(h.ip) {
                    spawn_host(h, &mut jobs);
                }
            }
            SweepEvent::Progress { done, total } => {
                let label = Txt::new("Recherche des appareils", "Looking for devices");
                progress(app, Progress { lane: Lane::Lan, done, total, label: Some(label), finished: false, error: None });
            }
        }
    }
    let _ = sweep.await;
    swept.store(true, std::sync::atomic::Ordering::Relaxed);

    // Hosts that only answered multicast discovery (ARP filtered or slow).
    let mut disc_rx2 = disc_rx.clone();
    let disc = tokio::select! {
        _ = cancel.cancelled() => None,
        r = disc_rx2.wait_for(|m| m.is_some()) => r.ok().and_then(|m| m.clone()),
    };
    if let Some(map) = disc {
        let cached = {
            let iface = iface.clone();
            tokio::task::spawn_blocking(move || lan::sys::neighbors(&iface)).await.unwrap_or_default()
        };
        for ip in map.keys() {
            if subnet.contains(ip) && seen.lock().await.insert(*ip) {
                // The sweep already failed to resolve these: read the cache only, a blocking
                // ARP request would cost ~3 s per host.
                let mac = cached.iter().find(|h| h.ip == *ip).and_then(|h| h.mac);
                spawn_host(LanHost { ip: *ip, mac }, &mut jobs);
            }
        }
    }

    while jobs.join_next().await.is_some() {}
    let n = probed.load(std::sync::atomic::Ordering::Relaxed);
    progress(app, Progress { lane: Lane::Lan, done: n, total: n, label: None, finished: true, error: None });
}

/* ------------------------------------------------------------------ */
/* Bluetooth                                                           */
/* ------------------------------------------------------------------ */

async fn ble_lane(app: &AppHandle, seconds: u32, cancel: CancellationToken) {
    let (tx, mut rx) = mpsc::unbounded_channel::<BleObservation>();
    let started = Instant::now();
    let count = Arc::new(std::sync::atomic::AtomicU32::new(0));
    let ticker = {
        let app = app.clone();
        let cancel = cancel.clone();
        let count = count.clone();
        tauri::async_runtime::spawn(async move {
            let mut tick = tokio::time::interval(Duration::from_secs(1));
            loop {
                tokio::select! {
                    _ = cancel.cancelled() => break,
                    _ = tick.tick() => {
                        let s = (started.elapsed().as_secs() as u32).min(seconds);
                        let n = count.load(std::sync::atomic::Ordering::Relaxed);
                        let label = in_range(n);
                        progress(&app, Progress { lane: Lane::Ble, done: s, total: seconds, label: Some(label), finished: false, error: None });
                        if s >= seconds { break; }
                    }
                }
            }
        })
    };
    let forward = async {
        let mut ids = HashSet::new();
        while let Some(obs) = rx.recv().await {
            if ids.insert(obs.id.clone()) {
                count.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
            emit_device(app, &score::ble(&obs));
        }
    };
    let (res, _) = tokio::join!(ble::scan(Some(Duration::from_secs(seconds as u64)), tx, cancel.clone()), forward);
    ticker.abort();
    let n = count.load(std::sync::atomic::Ordering::Relaxed);
    let label = in_range(n);
    progress(
        app,
        Progress { lane: Lane::Ble, done: seconds, total: seconds, label: Some(label), finished: true, error: res.err().and_then(err_code) },
    );
}

/* ------------------------------------------------------------------ */
/* Wi-Fi                                                               */
/* ------------------------------------------------------------------ */

pub async fn wifi_lane(app: &AppHandle, cancel: CancellationToken) {
    progress(app, Progress { lane: Lane::Wifi, done: 0, total: 1, label: None, finished: false, error: None });
    let res = tokio::select! {
        _ = cancel.cancelled() => return,
        r = wifi::scan() => r,
    };
    match res {
        Ok(list) => {
            let n = list.len() as u32;
            for obs in &list {
                emit_device(app, &score::wifi(obs));
            }
            let label = networks_visible(n);
            progress(app, Progress { lane: Lane::Wifi, done: 1, total: 1, label: Some(label), finished: true, error: None });
        }
        Err(state) => {
            progress(app, Progress { lane: Lane::Wifi, done: 0, total: 1, label: None, finished: true, error: err_code(state) });
        }
    }
}

fn in_range(n: u32) -> Txt {
    Txt::new(
        if n <= 1 { format!("{n} appareil à portée") } else { format!("{n} appareils à portée") },
        if n == 1 { format!("{n} device in range") } else { format!("{n} devices in range") },
    )
}

fn networks_visible(n: u32) -> Txt {
    Txt::new(
        if n <= 1 { format!("{n} réseau visible") } else { format!("{n} réseaux visibles") },
        if n == 1 { format!("{n} network visible") } else { format!("{n} networks visible") },
    )
}
