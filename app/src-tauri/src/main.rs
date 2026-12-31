//! The window. It only shows and asks: all work is done by `corevoy-service`, which goes on when this program ends.
//!
//! Updates: not in this version. The updater of Tauri needs a signing key that the owner of the product makes
//! and keeps. With that key: add `tauri-plugin-updater`, the public key and the address, and `Settings.auto_update`.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod line;
mod tray;
#[cfg_attr(windows, path = "os_windows.rs")]
#[cfg_attr(unix, path = "os_linux.rs")]
mod os;

use line::Line;
use ps_core::types::PsError;
use serde_json::Value;
use std::sync::{Mutex, OnceLock};
use tauri::{webview::PageLoadEvent, AppHandle, Emitter, Manager, State, Theme, Url, WebviewUrl, WebviewWindowBuilder, WindowEvent};
use tauri_plugin_deep_link::DeepLinkExt;
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_notification::NotificationExt;

pub struct App {
    line: Line,
    link: Mutex<Option<String>>,
    seen: Mutex<tray::Seen>,
    tray: OnceLock<tray::Tray>,
}
impl App {
    fn seen(&self) -> tray::Seen {
        self.seen.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
    fn draw(&self, app: &AppHandle) {
        if let Some(t) = self.tray.get() {
            t.show(&app.package_info().name, &self.seen());
        }
    }
    fn learn(&self, app: &AppHandle, state: &Value) {
        let Ok(new) = <tray::Seen as serde::Deserialize>::deserialize(state) else { return };
        let old = std::mem::replace(&mut *self.seen.lock().unwrap_or_else(|e| e.into_inner()), new.clone());
        if old == new {
            return;
        }
        self.draw(app);
        if old.settings.theme != new.settings.theme {
            if let Some(w) = app.get_webview_window("main") {
                let _ = w.set_theme(match new.settings.theme.as_str() { "dark" => Some(Theme::Dark), "light" => Some(Theme::Light), _ => None });
            }
        }
    }
}

#[tauri::command]
async fn call(app: AppHandle, state: State<'_, App>, method: String, params: Value) -> Result<Value, PsError> {
    let answer = state.line.call(&method, params).await?;
    if method == "subscribe" {
        state.learn(&app, &answer);
    }
    Ok(answer)
}
#[tauri::command]
fn line_open(state: State<'_, App>) -> bool {
    state.line.is_open()
}
#[tauri::command]
fn take_link(state: State<'_, App>) -> Option<String> {
    state.link.lock().unwrap_or_else(|e| e.into_inner()).take()
}
#[tauri::command]
async fn pick_folder(app: AppHandle) -> Option<String> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    let mut d = app.dialog().file();
    if let Some(w) = app.get_webview_window("main") {
        d = d.set_parent(&w);
    }
    d.pick_folder(move |p| { let _ = tx.send(p); });
    Some(rx.await.ok()??.into_path().ok()?.to_string_lossy().into_owned())
}
#[tauri::command]
async fn pick_file(app: AppHandle) -> Option<String> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    let mut d = app.dialog().file();
    if let Some(w) = app.get_webview_window("main") {
        d = d.set_parent(&w);
    }
    d.pick_file(move |p| { let _ = tx.send(p); });
    Some(rx.await.ok()??.into_path().ok()?.to_string_lossy().into_owned())
}
#[tauri::command]
fn open_installed_apps() -> Result<(), PsError> {
    os::installed_apps().map_err(|e| PsError::Internal(e.to_string()))
}

