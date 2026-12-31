//! A small stand-in for the background program: speaks the local API over a real named pipe and runs
//! jobs as local programs. For tests only; it is never part of a release.
//! The file `mode` in `dir` changes its behaviour while it runs: ok, off, noroom, term (an interactive job runs already),
//! early (fails before the start was sent), late (fails after it, without a word), old (like early, but the state does not say it),
//! failed127 (runs, then fails with code 127), lost (ends after the answer to StartJob), vanish (ends without an answer), mute (never answers), broken (internal error).
use ps_core::{api::*, types::*};
use serde_json::{json, Value};
use std::{collections::HashMap, path::{Path, PathBuf}, process::Stdio, sync::{Arc, Mutex}};
use tokio::{io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader}, net::windows::named_pipe::ServerOptions, sync::{mpsc, oneshot}};

pub struct Fake { pub dir: PathBuf, pub project: PathBuf, pub test_command: String, /** Mode mcp: all connections see the same jobs, as in the real program. */ pub shared: (Jobs, Stops) }

fn state(f: &Fake, jobs: &[JobView]) -> Value {
    let mode = mode(&f.dir);
    let free = if mode == "noroom" { 1 } else { 8 };
    json!({
        "me": "aa", "person": "Tester", "pc_name": "Laptop", "version": "0", "borrow": true, "lend": false, "paused_until": null, "paused": false,
        "setup": { "state": "unknown" }, "settings": Settings::default(), "policy": SharePolicy::default(), "groups": [], "passes": [], "invite": null, "pairs": [],
        "pcs": [
            { "peer": "aa", "name": "Laptop", "person": "Tester", "mine": true, "online": true, "last_seen": null, "facts": PcFacts { threads: 12, ram_mib: 16384, ..Default::default() }, "offer": { "sharing": false, "why_not": "sharing is off", "limit": Power::default(), "free": Power::default(), "internet": true }, "jobs": [] },
            { "peer": "bb0011223344", "name": "Office PC", "person": "Ali", "mine": true, "agreed": true, "online": mode != "off", "last_seen": null, "facts": PcFacts { threads: 16, ram_mib: 32768, ..Default::default() }, "offer": { "sharing": true, "why_not": null, "limit": { "threads": 8, "ram_mib": 12288, "vram_mib": 0, "disk_mib": 20000 }, "free": { "threads": free, "ram_mib": 12288, "vram_mib": 0, "disk_mib": 20000 }, "internet": true }, "jobs": [] }],
        "jobs": jobs,
        "projects": [{ "id": "p1", "name": "x", "path": f.project, "tool": "claude", "test_command": f.test_command, "copy_env": false, "has_env": false, "size_mb": 1.0, "files": 3, "copies": [], "week_cpu_secs": [0,0,0,0,0,0,0], "last_run": null, "conflicts": 0 }],
        "conflicts": 0, "alerts": [], "plan": { "kind": "trial", "trial_ends": null, "team_allowed": true }, "claude": ClaudeView::default() })
}
fn mode(dir: &Path) -> String { std::fs::read_to_string(dir.join("mode")).unwrap_or_else(|_| "ok".into()).trim().to_string() }
pub fn log(dir: &Path, line: &str) {
    use std::io::Write;
    writeln!(std::fs::OpenOptions::new().create(true).append(true).open(dir.join("log")).unwrap(), "{line}").unwrap();
}

