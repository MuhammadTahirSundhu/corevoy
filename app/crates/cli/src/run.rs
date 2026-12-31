//! `voy run`: runs a command on another PC as if it ran here.
use crate::{client::{Client, Event, Fail}, esc::Filter, EXIT_OURS, EXIT_STOPPED};
use ps_core::{api::*, types::*};
use serde_json::json;
use std::{io::Write, path::{Path, PathBuf}, time::Duration};

pub const CALL: Duration = Duration::from_secs(15);

pub struct Opts { pub on: Option<String>, pub project: Option<PathBuf>, pub no_project: bool, pub threads: Option<u32>, pub ram_gb: Option<f32>, pub ports: Vec<u16>, pub hook: bool, pub json: bool, pub argv: Vec<String> }

/// Finds a PC by name (big and small letters are the same) or by the start of its id.
pub fn find_pc(s: &StateView, name: &str) -> Result<PeerId> {
    let others: Vec<&PcView> = s.pcs.iter().filter(|p| p.peer != s.me).collect();
    let mut hit: Vec<&&PcView> = others.iter().filter(|p| p.name.eq_ignore_ascii_case(name)).collect();
    if hit.is_empty() && name.len() >= 6 { hit = others.iter().filter(|p| p.peer.0.starts_with(&name.to_lowercase())).collect(); }
    match hit[..] {
        [p] => Ok(p.peer.clone()),
        [] => Err(PsError::NotFound(format!("no PC with the name \"{name}\". Known: {}", others.iter().map(|p| crate::view::clean(&p.name)).collect::<Vec<_>>().join(", ")))),
        _ => Err(PsError::BadInput(format!("more than one PC has the name \"{name}\"; use the id from `voy pcs`"))),
    }
}
/// The project of `dir`; adds it only if the user named the folder himself.
pub async fn project(c: &mut Client, s: &StateView, named: Option<&Path>) -> Result<(ProjectId, String)> {
    let dir = match named { Some(d) => d.to_path_buf(), None => std::env::current_dir().map_err(|e| PsError::BadInput(e.to_string()))? };
    if let Some((p, sub)) = crate::project_of(&s.projects, &dir) { return Ok((p.id.clone(), sub)); }
    if named.is_none() {
        return Err(PsError::BadInput("this folder is not a project in Corevoy. Use --project . to add it (its files are then copied to the other PC), or --no-project to run without files".into()));
    }
    let full = std::path::absolute(&dir).ok().filter(|d| d.is_dir()).ok_or_else(|| PsError::NotFound(format!("the folder {} does not exist", dir.display())))?;
    c.call::<serde_json::Value>(&Request::AddProject { path: full.to_string_lossy().into_owned() }, Duration::from_secs(60)).await?;
    let s: StateView = c.call(&Request::GetState, CALL).await?;
    crate::project_of(&s.projects, &full).map(|(p, sub)| (p.id.clone(), sub)).ok_or_else(|| PsError::Internal("the project was not added".into()))
}

pub(crate) fn say(json: bool, text: &str) { if !json { eprintln!("[Corevoy] {text}"); } }
/// false = nobody reads our output any more (for example `| head`).
pub(crate) fn put(o: &OutputEvent, text: &str, json: bool) -> bool {
    if text.is_empty() { return true; }
    let r = if json {
        let mut out = std::io::stdout().lock();
        writeln!(out, "{}", json!({ "output": text, "err": o.err })).and_then(|()| out.flush())
    } else if o.err {
        let mut e = std::io::stderr().lock();
        e.write_all(text.as_bytes()).and_then(|()| e.flush())
    } else {
        let mut out = std::io::stdout().lock();
        out.write_all(text.as_bytes()).and_then(|()| out.flush())
    };
    r.is_ok()
}

/// The other PC chooses exit codes, messages and states, and its changed files may already be here. So only
/// what OUR background program knows may lead to `NotRun`: the job was never made, or its start was never sent.
enum End { Exit(i32), /** Certain: no other PC was asked to start it. */ NotRun(String) }

