//! AirSafe: hidden camera and tracker detection, without nmap and without admin rights.

mod ble;
mod lan;
mod model;
mod netinfo;
mod registry;
mod scan;
mod score;
mod wifi;

use model::{BleState, NetError, NetIface, WifiState};
use scan::{ScanOptions, ScanState};
use serde::Serialize;
use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use tauri::{AppHandle, Manager, State, WebviewUrl, WebviewWindowBuilder};

/// Set at startup when the executable runs in portable mode.
static PORTABLE: OnceLock<bool> = OnceLock::new();

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Context {
    version: &'static str,
    os: &'static str,
    portable: bool,
    net: Option<NetIface>,
    net_error: Option<NetError>,
    hosts: u32,
    truncated: bool,
    ble: BleState,
    ble_adapter: Option<String>,
    wifi: WifiState,
}

#[tauri::command]
async fn context() -> Context {
    let net = tokio::task::spawn_blocking(netinfo::current).await.unwrap_or(Err(NetError::Disconnected));
    let ((ble, ble_adapter), wifi) = tokio::join!(ble::state(), wifi::state());
    let (hosts, truncated) = match &net {
        Ok(i) => {
            let (t, cut) = netinfo::targets(i);
            (t.len() as u32, cut)
        }
        Err(_) => (0, false),
    };
    let (net, net_error) = match net {
        Ok(i) => (Some(i), None),
        Err(e) => (None, Some(e)),
    };
    Context {
        version: env!("CARGO_PKG_VERSION"),
        os: std::env::consts::OS,
        portable: *PORTABLE.get().unwrap_or(&false),
        net,
        net_error,
        hosts,
        truncated,
        ble,
        ble_adapter,
        wifi,
    }
}

#[tauri::command]
async fn start_scan(app: AppHandle, state: State<'_, ScanState>, opts: ScanOptions) -> Result<(), ()> {
    state.start(app, opts).await;
    Ok(())
}

#[tauri::command]
async fn cancel_scan(state: State<'_, ScanState>) -> Result<(), ()> {
    state.cancel().await;
    Ok(())
}

/// Continuous Bluetooth listening for the locator; `id: null` stops it.
#[tauri::command]
async fn locate(app: AppHandle, state: State<'_, ScanState>, id: Option<String>) -> Result<(), ()> {
    state.locate(app, id).await;
    Ok(())
}

#[tauri::command]
async fn refresh_wifi(app: AppHandle) -> Result<(), ()> {
    scan::wifi_lane(&app, tokio_util::sync::CancellationToken::new()).await;
    Ok(())
}

#[tauri::command]
fn open_location_settings() -> bool {
    wifi::open_location_settings()
}

/// Opens the web interface of a device of the local network in the default browser.
#[tauri::command]
fn open_web(url: String) -> Result<(), String> {
    tauri_plugin_opener::open_url(local_url(&url).ok_or("url")?, None::<&str>).map_err(|e| e.to_string())
}

/// Opens the Sentry website from the About page. The address is fixed, so this command cannot open anything else.
#[tauri::command]
fn open_sentry() -> Result<(), String> {
    tauri_plugin_opener::open_url("https://sentry-agency.com", None::<&str>).map_err(|e| e.to_string())
}

/// Rebuilds `http(s)://<private IPv4>[:port]/` from a URL, so nothing else (user info,
/// another host, a path) can reach the browser.
fn local_url(url: &str) -> Option<String> {
    let (scheme, rest) = url.split_once("://")?;
    if scheme != "http" && scheme != "https" {
        return None;
    }
    let authority = rest.split(['/', '?', '#']).next()?;
    let (host, port) = match authority.split_once(':') {
        Some((h, p)) => (h, Some(p.parse::<u16>().ok().filter(|&p| p > 0)?)),
        None => (authority, None),
    };
    let ip: Ipv4Addr = host.parse().ok()?;
    if !netinfo::is_private(ip) {
        return None;
    }
    Some(match port {
        Some(p) => format!("{scheme}://{ip}:{p}/"),
        None => format!("{scheme}://{ip}/"),
    })
}

