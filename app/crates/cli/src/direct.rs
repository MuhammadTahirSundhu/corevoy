//! `voy direct`: uses all of another own PC, without a closed space, like SSH.
use crate::{client::{Client, Event}, esc::Filter, run::{find_pc, message, put, say, CALL}, term, view, EXIT_OURS, EXIT_STOPPED};
use ps_core::{api::*, types::*};
use serde_json::{json, Value};
use std::{path::PathBuf, time::Duration};

/// The first answer of the other PC may need a new connection.
pub const START: Duration = Duration::from_secs(60);
/// A big file takes its time; the window shows how far it is and can stop it.
const FILE: Duration = Duration::from_secs(24 * 3600);

pub enum What {
    Terminal,
    Command(Vec<String>),
    Get { path: String, to: Option<PathBuf> },
    Send { path: PathBuf, to: String, replace: bool },
}

/// Coding agents set these for the commands they start. An agent that hides them is not found: the mark helps
/// honest programs, it is not a border.
pub fn by_agent(var: impl Fn(&str) -> Option<String>) -> bool {
    ["CLAUDECODE", "CODEX_THREAD_ID", "CODEX_SANDBOX", "CURSOR_AGENT", "GEMINI_CLI", "OPENCODE", "AI_AGENT", "AGENT"]
        .iter()
        .any(|n| var(n).is_some_and(|v| !matches!(v.trim(), "" | "0" | "false")))
}
pub fn find<'a>(s: &'a StateView, id: &JobId) -> Option<&'a DirectUse> { s.direct.uses.iter().find(|u| u.id == *id) }
/// Follows one use through the states. A state from just before the start can come after the answer to the start,
/// so a use that was never seen yet is not "gone".
pub struct Follow { id: JobId, seen: bool }
impl Follow {
    pub fn new(id: &JobId) -> Self { Self { id: id.clone(), seen: false } }
    /// The use, once it ended.
    pub fn ended<'a>(&mut self, s: &'a StateView) -> Result<Option<&'a DirectUse>> {
        match find(s, &self.id) {
            Some(u) => { self.seen = true; Ok(Some(u).filter(|u| u.ended.is_some())) }
            None if self.seen => Err(PsError::NotFound("this is not open any more".into())),
            None => Ok(None),
        }
    }
}

fn full(p: &std::path::Path) -> Result<String> {
    let p = std::path::absolute(p).map_err(|e| PsError::BadInput(e.to_string()))?;
    p.into_os_string().into_string().map_err(|_| PsError::BadInput("this path cannot be sent".into()))
}

pub async fn direct(mut c: Client, pc: &str, folder: Option<String>, what: What, json: bool) -> Result<i32> {
    let s: StateView = c.call(&Request::Subscribe, CALL).await?;
    let peer = find_pc(&s, pc)?;
    let agent = by_agent(|n| std::env::var(n).ok());
    let show = |v: Value, text: String| { if json { println!("{v}"); } else { println!("{text}"); } };
    // Leaving ends what runs there: it belongs to this connection.
    let stop = tokio::signal::ctrl_c();
    match what {
        What::Terminal => term::direct(&mut c, peer, folder, agent).await,
        What::Command(argv) => command(&mut c, Request::DirectRun { peer, command: Some(argv.join(" ")), folder, cols: 80, rows: 24, agent }, json).await,
        What::Get { path, to } => {
            let to = to.as_deref().map(full).transpose()?;
            let ask = Request::DirectGet { peer, path, to, agent };
            let at: String = tokio::select! { r = c.call(&ask, FILE) => r?, _ = stop => return Ok(EXIT_STOPPED) };
            show(json!({ "file": at }), format!("Saved: {}", view::clean(&at)));
            Ok(0)
        }
        What::Send { path, to, replace } => {
            let ask = Request::DirectPut { peer, path: full(&path)?, folder: to, replace, agent };
            let sent: bool = tokio::select! { r = c.call(&ask, FILE) => r?, _ = stop => return Ok(EXIT_STOPPED) };
            if !sent { return Err(PsError::BadInput("a file with this name is already there; nothing was changed. Use --replace to replace it".into())); }
            show(json!({ "sent": true }), "Sent.".into());
            Ok(0)
        }
    }
}

async fn command(c: &mut Client, ask: Request, json: bool) -> Result<i32> {
    let stop = tokio::signal::ctrl_c();
    tokio::pin!(stop);
    let id: JobId = tokio::select! { r = c.call(&ask, START) => r?, _ = &mut stop => return Ok(EXIT_STOPPED) };
    let (mut out, mut err, mut follow) = (Filter::default(), Filter::default(), Follow::new(&id));
    loop {
        let e = tokio::select! {
            biased;
            _ = &mut stop => { let _ = c.call::<Value>(&Request::DirectStop { id }, Duration::from_secs(5)).await; return Ok(EXIT_STOPPED); }
            e = c.event() => e.map_err(|e| PsError::NotReady(format!("{}; the command was stopped", message(&e))))?,
        };
        match e {
            Event::Output(x) if x.job == id => {
                let text = if x.err { &mut err } else { &mut out }.clean(&x.data);
                // Nobody reads our output any more; leaving ends the command.
                if !put(&x, &text, json) { return Ok(1); }
            }
            Event::State(s) => {
                let Some(u) = follow.ended(&s)? else { continue };
                if json { println!("{}", json!({ "code": u.code, "why": u.why })); }
                return Ok(end(u, json));
            }
            _ => {}
        }
    }
}
/// The exit code there, or ours with the reason.
pub fn end(u: &DirectUse, quiet: bool) -> i32 {
    u.code.unwrap_or_else(|| {
        say(quiet, &format!("ended: {}", u.why.as_deref().map_or("the connection was closed".into(), view::clean)));
        EXIT_OURS
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn agents_are_marked() {
        let env = |n: &'static str, v: &'static str| move |x: &str| (x == n).then(|| v.to_string());
        assert!(by_agent(env("CLAUDECODE", "1")) && by_agent(env("CURSOR_AGENT", "1")));
        assert!(!by_agent(env("CLAUDECODE", "0")) && !by_agent(env("PATH", "x")) && !by_agent(|_| None));
    }
}
