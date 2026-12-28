#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod engine; mod exits; mod gate; mod tor;
#[cfg(windows)] mod ras;
#[cfg(windows)] #[path = "winproxy.rs"] mod proxy;
#[cfg(target_os = "macos")] #[path = "mac/ras.rs"] mod ras;
#[cfg(target_os = "macos")] #[path = "mac/proxy.rs"] mod proxy;
use engine::{Engine, Location, Session, Status};
use std::{sync::Arc, time::Duration};
use tauri::{menu::{Menu, MenuItem}, tray::{MouseButton, TrayIconBuilder, TrayIconEvent}, Emitter, Manager, RunEvent, WindowEvent};

type State<'a> = tauri::State<'a, Arc<Engine>>;

#[tauri::command]
async fn locations(e: State<'_>) -> Result<Vec<Location>, String> { Ok(e.locations().await) }
#[tauri::command]
async fn connect(app: tauri::AppHandle, e: State<'_>, id: String) -> Result<Session, String> {
    // Own task: if the engine ever panics, the UI gets an error and the
    // system is cleaned up instead of showing "Connecting" forever.
    let engine = e.inner().clone();
    let run = tauri::async_runtime::spawn(async move { engine.connect(&id, |m| { let _ = app.emit("progress", m); }).await });
    match run.await {
        Ok(r) => r,
        Err(_) => { e.disconnect().await?; Err("Something went wrong inside AVPN. Please try again.".into()) }
    }
}
#[tauri::command]
async fn disconnect(e: State<'_>) -> Result<(), String> { e.disconnect().await }
#[tauri::command]
async fn status(e: State<'_>) -> Result<Status, String> { Ok(e.status().await) }

fn show(app: &tauri::AppHandle) {
    if let Some(w) = app.get_webview_window("main") { let _ = w.show(); let _ = w.unminimize(); let _ = w.set_focus(); }
}

fn quit(app: &tauri::AppHandle) {
    if let Some(w) = app.get_webview_window("main") { let _ = w.hide(); }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let e = app.state::<Arc<Engine>>().inner().clone();
        // RunEvent::Exit cleans up again, so a stuck hang-up cannot keep the app open.
        let _ = tokio::time::timeout(Duration::from_secs(15), e.disconnect()).await;
        app.exit(0);
    });
}

/// The window is often hidden, so the tray says what is going on, and a
/// protection that ended by itself brings the window back.
fn announce(app: &tauri::AppHandle, state: &str) {
    let text = match state { "on" => "AVPN: connected", "busy" => "AVPN: connecting", "dropped" => "AVPN: connection lost, reconnecting", _ => "AVPN: not protected" };
    if let Some(t) = app.tray_by_id("main") { let _ = t.set_tooltip(Some(text)); }
    if state == "lost" { show(app); }
}

fn data_dir() -> std::path::PathBuf {
    #[cfg(target_os = "macos")]
    if let Some(h) = std::env::var_os("HOME") { return std::path::PathBuf::from(h).join("Library/Application Support/AVPN"); }
    std::env::var_os("LOCALAPPDATA").map(std::path::PathBuf::from).unwrap_or_else(std::env::temp_dir).join("app.avpn.desktop") // not the install folder; the uninstaller can clear this one
}

/// `avpn.exe --selftest device-JP [--full]`: connect, report, disconnect.
/// Writes JSON to the file named by AVPN_OUT. Split tunnel unless --full.
fn selftest(id: String, full: bool) {
    let mut e = Engine::new(data_dir());
    e.split_for_tests = !full;
    let rt = tokio::runtime::Runtime::new().expect("runtime");
    let out = rt.block_on(async {
        let t = std::time::Instant::now();
        let r = e.connect(&id, |_| {}).await;
        let secs = t.elapsed().as_secs_f32();
        let during = e.status().await.state;
        // AVPN_HOLD=seconds keeps the tunnel up for checks from outside the app.
        if let (Ok(_), Some(n)) = (&r, std::env::var("AVPN_HOLD").ok().and_then(|v| v.parse().ok())) {
            if let Some(p) = std::env::var_os("AVPN_UP") { let _ = std::fs::write(p, "up"); }
            tokio::time::sleep(std::time::Duration::from_secs(n)).await;
        }
        let undo = e.disconnect().await;
        serde_json::json!({ "id": id, "seconds": secs, "session": r.as_ref().ok(), "error": r.as_ref().err(), "during": during, "after": e.status().await.state, "cleanup_error": undo.err(), "ras_left_up": ras::up().await })
    });
    if let Some(p) = std::env::var_os("AVPN_OUT") { let _ = std::fs::write(p, out.to_string()); }
}

fn main() {
    // Tor's TLS needs an explicit crypto backend.
    let _ = rustls::crypto::ring::default_provider().install_default();
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some("--selftest") {
        return selftest(args.get(2).cloned().unwrap_or_default(), args.iter().any(|a| a == "--full"));
    }
    match args.get(1).map(String::as_str) {
        Some("--guard") => return proxy::guard(args.get(2).and_then(|p| p.parse().ok()).unwrap_or(0), engine::backup_file(&data_dir())),
        Some("--restore") => { let _ = proxy::restore(&engine::backup_file(&data_dir())); return; }
        // Run by the uninstaller: leave no proxy, tunnel or VPN entry behind.
        Some("--cleanup") => { let _ = proxy::restore(&engine::backup_file(&data_dir())); ras::remove(); return; }
        _ => {}
    }
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _, _| show(app)))
        .invoke_handler(tauri::generate_handler![locations, connect, disconnect, status])
        .setup(|app| {
            app.manage(Arc::new(Engine::new(data_dir())));
            let menu = Menu::with_items(app, &[&MenuItem::with_id(app, "open", "Open AVPN", true, None::<&str>)?, &MenuItem::with_id(app, "quit", "Disconnect and quit", true, None::<&str>)?])?;
            let mut tray = TrayIconBuilder::with_id("main").tooltip("AVPN").menu(&menu).show_menu_on_left_click(false)
                .on_menu_event(|app, ev| if ev.id == "quit" { quit(app) } else { show(app) })
                .on_tray_icon_event(|t, ev| if let TrayIconEvent::Click { button: MouseButton::Left, .. } = ev { show(t.app_handle()) });
            if let Some(i) = app.default_window_icon() { tray = tray.icon(i.clone()); }
            tray.build(app)?;
            let (h, e) = (app.handle().clone(), app.state::<Arc<Engine>>().inner().clone());
            tauri::async_runtime::spawn(async move { e.watch(|s| announce(&h, s)).await });
            Ok(())
        })
        .on_window_event(|w, ev| if let WindowEvent::CloseRequested { api, .. } = ev {
            api.prevent_close();
            // Closing while protected keeps the tunnel alive in the tray.
            if w.state::<Arc<Engine>>().idle() { quit(w.app_handle()) } else { let _ = w.hide(); }
        })
        .build(tauri::generate_context!()).expect("AVPN could not start");
    // Also reached at Windows sign-out and shutdown.
    app.run(|app, ev| match ev {
        RunEvent::Exit => app.state::<Arc<Engine>>().shutdown(),
        #[cfg(target_os = "macos")]
        RunEvent::Reopen { .. } => show(app), // Dock icon
        _ => {}
    });
}
