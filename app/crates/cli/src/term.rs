//! `voy attach`: the real terminal of a job on another PC, with keys, colours and size.
use crate::{client::{Client, Event}, run::{message, CALL}, EXIT_OURS};
use ps_core::{api::*, types::*};
use std::{io::{IsTerminal, Write}, time::Duration};
use tokio::sync::mpsc;

enum Key { Text(String), Size(u16, u16) }
/// Ctrl+] leaves the terminal; the job goes on.
const LEAVE: char = '\u{1d}';

pub async fn attach(c: &mut Client, id: &JobId) -> i32 {
    match inner(c, id).await {
        Ok(code) => code,
        Err(e) => { eprintln!("voy: {}", message(&e)); EXIT_OURS }
    }
}
fn out(s: &str) -> bool {
    let mut o = std::io::stdout().lock();
    o.write_all(s.as_bytes()).and_then(|()| o.flush()).is_ok()
}
fn code(j: &JobView) -> Option<i32> {
    match &j.state { JobState::Done { exit_code } => Some(*exit_code), JobState::Failed { exit_code, .. } => Some(exit_code.unwrap_or(EXIT_OURS)), JobState::Stopped { .. } => Some(EXIT_OURS), _ => None }
}
async fn inner(c: &mut Client, id: &JobId) -> Result<i32> {
    let s: StateView = c.call(&Request::Subscribe, CALL).await?;
    let job = s.jobs.iter().find(|j| j.spec.id == *id).ok_or_else(|| PsError::NotFound("this job does not exist any more".into()))?;
    let past: String = c.call(&Request::JobOutput { job: id.clone() }, CALL).await?;
    c.drop_waiting_output();
    if let Some(end) = code(job) { out(&past); return Ok(end); }
    let live = job.spec.interactive && std::io::stdin().is_terminal() && std::io::stdout().is_terminal();
    if live { eprintln!("[Corevoy] {} on {}. Ctrl+] leaves; the job goes on.", crate::view::clean(&job.spec.name), crate::view::clean(job.sharer_name.as_deref().unwrap_or("another PC"))); }
    let (_raw, mut keys) = if live { let (r, k) = console::open().map_err(|e| PsError::Internal(format!("the terminal cannot be used: {e}")))?; (Some(r), Some(k)) } else { (None, None) };
    out(&past);
    if let Some((cols, rows)) = live.then(console::size).flatten() { c.call::<serde_json::Value>(&Request::ResizeJob { job: id.clone(), cols, rows }, CALL).await?; }
    loop {
        tokio::select! {
            e = c.event() => match e? {
                Event::Output(o) if o.job == *id => if !out(&o.data) { return Ok(1); },
                Event::State(s) => match s.jobs.iter().find(|j| j.spec.id == *id) { Some(j) => if let Some(end) = code(j) { return Ok(end); }, None => return Err(PsError::NotFound("this job does not exist any more".into())) },
                _ => {}
            },
            k = async { match &mut keys { Some(k) => k.recv().await, None => std::future::pending().await } } => match k {
                Some(Key::Text(t)) => {
                    let (now, leave) = t.split_once(LEAVE).map_or((t.as_str(), false), |(a, _)| (a, true));
                    if !now.is_empty() { c.call::<serde_json::Value>(&Request::JobInput { job: id.clone(), data: now.to_string() }, CALL).await?; }
                    if leave { out("\r\n[Corevoy] The job goes on. `voy attach` opens it again.\r\n"); return Ok(0); }
                }
                Some(Key::Size(cols, rows)) => { c.call::<serde_json::Value>(&Request::ResizeJob { job: id.clone(), cols, rows }, CALL).await?; }
                None => return Err(PsError::Internal("the terminal was closed".into())),
            },
        }
    }
}
/// A terminal of another own PC. It ends with this program.
pub async fn direct(c: &mut Client, peer: PeerId, folder: Option<String>, agent: bool) -> Result<i32> {
    if !(std::io::stdin().is_terminal() && std::io::stdout().is_terminal()) { return Err(PsError::BadInput("a terminal needs a real window; give a command: voy direct PC -- COMMAND".into())); }
    let (cols, rows) = console::size().unwrap_or((80, 24));
    let id: JobId = c.call(&Request::DirectRun { peer, command: None, folder, cols, rows, agent }, crate::direct::START).await?;
    eprintln!("[Corevoy] The whole PC, without a closed space. Ctrl+] ends it.");
    let (raw, mut keys) = console::open().map_err(|e| PsError::Internal(format!("the terminal cannot be used: {e}")))?;
    let mut follow = crate::direct::Follow::new(&id);
    let code = loop {
        tokio::select! {
            e = c.event() => match e? {
                Event::Output(o) if o.job == id => if !out(&o.data) { return Ok(1); },
                Event::State(s) => if let Some(u) = follow.ended(&s)? { drop(raw); break crate::direct::end(u, false); },
                _ => {}
            },
            k = keys.recv() => {
                let ask = match k {
                    Some(Key::Text(t)) => match t.split_once(LEAVE) {
                        Some(_) => { let _ = c.call::<serde_json::Value>(&Request::DirectStop { id: id.clone() }, Duration::from_secs(5)).await; break 0; }
                        None => Request::JobInput { job: id.clone(), data: t },
                    },
                    Some(Key::Size(cols, rows)) => Request::ResizeJob { job: id.clone(), cols, rows },
                    None => return Err(PsError::Internal("the terminal was closed".into())),
                };
                // Refused when typed while it ended: the next state says so, and a lost connection shows at the next event.
                let _ = c.call::<serde_json::Value>(&ask, CALL).await;
            }
        }
    };
    Ok(code)
}
/// Waits until the job has a PC and runs, or ended.
pub async fn wait_running(c: &mut Client, id: &JobId) -> Result<()> {
    let mut last = String::new();
    loop {
        let e = tokio::time::timeout(Duration::from_secs(3600), c.event()).await.map_err(|_| PsError::NotReady("waited one hour".into()))??;
        let Event::State(s) = e else { continue };
        let Some(j) = s.jobs.iter().find(|j| j.spec.id == *id) else { continue };
        let text = match &j.state { JobState::Waiting { reason } => format!("waiting: {}", crate::view::clean(reason)), JobState::Copying { .. } => "copying the project".into(), _ => return Ok(()) };
        if text != last { eprintln!("[Corevoy] {text}"); last = text; }
    }
}

#[cfg_attr(windows, path = "console_windows.rs")]
#[cfg_attr(unix, path = "console_linux.rs")]
mod console;