pub async fn run(instance: &str, o: Opts) -> i32 {
    let refuse = |why: &str| {
        if o.json { println!("{}", json!({ "error": why })); } else { eprintln!("voy: {why}"); }
        EXIT_OURS
    };
    // An allow rule for `voy run --hook` must not allow more than the hook does.
    if o.hook && (o.on.is_some() || o.project.is_some() || o.no_project || o.threads.is_some() || o.ram_gb.is_some() || !o.ports.is_empty() || o.json) { return refuse("--hook takes only a command; nothing was run"); }
    let ready = async {
        let mut c = Client::connect(instance, Duration::from_secs(2)).await?;
        let s: StateView = c.call(&Request::Subscribe, CALL).await?;
        Ok::<_, PsError>((c, s))
    };
    let (c, s) = match ready.await {
        Ok(x) => x,
        // Without the list of projects we cannot check the command.
        Err(e) if o.hook => return refuse(&format!("{}; nothing was run. Run the command without `voy run --hook --`", message(&e))),
        Err(e) => return refuse(&message(&e)),
    };
    if o.hook {
        if !std::env::current_dir().is_ok_and(|d| crate::hook::may_move(&o.argv, &d, &s)) {
            return refuse("--hook is only for commands that the Claude Code hook itself sends to another PC; nothing was run. Run the command without `voy run --hook --`");
        }
        if std::env::var_os("VOY_LOCAL").is_some_and(|v| !v.is_empty() && v != "0") { return local(&o.argv).await; }
    }
    let end = match remote(c, s, &o).await { Ok(e) => e, Err(e) => End::NotRun(message(&e)) };
    match end {
        End::Exit(c) => c,
        End::NotRun(why) if o.hook => { say(false, &format!("runs on this laptop: {why}")); local(&o.argv).await }
        End::NotRun(why) => refuse(&why),
    }
}
/// The text of an error without its kind, which says nothing to people.
pub fn message(e: &PsError) -> String {
    match e {
        PsError::NotAllowed(m) | PsError::NoRoom(m) | PsError::NotReachable(m) | PsError::NotFound(m) | PsError::BadInput(m) | PsError::Expired(m) | PsError::NotReady(m) | PsError::Internal(m) if !m.is_empty() => crate::view::clean(m),
        _ => crate::view::clean(&e.to_string()),
    }
}