/// Writes a report into the Downloads folder and returns its path.
#[tauri::command]
fn save_report(app: AppHandle, name: String, content: String) -> Result<String, String> {
    let safe: String = name
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        .collect();
    let ext_ok = safe.ends_with(".html") || safe.ends_with(".json");
    if safe.is_empty() || safe.starts_with('.') || !ext_ok {
        return Err("name".into());
    }
    let dir = app
        .path()
        .download_dir()
        .or_else(|_| app.path().document_dir())
        .map_err(|e| e.to_string())?;
    let path = dir.join(safe);
    std::fs::write(&path, content).map_err(|e| e.to_string())?;
    let shown = path.to_string_lossy().into_owned();
    if let Ok(mut last) = LAST_REPORT.lock() {
        *last = Some(path);
    }
    Ok(shown)
}

/// Last report written by `save_report`: the only file `reveal` will show.
static LAST_REPORT: Mutex<Option<PathBuf>> = Mutex::new(None);

#[tauri::command]
fn reveal(path: String) -> Result<(), String> {
    let last = LAST_REPORT.lock().map_err(|e| e.to_string())?.clone();
    match last {
        Some(p) if p == std::path::Path::new(&path) => tauri_plugin_opener::reveal_item_in_dir(p).map_err(|e| e.to_string()),
        _ => Err("path".into()),
    }
}

/// Portable mode: the executable name contains "portable". WebView data then lives next to it.
fn portable_data_dir() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let stem = exe.file_stem()?.to_string_lossy().to_ascii_lowercase();
    if !stem.contains("portable") {
        return None;
    }
    let dir = exe.parent()?.join("AirSafe-data");
    std::fs::create_dir_all(&dir).ok()?;
    // A read-only medium cannot hold the WebView profile: fall back to the default location.
    let probe = dir.join(".write-test");
    std::fs::write(&probe, b"").ok()?;
    let _ = std::fs::remove_file(probe);
    Some(dir)
}

pub fn run() {
    let data_dir = portable_data_dir();
    let _ = PORTABLE.set(data_dir.is_some());

    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .manage(ScanState::default())
        .invoke_handler(tauri::generate_handler![
            context,
            start_scan,
            cancel_scan,
            locate,
            refresh_wifi,
            open_location_settings,
            open_sentry,
            open_web,
            save_report,
            reveal
        ])
        .setup(move |app| {
            let mut win = WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
                .title("AirSafe")
                .inner_size(1080.0, 680.0)
                .min_inner_size(820.0, 560.0)
                .visible(false)
                .center();
            // macOS keeps its native window buttons over the app's own title bar.
            #[cfg(target_os = "macos")]
            {
                win = win.title_bar_style(tauri::TitleBarStyle::Overlay).hidden_title(true);
            }
            #[cfg(not(target_os = "macos"))]
            {
                win = win.decorations(false).shadow(true);
            }
            if let Some(dir) = &data_dir {
                win = win.data_directory(dir.clone());
            }
            win.build()?;
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running AirSafe");
}

#[cfg(test)]
mod tests {
    use super::local_url;

    #[test]
    fn web_urls_stay_local() {
        assert_eq!(local_url("http://192.168.1.37/doc/page/login.asp").as_deref(), Some("http://192.168.1.37/"));
        assert_eq!(local_url("https://10.0.0.2:8443/").as_deref(), Some("https://10.0.0.2:8443/"));
        assert_eq!(local_url("http://192.168.1.10:1@attacker.example/"), None);
        assert_eq!(local_url("http://8.8.8.8/"), None);
        assert_eq!(local_url("file://192.168.1.2/"), None);
        assert_eq!(local_url("http://192.168.1.2:99999/"), None);
    }
}
