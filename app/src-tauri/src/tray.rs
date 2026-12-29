//! The small icon beside the clock: open the window, share on or off, pause for an hour.
use crate::{show, App};
use serde::Deserialize;
use serde_json::{json, Value};
use std::time::{SystemTime, UNIX_EPOCH};
use tauri::{
    menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem},
    tray::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent},
    AppHandle, Emitter, Manager, Wry,
};

/// The few parts of the state that this side needs.
#[derive(Clone, Default, Deserialize, PartialEq)]
pub struct Seen {
    pub me: String,
    pub borrow: bool,
    pub lend: bool,
    pub paused: bool,
    pub policy: Policy,
    pub setup: Setup,
    pub settings: Settings,
    pub jobs: Vec<Job>,
}
#[derive(Clone, Default, Deserialize, PartialEq)]
pub struct Policy { pub enabled: bool }
#[derive(Clone, Default, Deserialize, PartialEq)]
pub struct Setup { pub state: String }
#[derive(Clone, Default, Deserialize, PartialEq)]
pub struct Settings { pub notices: bool, pub theme: String }
#[derive(Clone, Default, Deserialize, PartialEq)]
pub struct Job { pub user: String, pub sharer: Option<String>, pub state: JobState }
#[derive(Clone, Default, Deserialize, PartialEq)]
pub struct JobState { pub state: String }

impl Seen {
    pub fn sharing(&self) -> bool {
        self.lend && !self.paused && self.policy.enabled
    }
    fn jobs(&self, here: bool) -> usize {
        self.jobs.iter().filter(|j| {
            let (mine, on_me) = (j.user == self.me, j.sharer.as_ref() == Some(&self.me));
            matches!(j.state.state.as_str(), "copying" | "running" | "returning") && if here { on_me && !mine } else { mine && j.sharer.is_some() && !on_me }
        }).count()
    }
    fn line(&self) -> String {
        let n = |n: usize| if n == 1 { "1 job".to_string() } else { format!("{n} jobs") };
        let gives = if !self.sharing() { "This PC gives nothing now".into() } else { format!("Gives power to {}", n(self.jobs(true))) };
        match self.jobs(false) {
            0 => gives,
            u => format!("{gives}\nUses other PCs for {}", n(u)),
        }
    }
}

pub struct Tray { icon: TrayIcon<Wry>, share: CheckMenuItem<Wry>, pause: MenuItem<Wry> }
impl Tray {
    pub fn show(&self, name: &str, s: &Seen) {
        let on = s.sharing();
        let _ = self.icon.set_tooltip(Some(format!("{name}\n{}", s.line())));
        let _ = self.share.set_checked(on);
        let _ = self.pause.set_enabled(on);
    }
}

pub fn build(app: &AppHandle) -> tauri::Result<Tray> {
    let name = &app.package_info().name;
    let open = MenuItem::with_id(app, "open", format!("Open {name}"), true, None::<&str>)?;
    let share = CheckMenuItem::with_id(app, "share", "Share this PC", true, false, None::<&str>)?;
    let pause = MenuItem::with_id(app, "pause", "Pause sharing for 1 hour", false, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Close the window (sharing goes on)", true, None::<&str>)?;
    let line = PredefinedMenuItem::separator(app)?;
    let menu = Menu::with_items(app, &[&open, &share, &pause, &line, &quit])?;
    let mut tray = TrayIconBuilder::with_id("main").tooltip(name).menu(&menu).show_menu_on_left_click(false);
    if let Some(i) = app.default_window_icon() {
        tray = tray.icon(i.clone());
    }
    let icon = tray
        .on_menu_event(|app, e| match e.id.as_ref() {
            "open" => show(app),
            "share" => act(app, false),
            "pause" => act(app, true),
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|t, e| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = e {
                show(t.app_handle());
            }
        })
        .build(app)?;
    Ok(Tray { icon, share, pause })
}

/// The calls for one click. None: the person has to choose something in the window first.
fn plan(s: &Seen, hour: bool, now: u64) -> Option<Vec<(&'static str, Value)>> {
    if hour || s.sharing() {
        let until = hour.then_some(now + 3600);
        return Some(vec![("pause", json!({ "finish": true, "until": until }))]);
    }
    if s.setup.state != "ready" || !s.policy.enabled {
        return None;
    }
    let mut l = vec![];
    if !s.lend {
        l.push(("set_roles", json!({ "borrow": s.borrow, "lend": true })));
    }
    if s.paused {
        l.push(("resume", Value::Null));
    }
    Some(l)
}
fn act(app: &AppHandle, hour: bool) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let state = app.state::<App>();
        let seen = state.seen();
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or_default();
        let Some(calls) = plan(&seen, hour, now) else { return show(&app) };
        for (method, params) in calls {
            if let Err(e) = state.line.call(method, params).await {
                show(&app);
                let _ = app.emit_to("main", "daemon", json!({ "event": "notice", "data": { "text": e.to_string(), "good": false, "at": now } }));
                break;
            }
        }
        // Windows has already turned the mark round by itself: show the truth again.
        state.draw(&app);
    });
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    fn seen(lend: bool, paused: bool, enabled: bool, setup: &str) -> Seen {
        Seen { me: "a".into(), lend, paused, policy: Policy { enabled }, setup: Setup { state: setup.into() }, ..Seen::default() }
    }
    #[test]
    fn one_click() {
        let names = |s: Seen, h| plan(&s, h, 100).map(|l| l.into_iter().map(|(m, _)| m).collect::<Vec<_>>());
        assert_eq!(names(seen(true, false, true, "ready"), false), Some(vec!["pause"]));
        assert_eq!(names(seen(true, true, true, "ready"), false), Some(vec!["resume"]));
        assert_eq!(names(seen(false, true, true, "ready"), false), Some(vec!["set_roles", "resume"]));
        assert_eq!(names(seen(false, false, true, "missing"), false), None);
        assert_eq!(plan(&seen(true, false, true, "ready"), true, 100).unwrap()[0].1["until"], 3700);
    }
    #[test]
    fn words() {
        let mut s = seen(true, false, true, "ready");
        let job = |user: &str, sharer: &str| Job { user: user.into(), sharer: Some(sharer.into()), state: JobState { state: "running".into() } };
        s.jobs = vec![job("b", "a"), job("a", "c"), job("a", "c"), job("a", "a")];
        assert_eq!(s.line(), "Gives power to 1 job\nUses other PCs for 2 jobs");
        assert_eq!(seen(false, false, true, "ready").line(), "This PC gives nothing now");
    }
    /// The small copy of the state must fit the real one.
    #[test]
    fn reads_the_real_settings() {
        let s: Settings = serde_json::from_value(serde_json::to_value(ps_core::api::Settings::default()).unwrap()).unwrap();
        assert!(s.notices && s.theme == "system");
        let p: Policy = serde_json::from_value(serde_json::to_value(ps_core::types::SharePolicy::default()).unwrap()).unwrap();
        let _ = p.enabled;
    }
}