/// Serves until the process or runtime ends.
pub async fn serve(instance: String, f: Arc<Fake>) {
    let name = ps_cli::client::address(&instance).unwrap();
    let mut next = ServerOptions::new().first_pipe_instance(true).reject_remote_clients(true).create(&name).unwrap();
    loop {
        next.connect().await.unwrap();
        let pipe = std::mem::replace(&mut next, ServerOptions::new().reject_remote_clients(true).create(&name).unwrap());
        tokio::spawn(one(pipe, f.clone()));
    }
}
fn view(id: &JobId, argv: Vec<String>, interactive: bool, state: JobState) -> JobView {
    let spec = JobSpec { id: id.clone(), name: argv[0].clone(), kind: JobKind::Agent, need: Power::default(), argv, env: vec![], cwd: String::new(), project: None, interactive, tool: None, ports: vec![] };
    JobView { spec, user: PeerId("aa".into()), user_name: "Tester".into(), sharer: Some(PeerId("bb0011223344".into())), sharer_name: Some("Office PC".into()), state, created: 1, started: None, ended: None, ram_used_mib: None, sent_mb: 0.0, changed_files: 0, review_files: 0, local_ports: vec![], parts: None, start_sent: false, secs_left: None, cpu_secs: 0 }
}
pub type Jobs = Arc<Mutex<Vec<JobView>>>;
pub type Stops = Arc<Mutex<HashMap<String, oneshot::Sender<()>>>>;
async fn one(pipe: tokio::net::windows::named_pipe::NamedPipeServer, f: Arc<Fake>) {
    let (r, mut w) = tokio::io::split(pipe);
    let (tx, mut rx) = mpsc::channel::<Value>(64);
    let writer = tokio::spawn(async move { while let Some(v) = rx.recv().await { if w.write_all(format!("{v}\n").as_bytes()).await.is_err() { break; } } });
    let mut lines = BufReader::new(r).lines();
    let (jobs, stops) = if mode(&f.dir) == "mcp" { f.shared.clone() } else { Default::default() };
    if mode(&f.dir) == "term" { jobs.lock().unwrap().push(view(&JobId("feed0123".into()), vec!["claude".into()], true, JobState::Running)); }
    let mut direct: Option<Value> = None;
    while let Ok(Some(l)) = lines.next_line().await {
        let v: Value = serde_json::from_str(&l).unwrap();
        let id = v["id"].clone();
        let ok = |x: Value| json!({ "id": id, "ok": x });
        let err = |e: PsError| json!({ "id": id, "err": e });
        let req: Request = serde_json::from_value(v.clone()).unwrap();
        let answer = match req {
            Request::GetState | Request::Subscribe => ok(if let Some(d) = &direct { d.clone() } else { state(&f, &jobs.lock().unwrap()) }),
            Request::StartJob { argv, cwd, with_client, name, kind, need, ports, .. } => {
                log(&f.dir, &format!("start {} cwd={} with_client={with_client:?}", serde_json::to_string(&argv).unwrap(), cwd.clone().unwrap_or_default()));
                match mode(&f.dir).as_str() {
                    "off" => err(PsError::NotReachable("no other PC can be reached".into())),
                    "noroom" => err(PsError::NoRoom("no PC has free room".into())),
                    "broken" => err(PsError::Internal("broken".into())),
                    "mute" => continue,
                    "vanish" => return,
                    m => {
                        let jid = JobId("0123456789abcdef".into());
                        let mut j = view(&jid, argv.clone(), false, JobState::Copying { sent_mb: 0, total_mb: 1 });
                        (j.spec.name, j.spec.kind, j.spec.need) = (name, kind, need.unwrap_or_default());
                        j.local_ports = ports.iter().map(|p| (p + 1, *p)).collect();
                        if m == "mcp" { jobs.lock().unwrap().clear(); }
                        jobs.lock().unwrap().push(j);
                        let (stop, stopped) = oneshot::channel();
                        stops.lock().unwrap().insert(jid.0.clone(), stop);
                        tx.send(ok(json!(jid))).await.unwrap();
                        if m == "lost" { return; }
                        if matches!(m, "early" | "late" | "old") {
                            jobs.lock().unwrap()[0].start_sent = m == "late";
                            jobs.lock().unwrap()[0].state = JobState::Failed { exit_code: None, message: "it did not work".into() };
                            let mut data = state(&f, &jobs.lock().unwrap());
                            if m == "old" { data["jobs"][0].as_object_mut().unwrap().remove("start_sent"); }
                            tx.send(json!({ "event": "state", "data": data })).await.unwrap();
                            continue;
                        }
                        tokio::spawn(job(f.clone(), jobs.clone(), tx.clone(), argv, f.project.join(cwd.unwrap_or_default()), stopped));
                        continue;
                    }
                }
            }
            Request::DirectRun { peer, command, folder, agent, .. } => {
                log(&f.dir, &format!("direct {} {command:?} {folder:?} agent={agent}", peer.0));
                if mode(&f.dir) == "nodirect" { err(PsError::NotAllowed("Direct use is off on Office PC".into())) } else {
                    let (did, slow) = (JobId("d1".into()), command.as_deref() == Some("slow"));
                    let state = |ended: bool, why: Option<&str>| {
                        let mut v = state(&f, &jobs.lock().unwrap());
                        v["direct"] = json!({ "allowed": null, "uses": [{ "id": "d1", "peer": "bb0011223344", "here": false, "kind": "command", "text": "x", "agent": agent, "since": 1, "ended": ended.then_some(2), "code": (ended && why.is_none()).then_some(3), "why": why, "percent": null }] });
                        v
                    };
                    // As the real one can: a state from just before the start comes after the answer.
                    let before = self::state(&f, &jobs.lock().unwrap());
                    direct = Some(state(!slow, None));
                    tx.send(ok(json!(did))).await.unwrap();
                    tx.send(json!({ "event": "state", "data": before })).await.unwrap();
                    tx.send(json!({ "event": "output", "data": { "job": "d1", "data": "there\r\n" } })).await.unwrap();
                    tx.send(json!({ "event": "state", "data": direct })).await.unwrap();
                    continue;
                }
            }
            Request::DirectStop { id } => { log(&f.dir, &format!("direct stop {}", id.0)); ok(Value::Null) }
            Request::DirectGet { path, to, .. } => { log(&f.dir, &format!("direct get {path} {}", to.is_some())); ok(json!("C:\\Down\\a.txt")) }
            Request::DirectPut { path, folder, replace, .. } => { log(&f.dir, &format!("direct put {path} {folder} {replace}")); ok(json!(replace)) }
            Request::AgentsOn => ok(json!(mode(&f.dir) != "noagents")),
            Request::StopJob { job } => { if let Some(s) = stops.lock().unwrap().remove(&job.0) { let _ = s.send(()); } ok(Value::Null) }
            Request::JobOutput { .. } => ok(json!("text before\r\n")),
            Request::JobInput { job, data } => {
                log(&f.dir, &format!("input {data:?}"));
                tx.send(json!({ "event": "output", "data": { "job": job, "data": format!("<{data}>") } })).await.unwrap();
                if data == "q" { jobs.lock().unwrap()[0].state = JobState::Done { exit_code: 7 }; let v = state(&f, &jobs.lock().unwrap()); tx.send(json!({ "event": "state", "data": v })).await.unwrap(); }
                ok(Value::Null)
            }
            Request::ResizeJob { cols, rows, .. } => { log(&f.dir, &format!("size {cols}x{rows}")); ok(Value::Null) }
            _ => err(PsError::BadInput("not in the stand-in".into())),
        };
        if tx.send(answer).await.is_err() { break; }
    }
    // with_client: the client is gone, its jobs end.
    if !stops.lock().unwrap().is_empty() { log(&f.dir, "client gone"); }
    drop(stops);
    drop(tx);
    let _ = writer.await;
}
async fn job(f: Arc<Fake>, jobs: Jobs, tx: mpsc::Sender<Value>, mut argv: Vec<String>, dir: PathBuf, stopped: oneshot::Receiver<()>) {
    // Bash of the other PC: here the shell of Windows.
    if argv[0] == "bash" { argv = vec!["cmd".into(), "/c".into(), argv.pop().unwrap()]; }
    let set = |s: JobState| { jobs.lock().unwrap()[0].state = s; json!({ "event": "state", "data": state(&f, &jobs.lock().unwrap()) }) };
    jobs.lock().unwrap()[0].start_sent = true;
    let _ = tx.send(set(JobState::Running)).await;
    // Like Claude's marker for "ran on the other PC".
    // Scripts of the test project by full path: PATH may hold others with the same name.
    let own = dir.join(&argv[0]);
    let mut c = tokio::process::Command::new(if own.is_file() { own } else { argv[0].clone().into() });
    c.args(&argv[1..]).current_dir(dir).env("RAN_ON", "Office PC").env("OS", "Linux").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    let end = match c.spawn() {
        Err(_) => JobState::Failed { exit_code: Some(127), message: "program not found".into() },
        Ok(mut child) => {
            let (o, e) = (child.stdout.take().unwrap(), child.stderr.take().unwrap());
            async fn pump(mut r: impl tokio::io::AsyncRead + Unpin, tx: mpsc::Sender<Value>, err: bool) {
                let mut b = [0u8; 8192];
                while let Ok(n) = r.read(&mut b).await { if n == 0 { break; } let _ = tx.send(json!({ "event": "output", "data": { "job": "0123456789abcdef", "data": String::from_utf8_lossy(&b[..n]), "err": err } })).await; }
            }
            let all = async { let (_, _, s) = tokio::join!(pump(o, tx.clone(), false), pump(e, tx.clone(), true), child.wait()); s.unwrap().code().unwrap_or(1) };
            tokio::select! { c = all => if mode(&f.dir) == "failed127" { JobState::Failed { exit_code: Some(127), message: "x".into() } } else { JobState::Done { exit_code: c } }, _ = stopped => { log(&f.dir, "stopped"); JobState::Stopped { message: "stopped by you".into() } } }
        }
    };
    let _ = tx.send(set(JobState::Returning)).await;
    let _ = tx.send(set(end)).await;
}