/// An error means: the job was never made.
async fn remote(mut c: Client, s: StateView, o: &Opts) -> Result<End> {
    let again = if o.hook { ". It may have run there, so it was not run here; with VOY_LOCAL=1 it runs on this laptop" } else { "" };
    let sharer = o.on.as_deref().map(|n| find_pc(&s, n)).transpose()?;
    let (project, cwd) = if o.no_project { (None, None) } else { let (p, d) = project(&mut c, &s, o.project.as_deref()).await?; (Some(p), Some(d).filter(|d| !d.is_empty())) };
    let kind = if o.hook { JobKind::Tests } else { JobKind::Command };
    let base = ps_core::policy::default_need(kind);
    let need = Power { threads: o.threads.unwrap_or(base.threads), ram_mib: o.ram_gb.map_or(base.ram_mib, |g| (g * 1024.0) as u64), ..base };
    let name: String = o.argv.join(" ").chars().filter(|c| !c.is_control()).take(80).collect();
    let start = Request::StartJob {
        name, kind, project, argv: o.argv.clone(),
        // Without a size the service takes the usual one, or less where the other PC lends less.
        need: (o.threads.is_some() || o.ram_gb.is_some()).then_some(need),
        sharer, interactive: false, tool: None, ports: o.ports.clone(), frames: None, cwd, with_client: Some(true),
    };
    let stop = tokio::signal::ctrl_c();
    tokio::pin!(stop);
    let id: JobId = tokio::select! {
        r = c.call_sure(&start, Duration::from_secs(60)) => match r {
            Ok(id) => id,
            Err(Fail::Refused(e)) => return Err(e),
            Err(Fail::Unknown(e)) => { say(o.json, &format!("{}{again}", message(&e))); return Ok(End::Exit(EXIT_OURS)); }
        },
        // Leaving closes the pipe: the job, if there is one, ends with it.
        _ = &mut stop => return Ok(End::Exit(EXIT_STOPPED)),
    };
    if o.json { println!("{}", json!({ "job": id })); }

    let (mut stopping, mut deadline, mut ran, mut last, mut links) = (false, None, false, String::new(), false);
    let (mut out, mut err) = (Filter::default(), Filter::default());
    loop {
        let ev = tokio::select! {
            biased;
            _ = &mut stop, if !stopping => {
                (stopping, deadline) = (true, Some(tokio::time::Instant::now() + Duration::from_secs(10)));
                say(o.json, "stopping");
                let _ = c.call::<serde_json::Value>(&Request::StopJob { job: id.clone() }, Duration::from_secs(5)).await;
                continue;
            }
            () = async { match deadline { Some(d) => tokio::time::sleep_until(d).await, None => std::future::pending().await } } => return Ok(End::Exit(EXIT_STOPPED)),
            e = c.event() => match e {
                Ok(e) => e,
                Err(e) => { say(o.json, &format!("{}; the command was stopped{}", message(&e), if stopping { "" } else { again })); return Ok(End::Exit(EXIT_OURS)); }
            },
        };
        match ev {
            Event::Output(x) if x.job == id => {
                ran = true;
                let text = if x.err { &mut err } else { &mut out }.clean(&x.data);
                if !put(&x, &text, o.json) {
                    let _ = c.call::<serde_json::Value>(&Request::StopJob { job: id.clone() }, Duration::from_secs(5)).await;
                    return Ok(End::Exit(1));
                }
            }
            Event::State(s) => {
                let Some(j) = s.jobs.iter().find(|j| j.spec.id == id) else { continue };
                let pc = crate::view::clean(j.sharer_name.as_deref().unwrap_or("the other PC"));
                let key = match &j.state { JobState::Copying { .. } => format!("copying the project to {pc}"), JobState::Waiting { reason } => format!("waiting: {}", crate::view::clean(reason)), JobState::Running => format!("runs on {pc}"), _ => String::new() };
                if o.json { println!("{}", json!({ "state": j.state, "pc": j.sharer_name })); }
                // For Claude the output stays exactly as if the command ran here.
                else if !o.hook && key != last && !key.is_empty() { say(false, &key); last = key; }
                if !links && !j.local_ports.is_empty() {
                    links = true;
                    for (here, there) in &j.local_ports { say(o.json, &format!("port {there} of the program is http://localhost:{here} on this PC")); }
                    if o.json { println!("{}", json!({ "ports": j.local_ports.iter().map(|(here, there)| json!({ "port": there, "here": here })).collect::<Vec<_>>() })); }
                }
                ran |= matches!(j.state, JobState::Running | JobState::Returning);
                if !j.state.ended() { continue; }
                if stopping { return Ok(End::Exit(EXIT_STOPPED)); }
                if j.review_files > 0 { say(o.json, &format!("{} returned files wait for your check in the Corevoy window", j.review_files)); }
                if s.conflicts > 0 && j.changed_files > 0 { say(o.json, "some files were changed on both PCs; look at \"Changed on both PCs\" in the Corevoy window"); }
                return Ok(match &j.state {
                    // `ran` only makes it stricter.
                    JobState::Failed { exit_code: None, message } if !j.start_sent && !ran => End::NotRun(crate::view::clean(message)),
                    JobState::Done { exit_code: code @ (97 | 127) } | JobState::Failed { exit_code: Some(code @ (97 | 127)), .. } => {
                        say(o.json, &format!("exit code {code}: the program or packages it needs are missing on {pc}{}", if o.hook { "; use VOY_LOCAL=1 to run it on this laptop" } else { "" }));
                        End::Exit(*code)
                    }
                    JobState::Done { exit_code } => End::Exit(*exit_code),
                    JobState::Failed { exit_code: Some(code), .. } => End::Exit(*code),
                    JobState::Failed { message, .. } => { say(o.json, &format!("{}{again}", crate::view::clean(message))); End::Exit(EXIT_OURS) }
                    JobState::Stopped { message } => { say(o.json, &format!("stopped: {}", crate::view::clean(message))); End::Exit(EXIT_OURS) }
                    _ => End::Exit(EXIT_OURS),
                });
            }
            _ => {}
        }
    }
}

// ---- on this laptop ----
/// Runs the command here, through the same kind of shell that would have run it, with our own input and output.
async fn local(argv: &[String]) -> i32 {
    let mut child = match crate::os::local_command(argv).spawn() { Ok(c) => c, Err(e) => { eprintln!("{}: {e}", argv[0]); return 127; } };
    // Ctrl+C reaches the child by itself; we only wait for its end.
    let ignore = async { loop { if tokio::signal::ctrl_c().await.is_err() { std::future::pending::<()>().await; } } };
    tokio::select! { r = child.wait() => r.map_or(1, crate::os::exit_code), () = ignore => 1 }
}