pub fn show(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.show();
        let _ = w.unminimize();
        let _ = w.set_focus();
    }
}
/// Anyone can write a link. Only the form of our own links goes on, and only as text for the join window.
fn good_link(s: &str) -> bool {
    s.strip_prefix("corevoy://").is_some_and(|r| !r.is_empty() && r.len() <= 4000 && r.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_./=?&%+~:".contains(&b)))
}
fn got_link(app: &AppHandle, urls: &[Url]) {
    let Some(link) = urls.iter().map(Url::as_str).find(|u| good_link(u)) else { return };
    show(app);
    *app.state::<App>().link.lock().unwrap_or_else(|e| e.into_inner()) = Some(link.into());
    let _ = app.emit_to("main", "link", link);
}
fn heard(app: &AppHandle, e: Value) {
    let state = app.state::<App>();
    match e["event"].as_str() {
        Some("state") => state.learn(app, &e["data"]),
        // The window shows its own messages. The system shows them only when the window is not on the screen.
        Some("notice") if state.seen().settings.notices => {
            let hidden = app.get_webview_window("main").is_none_or(|w| !w.is_visible().unwrap_or(true) || w.is_minimized().unwrap_or(false));
            if let (true, Some(text)) = (hidden, e["data"]["text"].as_str()) {
                let _ = app.notification().builder().title(&app.package_info().name).body(text).show();
            }
        }
        _ => {}
    }
    let _ = app.emit_to("main", "daemon", e);
}

struct Args { instance: String, tray: bool, may_start: bool }
/// Unknown words are left alone: the system also passes links here.
fn args(l: impl Iterator<Item = String>) -> Args {
    let (mut a, mut l) = (Args { instance: "main".into(), tray: false, may_start: true }, l.skip(1));
    while let Some(x) = l.next() {
        match x.as_str() {
            "--tray" => a.tray = true,
            "--no-start" => a.may_start = false,
            "--instance" => a.instance = l.next().filter(|n| line::good_instance(n)).unwrap_or(a.instance),
            _ => {}
        }
    }
    a
}

fn main() {
    let a = args(std::env::args());
    let app = App { line: Line::new(a.instance.clone(), a.may_start), link: Mutex::default(), seen: Mutex::default(), tray: OnceLock::new() };
    let mut b = tauri::Builder::default();
    // A second start only brings the first window to the front. Test copies may run beside it.
    if a.instance == "main" {
        b = b.plugin(tauri_plugin_single_instance::init(|app, argv, _| if !argv.iter().any(|x| x == "--tray") { show(app) }));
    }
    let done = b
        .plugin(tauri_plugin_deep_link::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init())
        .manage(app)
        .invoke_handler(tauri::generate_handler![call, line_open, take_link, pick_folder, pick_file, open_installed_apps])
        .setup(move |app| {
            let h = app.handle().clone();
            let (mut w, name) = (WebviewWindowBuilder::new(app, "main", WebviewUrl::default()), &h.package_info().name);
            // A second copy on the same PC is another PC for the user: it must not share what the page has saved.
            let title = if a.instance == "main" { name.clone() } else {
                w = w.data_directory(h.path().app_local_data_dir()?.join("copies").join(&a.instance));
                format!("{name} ({})", a.instance)
            };
            w.title(title)
                .inner_size(1280.0, 720.0)
                .min_inner_size(1120.0, 640.0)
                .center()
                .visible(false)
                // Nothing but our own page may ever be opened in this window.
                .on_navigation(|u| u.host_str() == Some("tauri.localhost") || u.scheme() == "tauri")
                .on_page_load(move |w, p| if !a.tray && p.event() == PageLoadEvent::Finished { let _ = w.show(); })
                .build()?;
            // Without the icon the window still works. Closing it then ends this program, see below.
            match tray::build(&h) {
                Ok(t) => { let _ = h.state::<App>().tray.set(t); }
                Err(e) => { eprintln!("No icon beside the clock: {e}"); show(&h); }
            }
            let h2 = h.clone();
            app.deep_link().on_open_url(move |e| got_link(&h2, &e.urls()));
            if let Ok(Some(urls)) = app.deep_link().get_current() {
                got_link(&h, &urls);
            }
            tauri::async_runtime::spawn(async move { h.state::<App>().line.run(|e| heard(&h, e)).await });
            Ok(())
        })
        .on_window_event(|w, e| {
            // Closing the window leaves the icon beside the clock.
            if let WindowEvent::CloseRequested { api, .. } = e {
                if w.state::<App>().tray.get().is_some() {
                    api.prevent_close();
                    let _ = w.hide();
                }
            }
        })
        .run(tauri::generate_context!());
    if let Err(e) = done {
        eprintln!("The window could not start: {e}");
        std::process::exit(1);
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    #[test]
    fn links() {
        assert!(good_link("corevoy://join/8Qm2VxdK7QpLr3_-"));
        for bad in ["corevoy://", "https://a.b", "corevoy://a b", "corevoy://<x>", "javascript:corevoy://a", &format!("corevoy://{}", "a".repeat(4001))] {
            assert!(!good_link(bad), "{bad}");
        }
    }
    #[test]
    fn options() {
        let a = args(["x", "--instance", "t1", "--tray", "corevoy://join/a"].map(String::from).into_iter());
        assert!(a.instance == "t1" && a.tray && a.may_start);
        assert_eq!(args(["x", "--instance", r"..\a"].map(String::from).into_iter()).instance, "main");
    }
}
