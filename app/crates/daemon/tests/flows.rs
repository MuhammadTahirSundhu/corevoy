//! End-to-end flows. Every test starts its own background programs as real processes with their
//! own folders and talks to them only through the named pipe. Jobs run in `FakeSpaces`: as local
//! programs, so walls and limits inside the private Ubuntu are NOT tested here.
//! The jobs use Windows commands (`ping -n`, `cmd`, PowerShell), so these tests run only on Windows.
#![cfg(windows)]
#![allow(clippy::unwrap_used)]
use ps_core::{
    api::Relay,
    peer::*,
    types::{JobId, JobKind, JobSpec, JobState, PcFacts, PeerId, Power, ProjectId, PsError},
};
use serde_json::{json, Value};
use std::{
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    time::timeout,
};

const WAIT: Duration = Duration::from_secs(40);

/// A port that no other test gets. Below the range from which the system hands out ports by itself.
fn free_port() -> u16 {
    static NEXT: std::sync::atomic::AtomicU16 = std::sync::atomic::AtomicU16::new(0);
    let start = (std::process::id() % 100) as u16 * 100;
    loop {
        let port = 20_000 + (start + NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) % 10_000;
        if std::net::UdpSocket::bind(("127.0.0.1", port)).is_ok() {
            return port;
        }
    }
}
fn rnd() -> String {
    ps_daemon::state::new_id()[..10].to_string()
}

#[cfg(windows)]
type Pipe = tokio::net::windows::named_pipe::NamedPipeClient;
#[cfg(windows)]
async fn open_pipe(name: &str) -> std::io::Result<Pipe> {
    tokio::net::windows::named_pipe::ClientOptions::new().open(name)
}
#[cfg(unix)]
type Pipe = tokio::net::UnixStream;
#[cfg(unix)]
async fn open_pipe(name: &str) -> std::io::Result<Pipe> {
    Pipe::connect(name).await
}

struct Conn {
    pipe: Pipe,
    buf: Vec<u8>,
    id: u64,
    events: Vec<Value>,
}
impl Conn {
    async fn open(instance: &str) -> Conn {
        let name = ps_core::pc::address(instance).unwrap();
        let start = Instant::now();
        loop {
            match open_pipe(&name).await {
                Ok(pipe) => return Conn { pipe, buf: vec![], id: 0, events: vec![] },
                Err(e) if start.elapsed() > WAIT => panic!("no pipe {name}: {e}"),
                Err(_) => tokio::time::sleep(Duration::from_millis(50)).await,
            }
        }
    }
    async fn line(&mut self) -> Option<Value> {
        loop {
            if let Some(n) = self.buf.iter().position(|b| *b == b'\n') {
                let l: Vec<u8> = self.buf.drain(..=n).collect();
                return Some(serde_json::from_slice(&l).unwrap());
            }
            if self.pipe.read_buf(&mut self.buf).await.ok()? == 0 {
                return None;
            }
        }
    }
    async fn send(&mut self, method: &str, params: Value) -> u64 {
        self.id += 1;
        let l = json!({ "id": self.id, "method": method, "params": params }).to_string() + "\n";
        self.pipe.write_all(l.as_bytes()).await.unwrap();
        self.id
    }
    async fn try_call(&mut self, method: &str, params: Value) -> Result<Value, Value> {
        let id = self.send(method, params).await;
        loop {
            let v = timeout(Duration::from_secs(60), self.line()).await.unwrap_or_else(|_| panic!("no answer to {method}")).expect("pipe closed");
            if v["id"] == id {
                return if v.get("ok").is_some() { Ok(v["ok"].clone()) } else { Err(v["err"].clone()) };
            }
            self.events.push(v);
        }
    }
}

struct Pc {
    name: String,
    dir: PathBuf,
    port: u16,
    child: Option<Child>,
    c: Option<Conn>,
    /// Offset at the start, and the change while it runs.
    clock: i64,
    slow_scan: u64,
    give_up: u64,
    moved: i64,
    restart: bool,
    /// Jobs run in the real private Ubuntu.
    real: bool,
    _tmp: tempfile::TempDir,
}
impl Drop for Pc {
    fn drop(&mut self) {
        self.kill();
        if std::thread::panicking() {
            for e in std::fs::read_dir(self.dir.join("data/log")).into_iter().flatten().flatten() {
                eprintln!("--- log of {}\n{}", self.name, std::fs::read_to_string(e.path()).unwrap_or_default());
            }
        }
    }
}
impl Pc {
    async fn new(who: &str) -> Pc {
        Self::with(who, false).await
    }
    async fn with(who: &str, real: bool) -> Pc {
        let tmp = tempfile::tempdir().unwrap();
        let port = free_port();
        let mut p = Pc { name: format!("{who}-{}", rnd()), dir: tmp.path().to_path_buf(), port, child: None, c: None, clock: 0, slow_scan: 0, give_up: 600, moved: 0, restart: false, real, _tmp: tmp };
        p.host(json!({}));
        p.start().await;
        p.ok("set_profile", json!({ "person": who, "pc_name": format!("{who}-PC") })).await;
        p
    }
    /// Numbers of the PC as the program "measures" them.
    fn host(&self, metrics: Value) {
        let mut m = json!({ "cpu_pct": 5.0, "ram_used_mib": 2000, "disk_free_mb": 500_000, "on_battery": false, "cpu_c": 50.0, "gpu_pct": 7.0, "vram_used_mib": 1000 });
        m.as_object_mut().unwrap().extend(metrics.as_object().unwrap().clone());
        let v = json!({ "metrics": m, "facts": { "threads": 8, "cores": 4, "ram_mib": 16_000, "gpu_name": "Test card", "vram_mib": 8192 }, "hour": 12, "restart": self.restart, "clock": self.moved });
        // Replaced in one step, so the program never reads half a file.
        std::fs::write(self.dir.join("host.tmp"), v.to_string()).unwrap();
        std::fs::rename(self.dir.join("host.tmp"), self.dir.join("host.json")).unwrap();
    }
    async fn start(&mut self) {
        // Another build in the same target folder can replace the program (without `fake`) during a run.
        let exe = std::env::var("COREVOY_TEST_SERVICE").unwrap_or_else(|_| env!("CARGO_BIN_EXE_corevoy-service").into());
        let child = Command::new(exe)
            .args(["--instance", &self.name, "--no-discovery", "--bind", &format!("127.0.0.1:{}", self.port)])
            .args((!self.real).then_some("--fake-spaces"))
            .args(["--clock-offset", &self.clock.to_string(), "--slow-scan", &self.slow_scan.to_string(), "--give-up", &self.give_up.to_string()])
            .arg("--data-dir")
            .arg(self.dir.join("data"))
            .arg("--fake-host")
            .arg(self.dir.join("host.json"))
            .stdout(Stdio::null())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap();
        self.child = Some(child);
        self.c = Some(Conn::open(&self.name).await);
    }
    /// Hard end, like a crash or a power cut of the program.
    fn kill(&mut self) {
        self.c = None;
        if let Some(mut c) = self.child.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
    async fn call(&mut self, m: &str, p: Value) -> Result<Value, Value> {
        self.c.as_mut().unwrap().try_call(m, p).await
    }
    async fn ok(&mut self, m: &str, p: Value) -> Value {
        self.call(m, p).await.unwrap_or_else(|e| panic!("{} {m}: {e}", self.name))
    }
    async fn state(&mut self) -> Value {
        self.ok("get_state", json!({})).await
    }
    async fn until(&mut self, what: &str, f: impl Fn(&Value) -> bool) -> Value {
        self.until_in(WAIT, what, f).await
    }
    async fn until_in(&mut self, limit: Duration, what: &str, f: impl Fn(&Value) -> bool) -> Value {
        let start = Instant::now();
        loop {
            let s = self.state().await;
            if f(&s) {
                println!("{:5.1} s {}: {what}", start.elapsed().as_secs_f32(), self.name);
                return s;
            }
            if start.elapsed() > limit {
                panic!("{}: waited too long for: {what}\n{}", self.name, serde_json::to_string_pretty(&s).unwrap());
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }
    async fn id(&mut self) -> String {
        self.state().await["me"].as_str().unwrap().to_string()
    }
    async fn lend(&mut self, threads: u32, ram: u64) {
        let mut p = self.state().await["policy"].clone();
        let new = json!({ "enabled": true, "mode": "fixed", "reserve_ram_mib": 1000, "only_plugged_in": true, "stay_awake": false,
            "max": { "threads": threads, "ram_mib": ram, "vram_mib": 0, "disk_mib": 20000 } });
        p.as_object_mut().unwrap().extend(new.as_object().unwrap().clone());
        self.ok("set_policy", json!({ "policy": p })).await;
        self.until("sharing", |s| s["pcs"][0]["offer"]["sharing"] == true).await;
    }
    async fn policy(&mut self, change: Value) {
        let mut p = self.state().await["policy"].clone();
        p.as_object_mut().unwrap().extend(change.as_object().unwrap().clone());
        self.ok("set_policy", json!({ "policy": p })).await;
    }
    async fn borrow(&mut self) {
        let lend = self.state().await["lend"].clone();
        self.ok("set_roles", json!({ "borrow": true, "lend": lend })).await;
    }
    async fn group(&mut self) -> String {
        self.ok("create_group", json!({ "name": "Team", "personal": false })).await["id"].as_str().unwrap().to_string()
    }
    /// The spaces of others on the disk of this PC.
    fn spaces(&self) -> Vec<PathBuf> {
        std::fs::read_dir(self.dir.join("data/fake-spaces")).into_iter().flatten().flatten().map(|d| d.path()).collect()
    }
    async fn logged(&mut self, kind: &str, text: &str) {
        let start = Instant::now();
        while !self.ok("list_audit", json!({ "kind": kind, "before": null, "limit": 50 })).await.to_string().contains(text) {
            assert!(start.elapsed() < WAIT, "not in the log: {text}");
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }
    async fn space_gone(&mut self, why: &str) {
        self.logged("file", why).await;
        assert_eq!(self.spaces(), Vec::<PathBuf>::new());
    }
    fn project_dir(&self, name: &str) -> PathBuf {
        let d = self.dir.join("work").join(name);
        std::fs::create_dir_all(&d).unwrap();
        d
    }
    async fn project(&mut self, d: &Path) -> String {
        self.ok("add_project", json!({ "path": d })).await.as_str().unwrap().to_string()
    }
    async fn job(&mut self, project: Option<&str>, cmd: &str, more: Value) -> Result<String, Value> {
        let mut p = json!({ "name": "test job", "kind": "tests", "project": project, "argv": ["cmd", "/c", cmd], "interactive": false, "ports": [],
            "need": { "threads": 2, "ram_mib": 1000, "vram_mib": 0, "disk_mib": 100 } });
        p.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        Ok(self.call("start_job", p).await?.as_str().unwrap().to_string())
    }
    async fn until_job(&mut self, id: &str, what: &str, f: impl Fn(&Value) -> bool) -> Value {
        let s = self.until(what, |s| job(s, id).is_some_and(&f)).await;
        job(&s, id).unwrap().clone()
    }
    async fn done(&mut self, id: &str) -> Value {
        self.until_job(id, "job ended", ended).await
    }
    async fn online(&mut self, peer: &str) {
        self.until("other PC offers power", |s| pc(s, peer).is_some_and(|p| p["online"] == true && p["offer"]["sharing"] == true)).await;
    }
    /// The news that access was taken away needs a moment to arrive.
    async fn no_power_from(&mut self, peer: &str) {
        self.until("no power from there", |s| pc(s, peer).is_none_or(|p| p["online"] != true || p["offer"]["sharing"] != true)).await;
    }
    async fn log_ok(&mut self) {
        let c = self.ok("check_audit", json!({})).await;
        assert_eq!(c["ok"], true, "{c}");
        assert!(c["entries"].as_u64().unwrap() > 0);
    }
}
fn job<'a>(s: &'a Value, id: &str) -> Option<&'a Value> {
    s["jobs"].as_array().unwrap().iter().find(|j| j["spec"]["id"] == id)
}
fn pc<'a>(s: &'a Value, id: &str) -> Option<&'a Value> {
    s["pcs"].as_array().unwrap().iter().find(|j| j["peer"] == id)
}
fn st(j: &Value) -> &str {
    j["state"]["state"].as_str().unwrap()
}
fn ended(j: &Value) -> bool {
    matches!(st(j), "done" | "failed" | "stopped")
}
fn sleep_cmd(secs: u32) -> String {
    format!("ping -n {} 127.0.0.1 >nul", secs + 1)
}

/// `a` shows a link, `b` uses it, the words are the same, `a` approves.
async fn pair(a: &mut Pc, b: &mut Pc, invite: Value) {
    let link = invite["link"].as_str().unwrap().to_string();
    let view = b.ok("join", json!({ "code_or_link": link })).await;
    assert_eq!(view["mine_to_approve"], false);
    let s = a.until("a request to join", |s| s["pairs"].as_array().unwrap().iter().any(|p| p["state"] == "compare" && p["mine_to_approve"] == true)).await;
    let mine = s["pairs"].as_array().unwrap().iter().find(|p| p["state"] == "compare").unwrap().clone();
    assert_eq!(mine["words"], view["words"], "both sides show the same three words");
    assert_eq!(b.state().await["groups"].as_array().unwrap().len(), 0, "nothing before approval");
    // Only the inviter can approve.
    assert!(b.call("approve_pair", json!({ "pair": view["id"], "yes": true })).await.is_err());
    a.ok("approve_pair", json!({ "pair": mine["id"], "yes": true })).await;
    let id = view["id"].clone();
    b.until("approved", |s| s["pairs"].as_array().unwrap().iter().any(|p| p["id"] == id && p["state"] == "approved")).await;
}
/// Pressing "Invite" again: the late news about the first invite must not take the second one away.
#[tokio::test(flavor = "multi_thread")]
async fn a_second_invite_can_be_approved() {
    let (mut a, mut b) = tokio::join!(Pc::new("Ann"), Pc::new("Bob"));
    let g = a.group().await;
    a.ok("invite", json!({ "group": g })).await;
    let second = a.ok("invite", json!({ "group": g })).await;
    a.until("the second invite stays", |s| s["invite"]["code"] == second["code"]).await;
    pair(&mut a, &mut b, second).await;
}
/// A sharer (owner of the group) and a user in it.
async fn two() -> (Pc, Pc, String) {
    two_with(false).await
}
async fn two_with(real: bool) -> (Pc, Pc, String) {
    let (mut a, mut b) = tokio::join!(Pc::with("Ann", real), Pc::new("Bob"));
    a.lend(4, 4000).await;
    let g = a.group().await;
    let invite = a.ok("invite", json!({ "group": g })).await;
    pair(&mut a, &mut b, invite).await;
    b.borrow().await;
    let ida = a.id().await;
    b.online(&ida).await;
    b.ok("agree_pc", json!({ "peer": ida, "yes": true })).await;
    (a, b, g)
}

/// Before the first files go to a PC of someone else, the person must have said yes; also for the best PC and for waiting jobs.
#[tokio::test(flavor = "multi_thread")]
async fn files_go_only_where_the_person_agreed() {
    let (mut a, mut b, g) = two().await;
    let ida = a.id().await;
    b.ok("agree_pc", json!({ "peer": ida, "yes": false })).await;
    assert_eq!(pc(&b.state().await, &ida).unwrap()["agreed"], false);
    let d = b.project_dir("shop");
    std::fs::write(d.join("a.txt"), "secret").unwrap();
    let p = b.project(&d).await;
    for more in [json!({}), json!({ "sharer": ida }), json!({ "project": null, "tool": "claude", "kind": "agent" })] {
        let e = b.job(Some(&p), "echo x", more).await.unwrap_err().to_string();
        assert!(e.contains("not_allowed") && e.contains("can read what you send there"), "{e}");
    }
    assert_eq!(a.spaces(), Vec::<PathBuf>::new(), "nothing went there");
    // Without files nothing has to be asked.
    let id = b.job(None, "echo x", json!({})).await.unwrap();
    assert_eq!(st(&b.done(&id).await), "done");
    b.ok("agree_pc", json!({ "peer": ida, "yes": true })).await;
    b.logged("access", "can read what is sent there").await;
    // It stays after a restart.
    b.kill();
    b.start().await;
    b.online(&ida).await;
    let id = b.job(Some(&p), "type a.txt", json!({})).await.unwrap();
    assert_eq!(st(&b.done(&id).await), "done");
    // With a second PC: the job goes to the one that is all right, also if the other has more room.
    let mut c = Pc::new("Cid").await;
    c.lend(8, 8000).await;
    let invite = a.ok("invite", json!({ "group": g })).await;
    pair(&mut a, &mut c, invite).await;
    let idc = c.id().await;
    b.online(&idc).await;
    let id = b.job(Some(&p), "type a.txt", json!({})).await.unwrap();
    assert_eq!(b.done(&id).await["sharer"], json!(ida));
    a.ok("pause", json!({ "finish": false, "until": null })).await;
    b.no_power_from(&ida).await;
    let id = b.job(Some(&p), "type a.txt", json!({})).await.unwrap();
    b.until_job(&id, "it asks first", |j| j["state"]["reason"].as_str().is_some_and(|r| r.contains("Cid-PC"))).await;
    assert_eq!(c.spaces(), Vec::<PathBuf>::new());
    b.ok("agree_pc", json!({ "peer": idc, "yes": true })).await;
    let j = b.done(&id).await;
    assert_eq!((st(&j), &j["sharer"]), ("done", &json!(idc)), "the waiting job goes on by itself");
}

#[tokio::test(flavor = "multi_thread")]
async fn full_flow_files_env_conflict_rerun_versions() {
    let (mut a, mut b, _) = two().await;
    let d = b.project_dir("shop");
    std::fs::write(d.join("in.txt"), "one\n").unwrap();
    std::fs::write(d.join("both.txt"), "base\n").unwrap();
    std::fs::write(d.join(".env"), "SECRET=1").unwrap();
    let p = b.project(&d).await;
    let id = b.job(Some(&p), "copy in.txt out.txt >nul & dir /b /a & echo hello& exit 3", json!({})).await.unwrap();
    let j = b.done(&id).await;
    assert_eq!(j["state"]["exit_code"], 3, "{j}");
    assert_eq!(std::fs::read_to_string(d.join("out.txt")).unwrap(), "one\n");
    assert_eq!(j["changed_files"], 1);
    let out = b.ok("job_output", json!({ "job": id })).await;
    let out = out.as_str().unwrap();
    assert!(out.contains("hello") && out.contains("in.txt"), "{out}");
    assert!(!out.contains(".env"), "the .env file must not be sent: {out}");
    let ch = b.ok("list_changes", json!({ "job": id })).await;
    assert_eq!((&ch[0]["path"], &ch[0]["kind"]), (&json!("out.txt"), &json!("added")));

    // Only after the user allowed it for this project.
    b.ok("set_project", json!({ "project": p, "tool": "claude", "test_command": "", "copy_env": true })).await;
    let id = b.ok("rerun_job", json!({ "job": id })).await.as_str().unwrap().to_string();
    b.done(&id).await;
    assert!(b.ok("job_output", json!({ "job": id })).await.as_str().unwrap().contains(".env"));

    // The same file changed on both sides.
    let id = b.job(Some(&p), &format!("{} & echo theirs>both.txt", sleep_cmd(3)), json!({})).await.unwrap();
    b.until_job(&id, "running", |j| st(j) == "running").await;
    std::fs::write(d.join("both.txt"), "mine\n").unwrap();
    b.done(&id).await;
    assert_eq!(std::fs::read_to_string(d.join("both.txt")).unwrap(), "mine\n", "my file is never overwritten");
    let c = b.ok("list_conflicts", json!({})).await;
    assert_eq!((c[0]["path"].as_str(), c[0]["mine"].as_str()), (Some("both.txt"), Some("mine\n")));
    b.ok("resolve_conflict", json!({ "conflict": c[0]["id"], "choice": "theirs" })).await;
    assert!(std::fs::read_to_string(d.join("both.txt")).unwrap().starts_with("theirs"));
    assert_eq!(b.state().await["conflicts"], 0);
    let v = b.ok("list_versions", json!({ "project": p })).await;
    let old = v.as_array().unwrap().iter().find(|v| v["path"] == "both.txt").unwrap();
    b.ok("restore_version", json!({ "version": old["id"] })).await;
    assert_eq!(std::fs::read_to_string(d.join("both.txt")).unwrap(), "mine\n");

    // Programs that come back wait for a yes.
    let id = b.job(Some(&p), "echo echo hi>evil.bat", json!({})).await.unwrap();
    let j = b.done(&id).await;
    assert!(!d.join("evil.bat").exists());
    assert_eq!(j["review_files"], 1);
    b.ok("review_file", json!({ "job": id, "path": "evil.bat", "accept": true })).await;
    assert!(d.join("evil.bat").exists());
    assert_eq!(b.state().await["alerts"].as_array().unwrap().iter().filter(|a| a["kind"] == "review_files").count(), 0);

    // The owner sees that Bob used the PC, but not the name of the work.
    let s = a.state().await;
    let theirs: Vec<&Value> = s["jobs"].as_array().unwrap().iter().collect();
    assert!(!theirs.is_empty() && theirs.iter().all(|j| j["spec"]["name"] == "" && j["spec"]["argv"] == json!([]) && j["user_name"] == "Bob"), "{s}");
    let log = a.ok("list_audit", json!({ "kind": null, "before": null, "limit": 200 })).await.to_string();
    for private in ["test job", "in.txt", "shop", "SECRET", "copy"] {
        assert!(!log.contains(private), "{private} is in the log of the owner");
    }
    a.log_ok().await;
    b.log_ok().await;
}

/// Empty folders are not in the list of files, but a job may start in one.
#[tokio::test(flavor = "multi_thread")]
async fn job_in_a_folder_without_files() {
    let (_a, mut b, _) = two().await;
    let d = b.project_dir("empty");
    std::fs::write(d.join("in.txt"), "one").unwrap();
    std::fs::create_dir_all(d.join("sub/deep")).unwrap();
    let p = b.project(&d).await;
    let id = b.job(Some(&p), "echo made>here.txt", json!({ "cwd": "sub/deep" })).await.unwrap();
    let j = b.done(&id).await;
    assert_eq!(st(&j), "done", "{j}");
    assert_eq!(std::fs::read_to_string(d.join("sub/deep/here.txt")).unwrap().trim(), "made");
    // Never outside of the project, not even as a request.
    for cwd in ["../out", "sub/../../out", "C:/Windows"] {
        assert!(b.job(Some(&p), "echo x", json!({ "cwd": cwd })).await.is_err(), "{cwd} was taken");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn queue_when_full_and_start_by_itself() {
    let (mut a, mut b, _) = two().await;
    let one = b.job(None, &sleep_cmd(10), json!({ "need": { "threads": 3, "ram_mib": 1000, "vram_mib": 0, "disk_mib": 0 } })).await.unwrap();
    b.until_job(&one, "running", |j| st(j) == "running").await;
    let two = b.job(None, "echo second", json!({})).await.unwrap();
    let j = b.until_job(&two, "waiting for room", |j| j["state"]["reason"].as_str().is_some_and(|r| r.starts_with("All PCs are busy"))).await;
    assert_eq!(j["sharer"], Value::Null);
    // Somebody who waits at a command line gets a no after a moment.
    let e = b.job(None, "echo x", json!({ "with_client": true })).await.unwrap_err();
    assert_eq!(e["code"], "no_room", "{e}");
    assert_eq!(st(&b.done(&two).await), "done");
    assert_eq!(st(&b.done(&one).await), "done");
    a.until("nothing booked", |s| s["pcs"][0]["offer"]["free"]["threads"] == 4).await;
}

/// A PC whose spaces do not start is not "busy": the reason is shown, and the job ends.
#[tokio::test(flavor = "multi_thread")]
async fn a_space_that_does_not_start_says_why() {
    let (a, mut b, _) = two().await;
    let stop = a.dir.join("data/fake-spaces/no-start");
    std::fs::create_dir_all(stop.parent().unwrap()).unwrap();
    std::fs::write(&stop, "").unwrap();
    let id = b.job(None, "echo x", json!({})).await.unwrap();
    b.until_job(&id, "shows the reason", |j| st(j) == "waiting" && j["state"]["reason"].as_str().is_some_and(|r| r.ends_with("The space could not be started: pasta failed"))).await;
    let j = b.done(&id).await;
    assert_eq!(st(&j), "failed", "{j}");
    assert!(j["state"]["message"].as_str().unwrap().contains("pasta failed"), "{j}");
    // Repaired: the next job runs.
    std::fs::remove_file(&stop).unwrap();
    let id = b.job(None, "echo x", json!({})).await.unwrap();
    assert_eq!(st(&b.done(&id).await), "done");
}

/// `why_not` beside `sharing` is a note. It must not make the only PC useless.
/// Each of these jobs needs all the power, so the one before must be out of the way at once.
#[tokio::test(flavor = "multi_thread")]
async fn quick_jobs_one_after_another_find_room() {
    let (_a, mut b, _) = two().await;
    for i in 0..32 {
        let more = json!({ "need": { "threads": 4, "ram_mib": 1000, "vram_mib": 0, "disk_mib": 0 }, "with_client": true });
        let id = b.job(None, "echo x", more).await.unwrap_or_else(|e| panic!("job {i}: {e}"));
        let j = b.done(&id).await;
        assert_eq!(st(&j), "done", "job {i}: {j}");
    }
}

/// The same with the real command line, without a size, on a PC that lends less than the usual one.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs voy.exe: its path in COREVOY_TEST_VOY"]
async fn thirty_voy_runs_in_a_row() {
    let voy = std::env::var("COREVOY_TEST_VOY").unwrap();
    let (mut a, mut b, _) = two().await;
    a.lend(1, 1500).await;
    let ida = a.id().await;
    b.until("less lent", |s| pc(s, &ida).is_some_and(|p| p["offer"]["limit"]["threads"] == 1)).await;
    let start = Instant::now();
    for i in 0..30 {
        let cmd = format!("echo run{i}& exit {}", i % 3);
        let mut c = tokio::process::Command::new(&voy);
        c.args(["--instance", &b.name, "run", "--no-project", "--", "cmd", "/c", &cmd]);
        let o = tokio::time::timeout(WAIT, c.output()).await.unwrap().unwrap();
        let (out, err) = (String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
        assert_eq!(o.status.code(), Some(i % 3), "run {i}: {out}{err}");
        assert!(out.contains(&format!("run{i}")), "run {i}: {out}{err}");
    }
    println!("30 runs of voy answered in {:?}", start.elapsed());
    let s = b.state().await;
    let n = s["jobs"].as_array().unwrap().iter().filter(|j| j["sharer"] == json!(ida) && ended(j)).count();
    assert_eq!(n, 30, "all of them ran on the other PC");
}

#[tokio::test(flavor = "multi_thread")]
async fn pc_that_wants_to_restart_still_takes_work() {
    let (mut a, mut b, _) = two().await;
    a.kill();
    a.restart = true;
    a.host(json!({}));
    a.start().await;
    let ida = a.id().await;
    b.until("the note", |s| pc(s, &ida).is_some_and(|p| p["offer"]["sharing"] == true && p["offer"]["why_not"].is_string())).await;
    let id = b.job(None, "echo x", json!({})).await.unwrap();
    assert_eq!(st(&b.done(&id).await), "done");
}

/// The clock of the sharer (who owns the group) and of the user jump while a job runs.
#[tokio::test(flavor = "multi_thread")]
async fn clock_jumps_while_running() {
    let (mut a, mut b, g) = two().await;
    let idb = b.id().await;
    let long = b.job(None, &sleep_cmd(25), json!({ "need": { "threads": 1, "ram_mib": 500, "vram_mib": 0, "disk_mib": 100 } })).await.unwrap();
    b.until_job(&long, "running", |j| st(j) == "running").await;
    // Two days forward is more than a permission lasts, five hours back is what a restart did here.
    for (who, by) in [(0, 2 * 86_400), (0, -18_000), (0, 0), (1, 2 * 86_400), (1, -18_000), (1, 0)] {
        let p = if who == 0 { &mut a } else { &mut b };
        p.moved = by;
        p.host(json!({}));
        let start = Instant::now();
        let q = json!({ "kind": "problem", "before": null, "limit": 50 });
        let told = |v: &Value| v.to_string().matches("The clock of this PC was moved").count();
        let want = match by {
            0 => 3,
            -18_000 => 2,
            _ => 1,
        };
        while told(&p.ok("list_audit", q.clone()).await) < want {
            assert!(start.elapsed() < WAIT, "the jump by {by} was not noticed");
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let id = b.job(None, "echo x", json!({ "need": { "threads": 1, "ram_mib": 500, "vram_mib": 0, "disk_mib": 100 } })).await.unwrap();
        assert_eq!(st(&b.done(&id).await), "done", "new job after {who} moved by {by}");
        assert_ne!(st(job(&b.state().await, &long).unwrap()), "stopped", "after {who} moved by {by}");
    }
    assert_eq!(st(&b.done(&long).await), "done");
    a.until("nothing stays booked", |s| s["pcs"][0]["offer"]["free"] == s["pcs"][0]["offer"]["limit"]).await;
    // With the clock set back to before the member joined, the owner can still put him out.
    a.moved = -18_000;
    a.host(json!({}));
    let start = Instant::now();
    let q = json!({ "kind": "problem", "before": null, "limit": 50 });
    while a.ok("list_audit", q.clone()).await.to_string().matches("The clock of this PC was moved").count() < 4 {
        assert!(start.elapsed() < WAIT, "the last jump was not noticed");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    a.ok("remove_member", json!({ "group": g, "peer": idb })).await;
    b.no_power_from(&a.id().await).await;
    let e = b.job(None, "echo x", json!({ "with_client": true })).await;
    assert!(e.is_err(), "{e:?}");
    a.log_ok().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn different_clocks_get_a_clear_message() {
    let (mut a, mut b, g) = two().await;
    let (ida, idb) = (a.id().await, b.id().await);
    b.kill();
    b.clock = -18_000;
    b.start().await;
    let says = |s: &Value, id: &str, what: &str| pc(s, id).is_some_and(|p| p["offer"]["why_not"].as_str().is_some_and(|w| w.contains(what)));
    b.until("message at the user", |s| says(s, &ida, "is 5 hours ahead of the clock of this PC. Set the right time")).await;
    a.until("message at the sharer", |s| says(s, &idb, "is 5 hours behind the clock of this PC")).await;
    a.until("a clear alert", |s| s["alerts"].as_array().unwrap().iter().any(|x| x["kind"] == "clock_wrong" && x["peer"] == idb.as_str() && x["secs"].as_i64().unwrap() < -17_000)).await;
    // The permission of before is still good, so work goes on.
    let id = b.job(None, "echo x", json!({})).await.unwrap();
    assert_eq!(st(&b.done(&id).await), "done");
    // Somebody new with a wrong clock learns why he cannot join.
    let mut c = Pc::new("Cid").await;
    c.kill();
    c.clock = -18_000;
    c.start().await;
    let invite = a.ok("invite", json!({ "group": g })).await;
    c.ok("join", json!({ "code_or_link": invite["link"] })).await;
    let s = a.until("a request", |s| s["pairs"].as_array().unwrap().iter().any(|p| p["state"] == "compare")).await;
    let p = s["pairs"].as_array().unwrap().iter().find(|p| p["state"] == "compare").unwrap().clone();
    a.ok("approve_pair", json!({ "pair": p["id"], "yes": true })).await;
    c.until("the reason", |s| s["pairs"].to_string().contains("5 hours ahead")).await;
    // The clock is corrected while the program runs: the message goes away.
    b.moved = 18_000;
    b.host(json!({}));
    b.until("no message", |s| pc(s, &ida).is_some_and(|p| p["online"] == true && p["offer"]["why_not"].is_null())).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn two_users_never_pass_the_limit() {
    let (mut a, mut b, g) = two().await;
    let mut c = Pc::new("Cid").await;
    let invite = a.ok("invite", json!({ "group": g })).await;
    pair(&mut a, &mut c, invite).await;
    c.borrow().await;
    let ida = a.id().await;
    c.online(&ida).await;
    let mut ids = vec![];
    for _ in 0..4 {
        let need = json!({ "need": { "threads": 1, "ram_mib": 1500, "vram_mib": 0, "disk_mib": 0 } });
        let cmd = sleep_cmd(2);
        let (x, y) = tokio::join!(b.job(None, &cmd, need.clone()), c.job(None, &cmd, need.clone()));
        ids.push((x.unwrap(), y.unwrap()));
    }
    // 4000 MiB: at most two of the eight at the same moment.
    let start = Instant::now();
    let mut most = 0;
    loop {
        let s = a.state().await;
        let jobs = s["pcs"][0]["jobs"].as_array().unwrap();
        let ram: u64 = jobs.iter().map(|j| j["power"]["ram_mib"].as_u64().unwrap()).sum();
        assert!(ram <= 4000, "{ram} MiB promised of 4000");
        most = most.max(jobs.len());
        let (sb, sc) = (b.state().await, c.state().await);
        if ids.iter().all(|(x, y)| ended(job(&sb, x).unwrap()) && ended(job(&sc, y).unwrap())) {
            assert!(ids.iter().all(|(x, y)| st(job(&sb, x).unwrap()) == "done" && st(job(&sc, y).unwrap()) == "done"));
            break;
        }
        // Others are shown with their person, but without the name of the work.
        for j in pc(&sb, &ida).unwrap()["jobs"].as_array().unwrap() {
            assert_eq!(j["name"] == "", j["person"] != "Bob", "{j}");
        }
        assert!(start.elapsed() < Duration::from_secs(90));
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
    assert_eq!(most, 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn pass_for_a_guest() {
    // Ann lends, Bob is a member, Eve is a guest of Bob.
    let (mut a, mut b, g) = two().await;
    let mut e = Pc::new("Eve").await;
    let ida = a.id().await;
    let limit = json!({ "threads": 2, "ram_mib": 1500, "vram_mib": 0, "disk_mib": 1000 });
    let expires = ps_daemon::state::unix_now() + 3600;
    let invite = b.ok("create_pass", json!({ "group": g, "sharer": ida, "limit": limit, "expires": expires })).await;
    pair(&mut b, &mut e, invite).await;
    e.borrow().await;
    e.online(&ida).await;
    let s = e.state().await;
    assert_eq!(pc(&s, &ida).unwrap()["offer"]["limit"]["threads"], 2, "a guest sees only his part");
    assert_eq!(s["groups"], json!([]));

    // It works while the giver is off, and it is shown at the giver's name.
    b.kill();
    let id = e.job(None, &sleep_cmd(12), json!({})).await.unwrap();
    e.until_job(&id, "running", |j| st(j) == "running").await;
    let s = a.until("job of the guest", |s| s["jobs"].as_array().unwrap().iter().any(|j| st(j) == "running")).await;
    assert_eq!(s["jobs"][0]["user_name"], "Eve (pass from Bob)");
    assert_eq!(s["passes"][0]["used"]["threads"], 2);
    // More than the pass allows does not start.
    let more = e.job(None, "echo x", json!({ "need": { "threads": 1, "ram_mib": 600, "vram_mib": 0, "disk_mib": 0 }, "with_client": true })).await;
    assert_eq!(more.unwrap_err()["code"], "no_room");
    assert_eq!(st(&e.done(&id).await), "done");

    // The giver is removed: the pass ends with him.
    let id = e.job(None, &sleep_cmd(60), json!({})).await.unwrap();
    e.until_job(&id, "running", |j| st(j) == "running").await;
    let bob = a.state().await["groups"][0]["members"].as_array().unwrap().iter().find(|m| m["person"] == "Bob").unwrap()["peer"].clone();
    a.ok("remove_member", json!({ "group": g, "peer": bob })).await;
    let j = e.done(&id).await;
    assert_ne!(st(&j), "done");
    a.until("power is free again", |s| s["pcs"][0]["jobs"] == json!([]) && s["pcs"][0]["offer"]["free"]["threads"] == 4).await;
    e.no_power_from(&ida).await;
    assert!(e.job(None, "echo x", json!({ "with_client": true })).await.is_err());
}

#[tokio::test(flavor = "multi_thread")]
async fn cancelled_pass_ends_at_once() {
    let (mut a, mut b, g) = two().await;
    let mut e = Pc::new("Eve").await;
    let ida = a.id().await;
    let limit = json!({ "threads": 2, "ram_mib": 1500, "vram_mib": 0, "disk_mib": 1000 });
    let invite = b.ok("create_pass", json!({ "group": g, "sharer": ida, "limit": limit, "expires": ps_daemon::state::unix_now() + 3600 })).await;
    pair(&mut b, &mut e, invite).await;
    e.borrow().await;
    e.online(&ida).await;
    let id = e.job(None, &sleep_cmd(60), json!({})).await.unwrap();
    e.until_job(&id, "running", |j| st(j) == "running").await;
    let pass = b.state().await["passes"][0]["pass"]["id"].clone();
    b.ok("cancel_pass", json!({ "pass": pass })).await;
    let start = Instant::now();
    a.until("job of the guest stopped", |s| s["pcs"][0]["jobs"] == json!([])).await;
    // Long before the program would end. A PC that builds at the same time needs some seconds.
    assert!(start.elapsed() < Duration::from_secs(20), "{:?}", start.elapsed());
    assert_ne!(st(&e.done(&id).await), "done");
}

#[tokio::test(flavor = "multi_thread")]
async fn member_removed_during_a_job_and_restored() {
    let (mut a, mut b, g) = two().await;
    let idb = b.id().await;
    let id = b.job(None, &sleep_cmd(60), json!({})).await.unwrap();
    b.until_job(&id, "running", |j| st(j) == "running").await;
    a.ok("remove_member", json!({ "group": g, "peer": idb })).await;
    let start = Instant::now();
    a.until("job stopped", |s| s["pcs"][0]["jobs"] == json!([])).await;
    assert!(start.elapsed() < Duration::from_secs(20), "{:?}", start.elapsed());
    assert_ne!(st(&b.done(&id).await), "done");
    b.no_power_from(&a.id().await).await;
    assert!(b.job(None, "echo x", json!({ "with_client": true })).await.is_err());
    a.space_gone("This PC has no access any more").await;
    // His own window knows it too: the group is gone there.
    b.until("told", |s| s["groups"] == json!([]) && s["pcs"].as_array().unwrap().len() == 1).await;
    // He can come back, with a new and empty space.
    a.ok("restore_member", json!({ "group": g, "peer": idb })).await;
    b.until("back", |s| s["groups"].as_array().unwrap().len() == 1).await;
    let ida = a.id().await;
    b.online(&ida).await;
    // Who comes back is asked again before files go there.
    assert_eq!(pc(&b.state().await, &ida).unwrap()["agreed"], false);
    let id = b.job(None, "echo back", json!({})).await.unwrap();
    assert_eq!(st(&b.done(&id).await), "done");
    // The new space is not taken for the old one, also not after a restart.
    a.kill();
    a.start().await;
    b.online(&ida).await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(a.spaces().len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn who_was_off_learns_later_that_he_was_removed() {
    let (mut a, mut b, g) = two().await;
    let idb = b.id().await;
    b.kill();
    a.ok("remove_member", json!({ "group": g, "peer": idb })).await;
    b.start().await;
    b.until("told", |s| s["groups"] == json!([])).await;
    assert!(b.job(None, "echo x", json!({ "with_client": true })).await.is_err());
    // A new invite lets him in again as well.
    let invite = a.ok("invite", json!({ "group": g })).await;
    pair(&mut a, &mut b, invite).await;
    b.online(&a.id().await).await;
}

/// Files of the removed go at once, also when sharing was off and the PC was restarted meanwhile.
#[tokio::test(flavor = "multi_thread")]
async fn space_of_a_removed_member_goes_at_once() {
    let (mut a, mut b, g) = two().await;
    let d = b.project_dir("p");
    std::fs::write(d.join("a.txt"), "x").unwrap();
    let p = b.project(&d).await;
    let id = b.job(Some(&p), "echo x", json!({})).await.unwrap();
    b.done(&id).await;
    assert_eq!(a.spaces().len(), 1);
    let idb = b.id().await;
    a.ok("pause", json!({ "finish": false, "until": null })).await;
    a.ok("remove_member", json!({ "group": g, "peer": idb })).await;
    a.kill();
    a.start().await;
    a.space_gone("This PC has no access any more").await;
    a.log_ok().await;
}

/// The numbers of "This week": each PC counts for itself, once for each job, and they stay after a restart.
#[tokio::test(flavor = "multi_thread")]
async fn both_pcs_count_the_week() {
    let (mut a, mut b, _) = two().await;
    let (ida, idb) = (a.id().await, b.id().await);
    let id = b.job(None, "echo x", json!({})).await.unwrap();
    assert_eq!(st(&b.done(&id).await), "done");
    let id = b.job(None, "exit 3", json!({})).await.unwrap();
    assert_eq!(st(&b.done(&id).await), "done");
    let is = |s: &Value, peer: &str, gave: bool| {
        let w = s["week"].as_array().unwrap();
        w.len() == 1 && w[0]["peer"] == peer && w[0]["gave"] == gave && w[0]["done"] == 1 && w[0]["failed"] == 1
    };
    b.until("the week of the user", |s| is(s, &ida, false)).await;
    a.until("the week of the giver", |s| is(s, &idb, true)).await;
    a.kill();
    a.start().await;
    a.until("the week after a restart", |s| is(s, &idb, true)).await;
}

/// A pass that only ran out keeps the files a day: a wrong clock alone must not delete them.
#[tokio::test(flavor = "multi_thread")]
async fn space_of_a_guest_goes_after_the_pass() {
    let (mut a, mut b, g) = two().await;
    let mut e = Pc::new("Eve").await;
    let ida = a.id().await;
    let limit = json!({ "threads": 2, "ram_mib": 1500, "vram_mib": 0, "disk_mib": 1000 });
    let invite = b.ok("create_pass", json!({ "group": g, "sharer": ida, "limit": limit, "expires": ps_daemon::state::unix_now() + 3600 })).await;
    pair(&mut b, &mut e, invite).await;
    e.borrow().await;
    e.online(&ida).await;
    let id = e.job(None, "echo x", json!({})).await.unwrap();
    assert_eq!(st(&e.done(&id).await), "done");
    e.kill();
    a.kill();
    a.clock = 7_200;
    a.start().await;
    a.logged("access", "the private space after a day").await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(a.spaces().len(), 1, "not yet");
    a.kill();
    a.clock = 86_400 + 7_200;
    a.start().await;
    a.space_gone("The guest pass ended a day ago").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn space_without_use_goes_after_30_days() {
    let (mut a, mut b, _) = two().await;
    let id = b.job(None, "echo x", json!({})).await.unwrap();
    b.done(&id).await;
    b.kill();
    a.kill();
    a.clock = 29 * 86_400;
    a.start().await;
    tokio::time::sleep(Duration::from_secs(4)).await;
    assert_eq!(a.spaces().len(), 1, "not yet");
    a.kill();
    a.clock = 31 * 86_400;
    a.start().await;
    a.space_gone("Not used for 30 days").await;
}

/// A space that our books do not know (cut off, or our data was deleted) does not stay.
#[tokio::test(flavor = "multi_thread")]
async fn unknown_space_goes_at_the_next_start() {
    let (mut a, mut b, _) = two().await;
    let id = b.job(None, "echo x", json!({})).await.unwrap();
    b.done(&id).await;
    let known = a.spaces();
    a.kill();
    let old = known[0].with_file_name(hex::encode(&blake3::hash(&[0xab; 32]).as_bytes()[..6]));
    std::fs::create_dir_all(old.join("home/projects")).unwrap();
    std::fs::write(old.join("peer"), "ab".repeat(32)).unwrap();
    assert_eq!(a.spaces().len(), 2);
    a.start().await;
    a.logged("file", "Leftover space deleted").await;
    assert_eq!(a.spaces(), known);
    let ida = a.id().await;
    b.online(&ida).await;
    let id = b.job(None, "echo again", json!({})).await.unwrap();
    assert_eq!(st(&b.done(&id).await), "done");
}

#[tokio::test(flavor = "multi_thread")]
async fn sharer_killed_during_a_job() {
    let (mut a, mut b, _) = two().await;
    let d = b.project_dir("p");
    std::fs::write(d.join("a.txt"), "x").unwrap();
    let p = b.project(&d).await;
    let id = b.job(Some(&p), &format!("echo part>made.txt & {}", sleep_cmd(60)), json!({})).await.unwrap();
    b.until_job(&id, "running", |j| st(j) == "running").await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    a.kill();
    b.until("reconnecting", |s| s["alerts"].as_array().unwrap().iter().any(|a| a["kind"] == "reconnecting")).await;
    a.start().await;
    // The fake loses its programs with the process, like a restarted PC.
    let j = b.done(&id).await;
    assert_eq!(st(&j), "stopped", "{j}");
    a.until("no reservation is left", |s| s["pcs"][0]["offer"]["free"] == s["pcs"][0]["offer"]["limit"] && s["pcs"][0]["jobs"] == json!([])).await;
    let ida = a.id().await;
    b.online(&ida).await;
    let id = b.job(Some(&p), "echo again", json!({})).await.unwrap();
    assert_eq!(st(&b.done(&id).await), "done");
    a.log_ok().await;
}
/// The web app that a job starts there opens here as localhost, only while the job runs.
#[tokio::test(flavor = "multi_thread")]
async fn a_web_app_there_opens_here() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let (_a, mut b, _) = two().await;
    // Stands for the program in the space: it answers each visitor.
    let app = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let there = app.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut c, _)) = app.accept().await {
            let mut b = [0; 4];
            let _ = c.read_exact(&mut b).await;
            let _ = c.write_all(b"hello").await;
        }
    });
    let id = b.job(None, &sleep_cmd(60), json!({ "ports": [there] })).await.unwrap();
    let j = b.until_job(&id, "an address", |j| j["local_ports"].as_array().is_some_and(|p| !p.is_empty())).await;
    let here = j["local_ports"][0][0].as_u64().unwrap() as u16;
    assert!(j["local_ports"][0][1] == there && here != there, "{j}");
    let visit = || async move {
        let mut c = tokio::net::TcpStream::connect(("127.0.0.1", here)).await?;
        c.write_all(b"ping").await?;
        let mut t = String::new();
        c.read_to_string(&mut t).await?;
        Ok::<_, std::io::Error>(t)
    };
    assert_eq!(timeout(Duration::from_secs(20), visit()).await.unwrap().unwrap(), "hello");
    b.ok("stop_job", json!({ "job": id })).await;
    let j = b.done(&id).await;
    assert_eq!(j["local_ports"], json!([]), "{j}");
    assert!(timeout(Duration::from_secs(20), visit()).await.unwrap().is_err(), "closed with the job");
}

/// The PC with an AI agent is restarted: the agent ends there, and one click opens its conversation again on that PC.
#[tokio::test(flavor = "multi_thread")]
async fn an_agent_goes_on_after_a_restart() {
    let (mut a, mut b, _) = two().await;
    let d = b.dir.join("talk");
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(d.join("in.txt"), "x").unwrap();
    let p = b.project(&d).await;
    let ida = a.id().await;
    let id = b.job(Some(&p), &sleep_cmd(60), json!({ "tool": "claude", "interactive": true, "kind": "agent" })).await.unwrap();
    b.until_job(&id, "running", |j| st(j) == "running").await;
    // Not while it runs.
    assert!(b.call("continue_job", json!({ "job": id })).await.is_err());
    a.kill();
    a.start().await;
    let j = b.done(&id).await;
    assert_eq!(st(&j), "stopped", "{j}");
    // That PC is off from here on: these commands would start a real agent on the PC of this test.
    a.kill();
    b.until("off", |s| pc(s, &ida).is_some_and(|p| p["online"] == false)).await;
    let new = b.ok("continue_job", json!({ "job": id })).await.as_str().unwrap().to_string();
    let j = b.until_job(&new, "waits for that PC", |j| st(j) == "waiting").await;
    assert_eq!(j["spec"]["argv"], json!(["claude", "--continue"]), "{j}");
    b.ok("stop_job", json!({ "job": new })).await;
    b.done(&new).await;
    // "Start new" begins without the old conversation.
    let again = b.ok("rerun_job", json!({ "job": new })).await.as_str().unwrap().to_string();
    let j = b.until_job(&again, "waits", |j| st(j) == "waiting").await;
    assert_eq!(j["spec"]["argv"], json!(["claude"]), "{j}");
    b.ok("stop_job", json!({ "job": again })).await;
    // It never ran there, so there is no conversation.
    b.done(&again).await;
    assert!(b.call("continue_job", json!({ "job": again })).await.is_err());
}

#[tokio::test(flavor = "multi_thread")]
async fn user_killed_during_a_job_and_restarted() {
    let (_a, mut b, _) = two().await;
    let d = b.project_dir("p");
    std::fs::write(d.join("a.txt"), "x").unwrap();
    let p = b.project(&d).await;
    // One job ends while the user's program is off, one goes on.
    let short = b.job(Some(&p), &format!("echo first& {} & echo made>made.txt& echo last", sleep_cmd(3)), json!({})).await.unwrap();
    let long = b.job(None, &format!("echo one& {} & echo two", sleep_cmd(9)), json!({})).await.unwrap();
    for id in [&short, &long] {
        b.until_job(id, "running", |j| st(j) == "running").await;
    }
    tokio::time::sleep(Duration::from_millis(700)).await;
    b.kill();
    tokio::time::sleep(Duration::from_secs(4)).await;
    assert!(!d.join("made.txt").exists());
    b.start().await;
    assert_eq!(st(&b.done(&short).await), "done");
    assert_eq!(std::fs::read_to_string(d.join("made.txt")).unwrap().trim(), "made");
    assert_eq!(st(&b.done(&long).await), "done");
    for (id, words) in [(&short, ["first", "last"]), (&long, ["one", "two"])] {
        let out = b.ok("job_output", json!({ "job": id })).await;
        let out = out.as_str().unwrap();
        assert!(words.iter().all(|w| out.matches(w).count() == 1), "each line once: {out:?}");
    }
    b.log_ok().await;
}

/// Stops a program without ending it, or lets it go on. For the other PC it is like a line that is cut.
fn freeze(pid: u32, on: bool) {
    #[cfg(windows)]
    let s = {
        let f = if on { "NtSuspendProcess" } else { "NtResumeProcess" };
        let c = format!("$t = Add-Type -Name N -Namespace F -PassThru -MemberDefinition '[DllImport(\"ntdll.dll\")] public static extern int {f}(System.IntPtr h);'; exit $t::{f}((Get-Process -Id {pid}).Handle)");
        std::process::Command::new("powershell").args(["-NoProfile", "-Command", &c]).status()
    };
    #[cfg(not(windows))]
    let s = std::process::Command::new("kill").args([if on { "-STOP" } else { "-CONT" }, &pid.to_string()]).status();
    assert!(s.unwrap().success());
}

/// The job writes its last lines and ends while the line is cut. Nothing of its output may be missing.
#[tokio::test(flavor = "multi_thread")]
async fn output_written_during_a_cut_comes_later() {
    let (_a, mut b, _) = two().await;
    let d = b.project_dir("p");
    std::fs::write(d.join("a.txt"), "x").unwrap();
    let p = b.project(&d).await;
    let id = b.job(Some(&p), &format!("echo first& {} & echo made>made.txt& echo last", sleep_cmd(8)), json!({})).await.unwrap();
    b.until_job(&id, "running", |j| st(j) == "running").await;
    tokio::time::sleep(Duration::from_millis(700)).await;
    let pid = b.child.as_ref().unwrap().id();
    freeze(pid, true);
    // Longer than the connection lives without an answer.
    tokio::time::sleep(Duration::from_secs(35)).await;
    freeze(pid, false);
    assert_eq!(st(&b.done(&id).await), "done");
    let out = b.ok("job_output", json!({ "job": id })).await;
    let out = out.as_str().unwrap();
    assert!(["first", "last"].iter().all(|w| out.matches(w).count() == 1), "each line once: {out:?}");
    assert_eq!(std::fs::read_to_string(d.join("made.txt")).unwrap().trim(), "made");
}

/// A command line decides with `start_sent` if it may run the command here instead.
#[tokio::test(flavor = "multi_thread")]
async fn start_sent_is_true_before_anything_can_run_and_stays() {
    let (mut a, mut b, _) = two().await;
    let d = b.project_dir("p");
    std::fs::write(d.join("a.txt"), "x").unwrap();
    let p = b.project(&d).await;
    // The sharer decides about the exit code: with 97 and 127 the files are here all the same.
    for code in [97, 127] {
        let id = b.job(Some(&p), &format!("echo made>made{code}.txt& exit {code}"), json!({ "with_client": true })).await.unwrap();
        let j = b.done(&id).await;
        assert!(d.join(format!("made{code}.txt")).exists());
        assert_eq!(j["start_sent"], true, "{j}");
    }
    // Seen running, then our program is killed: still true when it is back, also at the end.
    let id = b.job(Some(&p), &sleep_cmd(60), json!({})).await.unwrap();
    b.until_job(&id, "running", |j| st(j) == "running").await;
    b.kill();
    b.start().await;
    assert_eq!(job(&b.state().await, &id).unwrap()["start_sent"], true);
    b.ok("stop_job", json!({ "job": id })).await;
    assert_eq!(b.done(&id).await["start_sent"], true);
    // Nothing was asked for: false, also after a restart.
    let id = b.job(None, "echo x", json!({ "need": { "threads": 64, "ram_mib": 1, "vram_mib": 0, "disk_mib": 0 } })).await.unwrap();
    assert_eq!(job(&b.state().await, &id).unwrap()["start_sent"], false);
    b.kill();
    b.start().await;
    b.ok("stop_job", json!({ "job": id })).await;
    let j = b.done(&id).await;
    assert_eq!((st(&j), &j["start_sent"]), ("stopped", &json!(false)));
    // The owner's list never says false for work of others.
    assert!(a.state().await["jobs"].as_array().unwrap().iter().all(|j| j["start_sent"] == true));
}

/// A sharer that answers Start as the test wants, and counts how often it was asked.
#[derive(Default)]
struct Odd {
    /// The answer to Start. None: the stream ends without an answer.
    start: std::sync::Mutex<Option<PsError>>,
    starts: std::sync::atomic::AtomicUsize,
    /// Start gets no answer for a long time.
    hang: std::sync::atomic::AtomicBool,
    /// How often it was asked to stop. The first two times it cannot.
    stops: std::sync::atomic::AtomicUsize,
}
#[async_trait::async_trait]
impl ps_net::PeerHandler for Odd {
    async fn handle(&self, _: PeerId, r: PeerRequest, mut io: ps_net::PeerIo) {
        let now = ps_daemon::state::unix_now();
        let reply = match r {
            PeerRequest::Watch => {
                let all = Power { threads: 16, ram_mib: 16_000, vram_mib: 0, disk_mib: 10_000 };
                let offer = Offer { sharing: true, limit: all, free: all, ..Default::default() };
                let live = Live { metrics: Default::default(), offer, jobs: vec![] };
                let _ = io.reply(&PeerReply::Ok).await;
                while io.send_live(&live).await.is_ok() {
                    tokio::time::sleep(Duration::from_millis(500)).await;
                }
                return;
            }
            PeerRequest::Hello { .. } => {
                PeerReply::Hello { rosters: vec![], passes: vec![], cancels: vec![], facts: PcFacts::default(), person: "Odd".into(), pc_name: "Odd-PC".into(), version: "0".into() }
            }
            PeerRequest::Time => PeerReply::Time { now },
            PeerRequest::Reserve { .. } => PeerReply::Reserved { until: now + 60 },
            PeerRequest::Start { .. } => {
                self.starts.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                if self.hang.load(std::sync::atomic::Ordering::SeqCst) {
                    tokio::time::sleep(Duration::from_secs(120)).await;
                    return;
                }
                let answer = self.start.lock().unwrap().clone();
                match answer {
                    Some(e) => PeerReply::Err(e),
                    None => return,
                }
            }
            PeerRequest::Stop { .. } if self.stops.fetch_add(1, std::sync::atomic::Ordering::SeqCst) >= 2 => PeerReply::Ok,
            PeerRequest::JobStatus { .. } if self.stops.load(std::sync::atomic::Ordering::SeqCst) >= 3 => PeerReply::Status(JobState::Stopped { message: "x".into() }),
            PeerRequest::JobStatus { .. } => PeerReply::Status(JobState::Running),
            _ => PeerReply::Err(PsError::NotReady("not now".into())),
        };
        let _ = io.reply(&reply).await;
    }
    fn known(&self, _: &PeerId) -> bool {
        true
    }
    fn person(&self) -> (String, String) {
        ("Odd".into(), "Odd-PC".into())
    }
}
/// What may have been started once is never started on a second PC. Only a clear no allows that.
#[tokio::test(flavor = "multi_thread")]
async fn a_job_that_may_run_is_not_started_elsewhere() {
    let (mut a, mut b, g) = two().await;
    let ida = a.id().await;
    let odd = std::sync::Arc::new(Odd::default());
    let net = raw_join(&mut a, &g, odd.clone()).await;
    let ido = net.me().0;
    b.online(&ido).await;
    let starts = || odd.starts.load(std::sync::atomic::Ordering::SeqCst);
    let calls = |b: &Value, id: &str| job(b, id).unwrap().clone();

    // No answer to Start: it stays with this PC, also when another one has room, and also after
    // our program was killed.
    a.policy(json!({ "enabled": false })).await;
    b.no_power_from(&ida).await;
    let lost = b.job(None, "echo x", json!({})).await.unwrap();
    b.until_job(&lost, "start was sent", |j| j["start_sent"] == true).await;
    a.policy(json!({ "enabled": true })).await;
    b.online(&ida).await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    b.kill();
    b.start().await;
    b.online(&ida).await;
    tokio::time::sleep(Duration::from_secs(4)).await;
    let j = calls(&b.state().await, &lost);
    assert_eq!((&j["sharer"], ended(&j), &j["start_sent"]), (&json!(ido), false, &json!(true)), "{j}");
    assert_eq!(starts(), 1, "and it is not started again there");

    // An error that is not a clear no: it ends.
    a.policy(json!({ "enabled": false })).await;
    b.no_power_from(&ida).await;
    *odd.start.lock().unwrap() = Some(PsError::Internal("half started".into()));
    let id = b.job(None, "echo x", json!({})).await.unwrap();
    let j = b.done(&id).await;
    assert_eq!((st(&j), &j["start_sent"]), ("failed", &json!(true)), "{j}");
    // Parts of a render are not tried again by themselves either.
    let before = starts();
    let id = b.job(None, "echo {frame}", json!({ "kind": "render", "frames": { "first": 1, "last": 2 } })).await.unwrap();
    let parts = {
        let j = b.done(&id).await;
        assert_eq!((st(&j), &j["start_sent"]), ("failed", &json!(true)), "{j}");
        starts() - before
    };
    assert_eq!(parts, 2, "every part was started once");

    // A clear no: the other PC does it.
    *odd.start.lock().unwrap() = Some(PsError::NoRoom("full".into()));
    let id = b.job(None, "echo x", json!({})).await.unwrap();
    b.until_job(&id, "start was sent", |j| j["start_sent"] == true).await;
    a.policy(json!({ "enabled": true })).await;
    let j = b.done(&id).await;
    assert_eq!((st(&j), &j["sharer"]), ("done", &json!(ida)), "{j}");
}

/// "You stopped it" is only said when the other PC stopped it, also when Start had no answer yet.
#[tokio::test(flavor = "multi_thread")]
async fn stop_during_the_start_stops_the_program() {
    let (mut a, mut b, g) = two().await;
    let id = b.job(None, &sleep_cmd(100), json!({})).await.unwrap();
    b.until_job(&id, "start was sent", |j| j["start_sent"] == true).await;
    b.ok("stop_job", json!({ "job": id })).await;
    let j = b.done(&id).await;
    assert_eq!((st(&j), j["state"]["message"].as_str()), ("stopped", Some("You stopped it")), "{j}");
    a.until("nothing runs there", |s| s["jobs"].as_array().unwrap().iter().all(ended)).await;

    let odd = std::sync::Arc::new(Odd::default());
    odd.hang.store(true, std::sync::atomic::Ordering::SeqCst);
    let net = raw_join(&mut a, &g, odd.clone()).await;
    b.online(&net.me().0).await;
    let ida = a.id().await;
    a.policy(json!({ "enabled": false })).await;
    b.no_power_from(&ida).await;
    let id = b.job(None, "echo x", json!({})).await.unwrap();
    b.until_job(&id, "start was sent", |j| j["start_sent"] == true).await;
    while odd.starts.load(std::sync::atomic::Ordering::SeqCst) == 0 {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    b.ok("stop_job", json!({ "job": id })).await;
    // The wish to stop is kept over a restart, and asked for again until the other PC does it.
    let asked = async {
        while odd.stops.load(std::sync::atomic::Ordering::SeqCst) == 0 {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(20), asked).await.expect("a stop must be asked for");
    b.kill();
    b.start().await;
    let j = b.done(&id).await;
    assert_eq!((st(&j), j["state"]["message"].as_str()), ("stopped", Some("You stopped it")), "{j}");
    assert!(odd.stops.load(std::sync::atomic::Ordering::SeqCst) >= 3);
}

/// The stop comes while the other PC still starts the program: nothing may run on afterwards.
#[tokio::test(flavor = "multi_thread")]
async fn stop_before_the_program_is_known_there() {
    let (mut a, mut b, _) = two().await;
    let id = b.job(None, "ping -n 5173 127.0.0.1 >nul", json!({ "name": "slow start" })).await.unwrap();
    a.until("the start is on the way", |s| s["jobs"].as_array().unwrap().iter().chain(s["pcs"].as_array().unwrap().iter().flat_map(|p| p["jobs"].as_array().unwrap())).any(|j| j["state"]["state"] == "running")).await;
    b.ok("stop_job", json!({ "job": id })).await;
    let j = b.done(&id).await;
    assert_eq!((st(&j), j["state"]["message"].as_str()), ("stopped", Some("You stopped it")), "{j}");
    // Longer than the slow start: the program must be gone there, not only in the lists.
    tokio::time::sleep(Duration::from_secs(4)).await;
    let find = "@(Get-CimInstance Win32_Process -Filter \"Name='PING.EXE'\" | Where-Object CommandLine -like '*-n 5173*').Count";
    let left = std::process::Command::new("powershell").args(["-NoProfile", "-Command", find]).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&left.stdout).trim(), "0", "the program still runs");
}

/// A file that is open here does not lose the results: they come in when it is closed.
#[tokio::test(flavor = "multi_thread")]
async fn results_wait_for_a_file_that_is_open_here() {
    use std::os::windows::fs::OpenOptionsExt;
    let (_a, mut b, _) = two().await;
    b.kill();
    b.give_up = 15;
    b.start().await;
    let d = b.project_dir("open");
    let file = d.join("in.txt");
    std::fs::write(&file, "old").unwrap();
    let p = b.project(&d).await;
    // Others may read it, but not change it.
    let hold = || std::fs::OpenOptions::new().read(true).share_mode(1).open(&file).unwrap();
    let text = || std::fs::read_to_string(&file).unwrap().trim().to_string();
    let waits = |j: &Value| st(j) == "waiting" && j["state"]["reason"].as_str().unwrap().contains("in.txt is open");

    // Closed after a moment.
    let id = b.job(Some(&p), &format!("{} & echo one>in.txt& exit 3", sleep_cmd(2)), json!({})).await.unwrap();
    b.until_job(&id, "running", |j| st(j) == "running").await;
    let open = hold();
    let j = b.until_job(&id, "waits for the file", |j| waits(j) || ended(j)).await;
    assert!(waits(&j), "{j}");
    assert!(j["state"]["reason"].as_str().unwrap().ends_with("then the files come in"), "{j}");
    drop(open);
    let j = b.done(&id).await;
    assert_eq!((j["state"]["exit_code"].as_i64(), text().as_str()), (Some(3), "one"), "{j}");

    // Open for longer than the job waits, also over a restart: ended with the real reason, and still fetched.
    let id = b.job(Some(&p), &format!("{} & echo two>in.txt", sleep_cmd(2)), json!({})).await.unwrap();
    b.until_job(&id, "running", |j| st(j) == "running").await;
    let open = hold();
    let j = b.done(&id).await;
    let m = j["state"]["message"].as_str().unwrap().to_string();
    assert!(m.contains("in.txt is open") && !m.contains("reached"), "{j}");
    b.kill();
    b.start().await;
    tokio::time::sleep(Duration::from_secs(8)).await;
    let s = b.state().await;
    assert_eq!(job(&s, &id).unwrap()["state"]["message"], m.as_str(), "it stays quiet while it tries");
    assert!(!s["alerts"].to_string().contains("pc_off"), "{}", s["alerts"]);
    drop(open);
    let j = b.until_job(&id, "files came in later", |j| st(j) == "done").await;
    assert_eq!((j["changed_files"].as_u64(), text().as_str()), (Some(1), "two"));

    // The user can end the waiting. Then nothing comes in any more.
    let id = b.job(Some(&p), &format!("{} & echo three>in.txt", sleep_cmd(2)), json!({})).await.unwrap();
    b.until_job(&id, "running", |j| st(j) == "running").await;
    let open = hold();
    b.until_job(&id, "waits for the file", waits).await;
    b.ok("stop_job", json!({ "job": id })).await;
    let j = b.done(&id).await;
    assert!(j["state"]["message"].as_str().unwrap().starts_with("You stopped"), "{j}");
    drop(open);
    tokio::time::sleep(Duration::from_secs(8)).await;
    assert_eq!(text(), "two");
}

/// A PC that deletes most of a project does not get its way by itself.
#[tokio::test(flavor = "multi_thread")]
async fn mass_deletion_waits_for_a_yes() {
    let (_a, mut b, _) = two().await;
    let d = b.project_dir("big");
    let name = |i: u32| format!("f{i}.txt");
    for i in 0..30 {
        std::fs::write(d.join(name(i)), format!("text {i}")).unwrap();
    }
    std::fs::write(d.join("keep.txt"), "x").unwrap();
    let p = b.project(&d).await;
    let id = b.job(Some(&p), "del /q f*.txt", json!({})).await.unwrap();
    let j = b.done(&id).await;
    assert_eq!((st(&j), &j["review_files"]), ("done", &json!(30)), "{j}");
    assert!((0..30).all(|i| d.join(name(i)).exists()), "nothing is deleted yet");
    let ch = b.ok("list_changes", json!({ "job": id })).await;
    let held = ch.as_array().unwrap().iter().filter(|c| c["kind"] == "deleted" && c["needs_review"] == true).count();
    assert_eq!(held, 30, "{ch}");
    let alert = |s: &Value| s["alerts"].as_array().unwrap().iter().find(|a| a["kind"] == "review_files").map(|a| a["count"].clone());
    assert_eq!(alert(&b.state().await), Some(json!(30)));

    // It is still there after a restart. A yes deletes this one file, and it can come back.
    b.kill();
    b.start().await;
    b.ok("review_file", json!({ "job": id, "path": name(0), "accept": true })).await;
    assert!(!d.join(name(0)).exists());
    assert_eq!(alert(&b.state().await), Some(json!(29)));
    let v = b.ok("list_versions", json!({ "project": p })).await;
    let old = v.as_array().unwrap().iter().find(|v| v["path"] == name(0).as_str()).unwrap()["id"].clone();
    b.ok("restore_version", json!({ "version": old })).await;
    assert_eq!(std::fs::read_to_string(d.join(name(0))).unwrap(), "text 0");
    // A no leaves the file.
    for i in 1..30 {
        b.ok("review_file", json!({ "job": id, "path": name(i), "accept": false })).await;
    }
    assert!((0..30).all(|i| d.join(name(i)).exists()));
    assert_eq!(alert(&b.state().await), None);
    // A few deleted files need no question.
    let id = b.job(Some(&p), "del /q f1.txt f2.txt", json!({})).await.unwrap();
    assert_eq!(b.done(&id).await["review_files"], 0);
    assert!(!d.join(name(1)).exists() && !d.join(name(2)).exists() && d.join(name(3)).exists());
}

/// Reading the folder takes longer than a reservation lasts (60 seconds).
#[tokio::test(flavor = "multi_thread")]
async fn a_slow_folder_keeps_its_place() {
    let (_a, mut b, _) = two().await;
    b.kill();
    b.slow_scan = 75;
    b.start().await;
    let d = b.project_dir("slow");
    std::fs::write(d.join("in.txt"), "here").unwrap();
    let p = b.project(&d).await;
    let id = b.job(Some(&p), "copy in.txt out.txt", json!({})).await.unwrap();
    let s = b.until_in(3 * WAIT, "slow job ended", |s| job(s, &id).is_some_and(ended)).await;
    assert_eq!(job(&s, &id).unwrap()["state"]["state"], "done", "{}", job(&s, &id).unwrap());
    assert_eq!(std::fs::read_to_string(d.join("out.txt")).unwrap(), "here");
}

/// One answer for 1,000 files: one file that fails keeps waiting, the others are done.
#[tokio::test(flavor = "multi_thread")]
async fn one_answer_for_a_thousand_files() {
    let (_a, mut b, _) = two().await;
    let d = b.project_dir("huge");
    let name = |i: u32| format!("f{i}.txt");
    for i in 0..1000 {
        std::fs::write(d.join(name(i)), format!("text {i}")).unwrap();
    }
    let p = b.project(&d).await;
    let id = b.job(Some(&p), "del /q f*.txt", json!({})).await.unwrap();
    // Each file is written three times on this one disk: slow while the PC is busy.
    let s = b.until_in(3 * WAIT, "job with 1,000 files ended", |s| job(s, &id).is_some_and(ended)).await;
    assert_eq!(job(&s, &id).unwrap()["review_files"], 1000, "{}", job(&s, &id).unwrap());

    for paths in [vec![], vec!["x"; 1001]] {
        assert!(b.call("review_files", json!({ "job": id, "paths": paths, "accept": true })).await.is_err());
    }
    // Two kept first, in one answer.
    let r = b.ok("review_files", json!({ "job": id, "paths": [name(1), name(2)], "accept": false })).await;
    assert_eq!(r, json!({ "done": 2, "failed": [] }));

    // f0.txt is a folder now, so it cannot be deleted as a file. One name does not wait at all.
    std::fs::remove_file(d.join(name(0))).unwrap();
    std::fs::create_dir(d.join(name(0))).unwrap();
    let mut paths: Vec<String> = (0..1000).filter(|i| ![1, 2].contains(i)).map(name).collect();
    paths.push("../outside.txt".into());
    let t = std::time::Instant::now();
    let r = b.ok("review_files", json!({ "job": id, "paths": paths, "accept": true })).await;
    println!("998 files answered in {:?}", t.elapsed());
    assert_eq!(r["done"], 997, "{r}");
    let mut failed: Vec<&str> = r["failed"].as_array().unwrap().iter().map(|f| f["path"].as_str().unwrap()).collect();
    failed.sort();
    assert_eq!(failed, ["../outside.txt", "f0.txt"], "{r}");
    assert!((3..1000).all(|i| !d.join(name(i)).exists()) && d.join(name(1)).exists() && d.join(name(2)).exists() && d.join(name(0)).is_dir());

    // Still so after a restart; the list shows only the failed file as waiting, the kept ones are gone from it.
    b.kill();
    b.start().await;
    let s = b.state().await;
    assert_eq!(job(&s, &id).unwrap()["review_files"], 1);
    let ch = b.ok("list_changes", json!({ "job": id })).await;
    let ch = ch.as_array().unwrap();
    assert_eq!(ch.len(), 998);
    assert_eq!(ch.iter().filter(|c| c["needs_review"] == true).map(|c| &c["path"]).collect::<Vec<_>>(), [&json!("f0.txt")]);
    let log = b.ok("list_audit", json!({ "kind": "file", "before": null, "limit": 100 })).await;
    let lines: Vec<String> = log.as_array().unwrap().iter().map(|e| e.to_string()).filter(|e| e.contains("Reviewed files")).collect();
    assert!(lines.len() == 2 && lines.iter().any(|l| l.contains("997 files")), "{lines:?}");
    // Every deleted file can come back.
    let v = b.ok("list_versions", json!({ "project": p })).await;
    let old = v.as_array().unwrap().iter().find(|v| v["path"] == "f999.txt").unwrap()["id"].clone();
    b.ok("restore_version", json!({ "version": old })).await;
    assert_eq!(std::fs::read_to_string(d.join("f999.txt")).unwrap(), "text 999");
    b.ok("review_file", json!({ "job": id, "path": "f0.txt", "accept": false })).await;
    assert_eq!(job(&b.state().await, &id).unwrap()["review_files"], 0);
    b.log_ok().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn owner_changes_limits_hours_battery_heat_disk() {
    let (mut a, mut b, _) = two().await;
    let ida = a.id().await;
    let no = |why: &'static str| {
        let ida = ida.clone();
        move |s: &Value| pc(s, &ida).is_some_and(|p| p["offer"]["sharing"] == false && p["offer"]["why_not"].as_str().is_some_and(|w| w.contains(why)))
    };
    let mut hours = vec![true; 24];
    hours[12] = false;
    a.policy(json!({ "hours": hours })).await;
    b.until("outside the hours", no("hours")).await;
    a.policy(json!({ "hours": vec![true; 24] })).await;
    b.online(&ida).await;
    for (m, why, alert) in [
        (json!({ "on_battery": true }), "battery", "on_battery"),
        (json!({ "cpu_c": 97.0 }), "hot", "hot"),
        (json!({ "disk_free_mb": 5000 }), "disk", "disk_low"),
    ] {
        a.host(m);
        b.until(why, no(why)).await;
        assert!(a.state().await["alerts"].as_array().unwrap().iter().any(|a| a["kind"] == alert));
        a.host(json!({}));
        b.online(&ida).await;
    }
    // A smaller limit: running work goes on, new work waits.
    let id = b.job(None, &sleep_cmd(4), json!({ "need": { "threads": 3, "ram_mib": 1000, "vram_mib": 0, "disk_mib": 0 } })).await.unwrap();
    b.until_job(&id, "running", |j| st(j) == "running").await;
    a.lend(1, 1000).await;
    let two = json!({ "need": { "threads": 2, "ram_mib": 2000, "vram_mib": 0, "disk_mib": 0 } });
    let next = b.job(None, "echo x", two).await.unwrap();
    b.until_job(&next, "too big now", |j| j["state"]["reason"].as_str().is_some_and(|r| r.contains("more power than any"))).await;
    assert_eq!(st(&b.done(&id).await), "done");
    a.lend(4, 4000).await;
    assert_eq!(st(&b.done(&next).await), "done");
    a.log_ok().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn no_graphics_memory_is_lent_but_its_numbers_are_shown() {
    let (mut a, mut b, _) = two().await;
    let ida = a.id().await;
    a.policy(json!({ "gpu_pct": 100, "max": { "threads": 3, "ram_mib": 3000, "vram_mib": 4096, "disk_mib": 20000 } })).await;
    assert_eq!(a.state().await["policy"]["max"], json!({ "threads": 3, "ram_mib": 3000, "vram_mib": 0, "disk_mib": 20000 }));
    let s = b.until("3 threads lent", |s| pc(s, &ida).is_some_and(|p| p["offer"]["limit"]["threads"] == 3)).await;
    let p = pc(&s, &ida).unwrap();
    assert_eq!((&p["offer"]["limit"]["vram_mib"], &p["offer"]["free"]["vram_mib"]), (&json!(0), &json!(0)));
    assert_eq!((&p["facts"]["gpu_name"], &p["facts"]["vram_mib"]), (&json!("Test card"), &json!(8192)));
    let mut c = Conn::open(&b.name).await;
    c.try_call("subscribe", json!({})).await.unwrap();
    let start = Instant::now();
    loop {
        assert!(start.elapsed() < WAIT, "no numbers of the card");
        let e = timeout(WAIT, c.line()).await.unwrap().unwrap();
        if e["event"] == "metrics" && e["data"]["pcs"].as_array().unwrap().iter().any(|p| p[0] == json!(ida) && p[1]["gpu_pct"] == 7.0 && p[1]["vram_used_mib"] == 1000) {
            break;
        }
    }
    for more in [json!({}), json!({ "sharer": ida, "with_client": true })] {
        let mut more = more;
        more["need"] = json!({ "threads": 1, "ram_mib": 500, "vram_mib": 1, "disk_mib": 0 });
        let e = b.job(None, "echo x", more).await.unwrap_err().to_string();
        assert!(e.contains("Graphics cards of other PCs cannot be used yet"), "{e}");
    }
    // Without a size the processor does the work.
    for kind in ["render", "model"] {
        let id = b.job(None, "echo x", json!({ "need": null, "kind": kind })).await.unwrap();
        let j = b.done(&id).await;
        assert_eq!((st(&j), &j["spec"]["need"]["vram_mib"]), ("done", &json!(0)), "{j}");
    }
    a.log_ok().await;
}

/// The usual size of a command is 2 threads and 2048 MiB.
#[tokio::test(flavor = "multi_thread")]
async fn job_without_a_size_takes_what_is_lent() {
    let (mut a, mut b, _) = two().await;
    let ida = a.id().await;
    let lent = |t: u32, m: u64| {
        let ida = ida.clone();
        move |s: &Value| pc(s, &ida).is_some_and(|p| p["offer"]["limit"]["threads"] == t && p["offer"]["limit"]["ram_mib"] == m)
    };
    a.lend(4, 2000).await;
    b.until("4 threads lent", lent(4, 2000)).await;
    // Nobody named a size: with and without a chosen PC, and with somebody waiting for it.
    for more in [
        json!({ "need": null, "kind": "command" }),
        json!({ "need": null, "kind": "command", "sharer": ida }),
        json!({ "need": null, "kind": "command", "sharer": ida, "with_client": true }),
    ] {
        let id = b.job(None, "echo x", more).await.unwrap();
        let j = b.done(&id).await;
        assert_eq!(st(&j), "done", "{j}");
        assert_eq!((&j["spec"]["need"]["threads"], &j["spec"]["need"]["ram_mib"]), (&json!(2), &json!(2000)));
    }
    // A size that somebody named is not changed. The answer says what was asked and what is lent.
    let named = |t: u32, m: u64| json!({ "threads": t, "ram_mib": m, "vram_mib": 0, "disk_mib": 0 });
    let e = b.job(None, "echo x", json!({ "need": named(2, 2048), "with_client": true })).await.unwrap_err().to_string();
    assert!(e.contains("needs 2 threads, 2048 MiB RAM") && e.contains("lends 4 threads, 2000 MiB RAM"), "{e}");
    let big = b.job(None, "echo x", json!({ "need": named(2, 2048) })).await.unwrap();
    b.until_job(&big, "says why it waits", |j| j["state"]["reason"].as_str().is_some_and(|r| r.contains("2048 MiB RAM") && r.contains("2000 MiB RAM"))).await;
    // A job in the queue follows the limit of the moment it starts.
    let long = b.job(None, &sleep_cmd(6), json!({ "need": named(4, 1000) })).await.unwrap();
    b.until_job(&long, "running", |j| st(j) == "running").await;
    let next = b.job(None, "echo x", json!({ "need": null })).await.unwrap();
    b.until_job(&next, "waits for room", |j| j["state"]["reason"].as_str().is_some_and(|r| r.starts_with("All PCs are busy"))).await;
    a.lend(1, 1200).await;
    let j = b.done(&next).await;
    assert_eq!(st(&j), "done", "{j}");
    assert_eq!((&j["spec"]["need"]["threads"], &j["spec"]["need"]["ram_mib"]), (&json!(1), &json!(1200)));
    assert_eq!(st(b.state().await["jobs"].as_array().unwrap().iter().find(|j| j["spec"]["id"] == json!(big)).unwrap()), "waiting");
    a.log_ok().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn pause_finish_first_and_stop_now() {
    let (mut a, mut b, _) = two().await;
    let id = b.job(None, &format!("{} & echo end", sleep_cmd(4)), json!({})).await.unwrap();
    b.until_job(&id, "running", |j| st(j) == "running").await;
    a.ok("pause", json!({ "finish": true, "until": null })).await;
    let next = b.job(None, "echo x", json!({})).await.unwrap();
    b.until_job(&next, "paused", |j| j["state"]["reason"].as_str().is_some_and(|r| r.contains("paused"))).await;
    assert_eq!(st(&b.done(&id).await), "done", "a running job may finish");
    a.ok("resume", json!({})).await;
    assert_eq!(st(&b.done(&next).await), "done");
    let id = b.job(None, &sleep_cmd(60), json!({})).await.unwrap();
    b.until_job(&id, "running", |j| st(j) == "running").await;
    a.ok("pause", json!({ "finish": false, "until": null })).await;
    let j = b.done(&id).await;
    assert_eq!(st(&j), "stopped");
    assert!(j["state"]["message"].as_str().unwrap().contains("paused"), "{j}");
}

#[tokio::test(flavor = "multi_thread")]
async fn wrong_pipe_input() {
    let mut a = Pc::new("Ann").await;
    let mut c = Conn::open(&a.name).await;
    for bad in ["nonsense", "[1,2]", r#"{"id":1}"#, r#"{"id":1,"method":"nope"}"#, r#"{"id":2,"method":"set_roles","params":{"borrow":"yes"}}"#, "\u{0}\u{1}"] {
        c.pipe.write_all(format!("{bad}\n").as_bytes()).await.unwrap();
        let v = c.line().await.unwrap();
        assert_eq!(v["err"]["code"], "bad_input", "{v}");
    }
    assert!(c.try_call("get_state", json!({})).await.is_ok(), "the connection still works");
    for (m, p) in [
        ("add_project", json!({ "path": "C:\\" })),
        ("add_project", json!({ "path": "..\\x" })),
        ("stop_job", json!({ "job": "../../x" })),
        ("job_output", json!({ "job": "x" })),
        ("remove_member", json!({ "group": "x", "peer": "y" })),
        ("join", json!({ "code_or_link": "corevoy://not-a-link" })),
        ("start_job", json!({ "name": "x", "kind": "tests", "project": null, "argv": [], "need": null, "sharer": null, "interactive": false, "tool": null, "ports": [], "frames": null })),
    ] {
        assert!(c.try_call(m, p).await.is_err(), "{m}");
    }
    // One endless line does not fill the memory.
    let big = vec![b'a'; 3 << 20];
    let _ = timeout(Duration::from_secs(10), c.pipe.write_all(&big)).await;
    let end = timeout(Duration::from_secs(10), async { while c.line().await.is_some() {} }).await;
    assert!(end.is_ok(), "the connection is closed");
    assert!(a.state().await["me"].is_string());
    // A second copy of the program does not start.
    let s = Command::new(env!("CARGO_BIN_EXE_corevoy-service"))
        .args(["--instance", &a.name, "--data-dir"])
        .arg(a.dir.join("other"))
        .stderr(Stdio::null())
        .status()
        .unwrap();
    assert!(!s.success() && !a.dir.join("other").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn live_events_in_order_and_slow_client_dropped() {
    let (_a, mut b, _) = two().await;
    let mut slow = Conn::open(&b.name).await;
    slow.send("subscribe", json!({})).await;
    let mut c = Conn::open(&b.name).await;
    let s = c.try_call("subscribe", json!({})).await.unwrap();
    assert!(s["me"].is_string());
    let id = b.job(None, "for /l %i in (1,1,3000) do @echo line %i of the long output of this job", json!({})).await.unwrap();
    let (mut text, mut states) = (String::new(), 0);
    let start = Instant::now();
    loop {
        let e = timeout(WAIT, c.line()).await.expect("events go on").expect("a reader that keeps up stays connected");
        match e["event"].as_str() {
            Some("output") if e["data"]["job"] == id.as_str() => text.push_str(e["data"]["data"].as_str().unwrap()),
            Some("state") => {
                states += 1;
                if job(&e["data"], &id).is_some_and(ended) {
                    break;
                }
            }
            _ => {}
        }
    }
    assert!((1..=3000).all(|i| text.contains(&format!("line {i} of"))), "all output comes before the end");
    assert!(f64::from(states) <= start.elapsed().as_secs_f64() * 5.0 + 3.0, "at most 5 states a second");
}

#[tokio::test(flavor = "multi_thread")]
async fn client_that_waits_goes_away() {
    let (mut a, mut b, _) = two().await;
    let mut c = Conn::open(&b.name).await;
    let p = json!({ "name": "cli", "kind": "command", "project": null, "argv": ["cmd", "/c", sleep_cmd(60)], "need": { "threads": 1, "ram_mib": 500, "vram_mib": 0, "disk_mib": 0 },
        "sharer": null, "interactive": false, "tool": null, "ports": [], "frames": null, "with_client": true });
    let id = c.try_call("start_job", p).await.unwrap().as_str().unwrap().to_string();
    b.until_job(&id, "running", |j| st(j) == "running").await;
    drop(c);
    assert_eq!(st(&b.done(&id).await), "stopped");
    a.until("free again", |s| s["pcs"][0]["offer"]["free"]["threads"] == 4).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn render_over_two_pcs_joins_all_frames() {
    let (mut a, mut b, g) = two().await;
    let mut c = Pc::new("Cid").await;
    c.lend(4, 4000).await;
    let invite = a.ok("invite", json!({ "group": g })).await;
    pair(&mut a, &mut c, invite).await;
    let (ida, idc) = (a.id().await, c.id().await);
    b.online(&ida).await;
    b.online(&idc).await;
    b.ok("agree_pc", json!({ "peer": idc, "yes": true })).await;
    let d = b.project_dir("film");
    std::fs::write(d.join("scene.txt"), "scene").unwrap();
    let p = b.project(&d).await;
    let cmd = format!("(for /l %i in ({{first}},1,{{last}}) do @echo pic>frame%i.txt) & {}", sleep_cmd(1));
    let id = b.job(Some(&p), &cmd, json!({ "kind": "render", "frames": { "first": 1, "last": 12 } })).await.unwrap();
    let mut both = false;
    let start = Instant::now();
    loop {
        let s = b.state().await;
        assert_eq!(s["jobs"].as_array().unwrap().len(), 1, "one render is one job in the list");
        let j = job(&s, &id).unwrap();
        both |= j["sharer_name"].as_str().is_some_and(|n| n.contains("Ann-PC") && n.contains("Cid-PC"));
        if ended(j) {
            assert_eq!((st(j), &j["parts"]), ("done", &json!([12, 12])), "{j}");
            break;
        }
        assert!(start.elapsed() < WAIT);
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(both, "both PCs worked on it");
    assert!((1..=12).all(|i| d.join(format!("frame{i}.txt")).exists()));
}

/// There is no time limit: many people, new PCs and passes also after months.
#[tokio::test(flavor = "multi_thread")]
async fn nothing_ends_after_14_days() {
    let (mut a, mut b, g) = two().await;
    let mut c = Pc::new("Cid").await;
    let invite = a.ok("invite", json!({ "group": g })).await;
    pair(&mut a, &mut c, invite).await;
    let id = b.job(None, "echo x", json!({})).await.unwrap();
    b.done(&id).await;
    for p in [&mut a, &mut b, &mut c] {
        p.kill();
        p.clock = 100 * 86_400;
    }
    a.start().await;
    a.until("sharing again", |s| s["pcs"][0]["offer"]["sharing"] == true).await;
    b.start().await;
    c.start().await;
    c.borrow().await;
    let s = a.state().await;
    assert_eq!((&s["plan"]["kind"], &s["plan"]["trial_ends"], &s["plan"]["team_allowed"]), (&json!("testing"), &json!(null), &json!(true)));
    assert!(!s["alerts"].to_string().contains("trial"));
    let ida = a.id().await;
    for p in [&mut b, &mut c] {
        p.online(&ida).await;
        let id = p.job(None, "echo x", json!({})).await.unwrap();
        assert_eq!(st(&p.done(&id).await), "done", "both people go on");
    }
    // A fourth PC comes into the group, and a guest gets a pass.
    let mut d = Pc::new("Dan").await;
    d.kill();
    d.clock = 100 * 86_400;
    d.start().await;
    let invite = a.ok("invite", json!({ "group": g })).await;
    pair(&mut a, &mut d, invite).await;
    a.ok("create_pass", json!({ "group": g, "sharer": ida, "limit": { "threads": 1, "ram_mib": 500, "vram_mib": 0, "disk_mib": 0 }, "expires": ps_daemon::state::unix_now() + 101 * 86_400 })).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn second_owner_recovery_and_leaving() {
    let (mut a, mut b, g) = two().await;
    let made = a.ok("create_group", json!({ "name": "Second", "personal": true })).await;
    assert!(made["recovery_code"].as_str().unwrap().len() > 30);
    let (ida, idb) = (a.id().await, b.id().await);
    assert!(a.call("leave_group", json!({ "group": g })).await.is_err(), "the last owner cannot just go");
    a.ok("set_owner", json!({ "group": g, "peer": idb, "owner": true })).await;
    b.until("I am an owner", |s| s["groups"][0]["i_am_owner"] == true).await;
    a.ok("leave_group", json!({ "group": g })).await;
    b.until("Ann is gone", |s| s["groups"][0]["members"].as_array().unwrap().iter().any(|m| m["peer"] == ida.as_str() && !m["removed"].is_null())).await;
    b.no_power_from(&ida).await;
    assert!(b.job(None, "echo x", json!({ "with_client": true })).await.is_err());
}

#[tokio::test(flavor = "multi_thread")]
async fn report_has_nothing_private() {
    let (_a, mut b, _) = two().await;
    let d = b.project_dir("topsecretproject");
    std::fs::write(d.join("a.txt"), "x").unwrap();
    let p = b.project(&d).await;
    let id = b.job(Some(&p), "echo PRIVATEOUTPUT", json!({ "name": "privatejob" })).await.unwrap();
    b.done(&id).await;
    let idb = b.id().await;
    let r = b.ok("make_report", json!({})).await;
    let r = r.as_str().unwrap();
    for bad in ["topsecretproject", "PRIVATEOUTPUT", "privatejob", "Ann-PC", "Bob", &idb, "127.0.0.1:"] {
        assert!(!r.contains(bad), "{bad} is in the report:\n{r}");
    }
    let t = std::fs::read_dir(b.dir.join("data/log")).unwrap().flatten().map(|e| std::fs::read_to_string(e.path()).unwrap()).collect::<String>();
    for bad in ["PRIVATEOUTPUT", "privatejob", "SECRET"] {
        assert!(!t.contains(bad), "{bad} is in the technical log");
    }
}

// ---- a peer that speaks the protocol between PCs directly, and does not keep to the rules
struct Quiet;
#[async_trait::async_trait]
impl ps_net::PeerHandler for Quiet {
    async fn handle(&self, _: PeerId, _: PeerRequest, _: ps_net::PeerIo) {}
    fn known(&self, _: &PeerId) -> bool {
        true
    }
    fn person(&self) -> (String, String) {
        ("Raw".into(), "Raw-PC".into())
    }
}
async fn raw_net() -> std::sync::Arc<ps_net::Net> {
    raw_net_with(std::sync::Arc::new(Quiet)).await
}
async fn raw_net_with(h: std::sync::Arc<dyn ps_net::PeerHandler>) -> std::sync::Arc<ps_net::Net> {
    let key = ed25519_dalek::SigningKey::from_bytes(&rand::random());
    let cfg = ps_net::NetConfig { key, relay: Relay::Off, bind: Some("127.0.0.1:0".parse().unwrap()), discover_local: false };
    ps_net::Net::start(cfg, h).await.unwrap()
}
/// Joins the group of `a` like a normal PC would.
async fn raw_member(a: &mut Pc, g: &str) -> std::sync::Arc<ps_net::Net> {
    raw_join(a, g, std::sync::Arc::new(Quiet)).await
}
async fn raw_join(a: &mut Pc, g: &str, h: std::sync::Arc<dyn ps_net::PeerHandler>) -> std::sync::Arc<ps_net::Net> {
    let net = raw_net_with(h).await;
    let mut events = net.pair_events();
    let invite = a.ok("invite", json!({ "group": g })).await;
    net.join(invite["link"].as_str().unwrap()).await.unwrap();
    let me = net.me().0;
    let s = a.until("a request to join", |s| s["pairs"].as_array().unwrap().iter().any(|p| p["mine_to_approve"] == true && p["state"] == "compare")).await;
    let pair = s["pairs"].as_array().unwrap().iter().find(|p| p["state"] == "compare").unwrap()["id"].clone();
    a.ok("approve_pair", json!({ "pair": pair, "yes": true })).await;
    a.until("a new member", |s| s["groups"][0]["members"].as_array().unwrap().iter().any(|m| m["peer"] == me.as_str())).await;
    tokio::spawn(async move { while events.recv().await.is_some() {} });
    net
}
fn raw_spec(project: Option<&str>, cmd: &str) -> JobSpec {
    JobSpec {
        id: JobId(ps_daemon::state::new_id()),
        name: "raw".into(),
        kind: JobKind::Command,
        need: Power { threads: 1, ram_mib: 500, vram_mib: 0, disk_mib: 10 },
        argv: vec!["cmd".into(), "/c".into(), cmd.into()],
        env: vec![],
        cwd: String::new(),
        project: project.map(|p| ProjectId(p.into())),
        interactive: false,
        tool: None,
        ports: vec![8099],
    }
}
/// The answer as `Err`, wherever the other side puts it.
async fn ask(n: &ps_net::Net, to: &PeerId, r: PeerRequest) -> Result<PeerReply, PsError> {
    match timeout(Duration::from_secs(30), n.call(to, r)).await.expect("an answer in time")? {
        PeerReply::Err(e) => Err(e),
        r => Ok(r),
    }
}
/// Reserve, place an empty project if there is one, start.
async fn raw_start(n: &ps_net::Net, to: &PeerId, s: &JobSpec) {
    ask(n, to, PeerRequest::Reserve { spec: s.clone() }).await.unwrap();
    if s.project.is_some() {
        let manifest = ps_files::Manifest::default().encode().unwrap();
        ask(n, to, PeerRequest::PlaceProject { job: s.id.clone(), manifest }).await.unwrap();
    }
    ask(n, to, PeerRequest::Start { job: s.id.clone() }).await.unwrap();
}
async fn raw_attach(n: &ps_net::Net, to: &PeerId, job: &JobId) -> ps_net::Frames {
    let (r, io) = n.open(to, PeerRequest::Attach { job: job.clone(), from: 0 }).await.unwrap();
    assert!(matches!(r, PeerReply::Ok), "{r:?}");
    io.frames()
}
/// Every request that uses power of the sharer.
fn power_requests(job: &JobId) -> Vec<(&'static str, PeerRequest)> {
    let job = job.clone();
    vec![
        ("Reserve", PeerRequest::Reserve { spec: raw_spec(None, "echo x") }),
        ("Missing", PeerRequest::Missing { job: job.clone(), hashes: vec![[1; 32]] }),
        ("PutBlobs", PeerRequest::PutBlobs { job: job.clone(), hashes: vec![[1; 32]] }),
        ("PlaceProject", PeerRequest::PlaceProject { job: job.clone(), manifest: ps_files::Manifest::default().encode().unwrap() }),
        ("Start", PeerRequest::Start { job: job.clone() }),
        ("Attach", PeerRequest::Attach { job: job.clone(), from: 0 }),
        ("Tunnel", PeerRequest::Tunnel { job, port: 8099 }),
    ]
}

/// Rule 14: "Lend off" and "Pause now" refuse everything that uses power, also while the
/// private Ubuntu still runs, and close what is open.
#[tokio::test(flavor = "multi_thread")]
async fn lend_off_and_pause_refuse_every_request() {
    let mut a = Pc::new("Ann").await;
    a.lend(4, 4000).await;
    let g = a.group().await;
    let n = raw_member(&mut a, &g).await;
    let to = PeerId(a.id().await);

    let done = raw_spec(Some(&ps_daemon::state::new_id()), "echo made>made.txt");
    raw_start(&n, &to, &done).await;
    let start = Instant::now();
    while !matches!(ask(&n, &to, PeerRequest::JobStatus { job: done.id.clone() }).await.unwrap(), PeerReply::Status(s) if s.ended()) {
        assert!(start.elapsed() < WAIT);
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    for (what, off, on, why) in [
        ("lend off", ("set_roles", json!({ "borrow": true, "lend": false })), ("set_roles", json!({ "borrow": true, "lend": true })), "not sharing"),
        ("pause now", ("pause", json!({ "finish": false, "until": null })), ("resume", json!({})), "paused"),
    ] {
        a.until("sharing", |s| s["pcs"][0]["offer"]["sharing"] == true).await;
        let run = raw_spec(None, &sleep_cmd(60));
        raw_start(&n, &to, &run).await;
        let mut stream = raw_attach(&n, &to, &run.id).await;
        a.ok(off.0, off.1).await;
        let start = Instant::now();
        // The open stream ends, whatever still comes before.
        timeout(Duration::from_secs(5), async { while stream.rx.recv().await.is_some() {} }).await.unwrap_or_else(|_| panic!("{what}: the open stream goes on"));
        println!("{what}: the open stream was closed after {:?}", start.elapsed());
        for job in [&run.id, &done.id] {
            for (name, r) in power_requests(job) {
                let e = ask(&n, &to, r).await.err().unwrap_or_else(|| panic!("{what}: {name} was not refused"));
                assert!(e.to_string().contains(why), "{what}: {name}: {e}");
            }
        }
        a.until("no job is left", |s| s["pcs"][0]["jobs"] == json!([])).await;
        // Results of work that was done before can still be fetched, and Watch says why.
        let r = ask(&n, &to, PeerRequest::ResultManifest { job: done.id.clone() }).await;
        assert!(matches!(r, Ok(PeerReply::Manifest(_))), "{what}: {r:?}");
        let mut w = n.watch(&to).await.unwrap();
        let live = timeout(Duration::from_secs(10), w.recv()).await.unwrap().unwrap();
        assert!(!live.offer.sharing && live.offer.why_not.unwrap().contains(why), "{what}");
        a.ok(on.0, on.1).await;
    }

    // "Pause, finish first": running work goes on, new work is refused.
    a.until("sharing", |s| s["pcs"][0]["offer"]["sharing"] == true).await;
    let run = raw_spec(None, &sleep_cmd(4));
    raw_start(&n, &to, &run).await;
    a.ok("pause", json!({ "finish": true, "until": null })).await;
    assert!(ask(&n, &to, PeerRequest::Reserve { spec: raw_spec(None, "echo x") }).await.is_err());
    let mut stream = raw_attach(&n, &to, &run.id).await;
    let mut exit = None;
    while let Some(f) = timeout(WAIT, stream.rx.recv()).await.unwrap() {
        if let StreamFrame::Exit(c) = f {
            exit = Some(c);
        }
    }
    assert_eq!(exit, Some(0));
    n.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn hostile_peer_requests() {
    let mut a = Pc::new("Ann").await;
    a.lend(4, 4000).await;
    let g = a.group().await;
    let (n, other) = (raw_member(&mut a, &g).await, raw_member(&mut a, &g).await);
    let to = PeerId(a.id().await);

    // A PC that is in no group gets nothing at all.
    let stranger = raw_net().await;
    stranger.remember(&to, n.addr_of(&to).unwrap()).unwrap();
    for (name, r) in power_requests(&JobId(ps_daemon::state::new_id())).into_iter().chain([("Watch", PeerRequest::Watch)]) {
        let r = timeout(Duration::from_secs(30), stranger.call(&to, r)).await.expect("an end in time");
        assert!(matches!(r, Err(_) | Ok(PeerReply::Err(_))), "{name}: a stranger got {r:?}");
    }

    // Jobs that must not be taken.
    let ok = raw_spec(None, "echo x");
    let bad: Vec<(&str, JobSpec)> = vec![
        ("path as id", JobSpec { id: JobId("../../../x".into()), ..ok.clone() }),
        ("path as project", JobSpec { project: Some(ProjectId("..\\..\\x".into())), ..ok.clone() }),
        ("folder above", JobSpec { project: Some(ProjectId(ps_daemon::state::new_id())), cwd: "../..".into(), ..ok.clone() }),
        ("no command", JobSpec { argv: vec![], ..ok.clone() }),
        ("bad env name", JobSpec { env: vec![("A=B".into(), "x".into())], ..ok.clone() }),
        ("zero byte", JobSpec { argv: vec!["cmd\0".into()], ..ok.clone() }),
        ("no threads", JobSpec { need: Power { threads: 0, ..ok.need }, ..ok.clone() }),
        ("graphics card", JobSpec { need: Power { vram_mib: 1, ..ok.need }, ..ok.clone() }),
        ("all numbers", JobSpec { need: Power { threads: u32::MAX, ram_mib: u64::MAX, vram_mib: u64::MAX, disk_mib: u64::MAX }, ..ok.clone() }),
    ];
    for (what, spec) in bad {
        let r = ask(&n, &to, PeerRequest::Reserve { spec }).await;
        assert!(r.is_err(), "{what}: {r:?}");
    }

    // The job of another member looks like a job that does not exist.
    let mine = raw_spec(None, &sleep_cmd(30));
    raw_start(&n, &to, &mine).await;
    let nothing = JobId(ps_daemon::state::new_id());
    let on = |j: &JobId| {
        let mut v = power_requests(j);
        v.remove(0);
        let job = j.clone();
        v.extend([
            ("Stop", PeerRequest::Stop { job: job.clone() }),
            ("JobStatus", PeerRequest::JobStatus { job: job.clone() }),
            ("ResultManifest", PeerRequest::ResultManifest { job: job.clone() }),
            ("GetBlobs", PeerRequest::GetBlobs { job: job.clone(), hashes: vec![[1; 32]] }),
        ]);
        v
    };
    for ((name, x), (_, y)) in on(&mine.id).into_iter().zip(on(&nothing)) {
        let (x, y) = (ask(&other, &to, x).await, ask(&other, &to, y).await);
        let (x, y) = (x.expect_err(name), y.expect_err(name));
        assert_eq!(x, y, "{name} tells that the job exists");
    }
    // Neither can he take its number, nor free its power.
    assert!(ask(&other, &to, PeerRequest::Reserve { spec: mine.clone() }).await.is_err());
    let _ = ask(&other, &to, PeerRequest::Release { job: mine.id.clone() }).await;
    assert!(matches!(ask(&n, &to, PeerRequest::JobStatus { job: mine.id.clone() }).await, Ok(PeerReply::Status(JobState::Running))));
    assert_eq!(a.state().await["pcs"][0]["offer"]["free"]["threads"], 3);

    // Only ports that the job named, and only blobs with the right content.
    let e = ask(&n, &to, PeerRequest::Tunnel { job: mine.id.clone(), port: 22 }).await.unwrap_err();
    assert!(matches!(e, PsError::NotAllowed(_)), "{e}");
    let spec = raw_spec(Some(&ps_daemon::state::new_id()), "echo x");
    ask(&n, &to, PeerRequest::Reserve { spec: spec.clone() }).await.unwrap();
    let hash = *blake3::hash(b"the right content").as_bytes();
    let (r, mut io) = n.open(&to, PeerRequest::PutBlobs { job: spec.id.clone(), hashes: vec![hash] }).await.unwrap();
    assert!(matches!(r, PeerReply::Ok), "{r:?}");
    let _ = io.send_raw(b"the wrong content").await;
    let r = io.recv_reply(Duration::from_secs(30)).await;
    assert!(!matches!(r, Ok(PeerReply::Ok)), "a wrong blob was taken");
    let r = ask(&n, &to, PeerRequest::Missing { job: spec.id.clone(), hashes: vec![hash] }).await;
    assert!(matches!(&r, Ok(PeerReply::Missing(m)) if m.len() == 1), "{r:?}");
    let r = ask(&n, &to, PeerRequest::PlaceProject { job: spec.id.clone(), manifest: vec![0xff; 200] }).await;
    assert!(r.is_err(), "a broken file list was taken");

    // Signed lists that are not signed by the owner change nothing.
    let junk = ps_core::trust::Signed { signer: n.me(), bytes: vec![1, 2, 3], sig: vec![0; 64] };
    let hello = PeerRequest::Hello { rosters: vec![junk.clone(); 3], passes: vec![junk.clone()], cancels: vec![junk], facts: PcFacts::default(), person: "\u{202e}Ann\n".into(), pc_name: "x".repeat(5000), version: "9".into() };
    let _ = ask(&n, &to, hello).await;
    let s = a.state().await;
    assert_eq!(s["groups"].as_array().unwrap().len(), 1);
    assert!(!s.to_string().contains('\u{202e}') && !s.to_string().contains(&"x".repeat(500)));
    a.log_ok().await;
    for x in [n, other, stranger] {
        x.close().await;
    }
}

/// The whole way with the real private Ubuntu. Not at the same time as the real tests of ps-box:
/// both set the limit of the whole distribution. The test space is deleted at the end.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs the installed distribution Corevoy"]
async fn real_ubuntu() {
    use ps_core::traits::Spaces;
    let (mut a, mut b, _) = two_with(true).await;
    let user = PeerId(b.id().await);
    let run = tokio::spawn(async move {
        let d = b.project_dir("shop");
        std::fs::write(d.join("in.txt"), "one\n").unwrap();
        let p = b.project(&d).await;
        let sh = |c: &str| json!({ "argv": ["bash", "-c", c] });
        let id = b.job(Some(&p), "", sh("cat in.txt > out.txt; id -u; uname -s; ls /mnt/c; exit 3")).await.unwrap();
        let j = b.done(&id).await;
        let out = b.ok("job_output", json!({ "job": id })).await.to_string();
        println!("{j}\n{out}");
        assert_eq!(j["state"]["exit_code"], 3);
        assert_eq!(std::fs::read_to_string(d.join("out.txt")).unwrap(), "one\n");
        assert!(out.contains("1000") && out.contains("Linux") && out.contains("No such file"), "{out}");
        // A restart of the sharer's program does not end the job.
        let id = b.job(Some(&p), "", sh("sleep 25; echo late > late.txt")).await.unwrap();
        b.until_job(&id, "running", |j| st(j) == "running").await;
        a.kill();
        a.start().await;
        let j = b.done(&id).await;
        assert_eq!(st(&j), "done", "{j}");
        assert_eq!(std::fs::read_to_string(d.join("late.txt")).unwrap(), "late\n");
        // Lend off and "stop now" end a running job.
        let id = b.job(None, "", sh("sleep 300")).await.unwrap();
        b.until_job(&id, "running", |j| st(j) == "running").await;
        a.ok("pause", json!({ "finish": false, "until": null })).await;
        let j = b.done(&id).await;
        assert_ne!(st(&j), "done", "{j}");
    })
    .await;
    // Always clean up.
    let s = ps_box::LocalSpaces::connect(Path::new("unused")).await.unwrap();
    s.forget(&user, None).await.unwrap();
    run.unwrap();
}

/// The other PC goes away in the middle of a big copy and comes back: the copy goes on where it was.
#[tokio::test(flavor = "multi_thread")]
async fn a_cut_copy_goes_on() {
    let (mut a, mut b, _) = two().await;
    let d = b.project_dir("big");
    // Random, so it cannot be pressed together.
    let mut data = vec![0u8; 48 << 20];
    blake3::Hasher::new().update(b"big").finalize_xof().fill(&mut data);
    std::fs::write(d.join("in.bin"), &data).unwrap();
    let p = b.project(&d).await;
    let id = b.job(Some(&p), "copy /b in.bin+in.bin out.bin", json!({})).await.unwrap();
    b.until_job(&id, "copying", |j| st(j) == "copying" && j["state"]["sent_mb"].as_u64() > Some(8)).await;
    a.kill();
    let rest: u64 = walk(&a.dir.join("data").join("parts")).iter().map(|f| f.metadata().unwrap().len()).sum();
    assert!(rest > 2 << 20 && rest < data.len() as u64, "{rest}");
    b.until_job(&id, "waiting", |j| st(j) == "waiting").await;
    a.start().await;
    // Never back at the start.
    b.until_job(&id, "goes on", |j| st(j) == "copying" && j["state"]["sent_mb"].as_u64() >= Some(rest / 1_100_000) || st(j) == "running" || ended(j)).await;
    // 96 MB come back: 11 s alone in a debug build, longer beside the other tests.
    let s = b.until_in(3 * WAIT, "job ended", |s| job(s, &id).is_some_and(ended)).await;
    let j = job(&s, &id).unwrap();
    assert_eq!(j["state"]["state"], "done", "{j}");
    let out = std::fs::read(d.join("out.bin")).unwrap();
    assert!(out.len() == 2 * data.len() && out[data.len()..] == data);
    let pc = b.state().await["pcs"].as_array().unwrap().iter().find(|x| x["mine"] == false || !x["link"].is_null()).unwrap().clone();
    assert_eq!((&pc["link"]["relay"], &pc["link"]["near"]), (&json!(false), &json!(true)), "{pc}");
    assert!(pc["link"]["mbit"].as_f64() > Some(0.0), "{pc}");
    // Nothing is left behind on either PC.
    assert!(walk(&a.dir.join("data").join("parts")).is_empty() && walk(&b.dir.join("data").join("parts")).is_empty());
}
fn walk(p: &std::path::Path) -> Vec<std::path::PathBuf> {
    let it = std::fs::read_dir(p).into_iter().flatten().flatten().map(|e| e.path());
    it.flat_map(|p| if p.is_dir() { walk(&p) } else { vec![p] }).collect()
}

/// Hours in short: many rounds, each with a job and an accident at a random moment. No job may hang, no file may be wrong.
///   COREVOY_ROUNDS=200 cargo test -p ps-daemon --features fake --test flows -- --ignored --nocapture endurance
#[tokio::test(flavor = "multi_thread")]
#[ignore = "takes many minutes"]
async fn endurance() {
    let rounds: u64 = std::env::var("COREVOY_ROUNDS").ok().and_then(|r| r.parse().ok()).unwrap_or(200);
    let mut seed: u64 = std::env::var("COREVOY_SEED").ok().and_then(|r| r.parse().ok()).unwrap_or(7);
    let mut dice = move |n: u64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed % n
    };
    let (mut a, mut b, _) = two().await;
    let ida = a.id().await;
    let d = b.project_dir("p");
    let p = b.project(&d).await;
    let mut seen = std::collections::BTreeMap::new();
    let begin = Instant::now();
    for n in 0..rounds {
        std::fs::write(d.join("in.txt"), format!("round {n}")).unwrap();
        let id = b.job(Some(&p), &format!("echo first& {} & type in.txt>out{}.txt& echo last", sleep_cmd(1 + dice(2) as u32), n % 5), json!({ "sharer": ida })).await.unwrap();
        tokio::time::sleep(Duration::from_millis(dice(3500))).await;
        let what = ["user killed", "giver killed", "user frozen", "giver frozen", "both killed", "nothing"][dice(6) as usize];
        match what {
            "user killed" => b.kill(),
            "giver killed" => a.kill(),
            "both killed" => (a.kill(), b.kill()).0,
            "nothing" => {}
            _ => {
                let pid = if what == "user frozen" { &b } else { &a }.child.as_ref().unwrap().id();
                freeze(pid, true);
                tokio::time::sleep(Duration::from_millis(1000 + dice(24_000))).await;
                freeze(pid, false);
            }
        }
        tokio::time::sleep(Duration::from_millis(dice(1500))).await;
        if a.child.is_none() {
            a.start().await;
        }
        if b.child.is_none() {
            b.start().await;
        }
        let j = b.until_in(Duration::from_secs(90), what, |s| job(s, &id).is_some_and(ended)).await;
        let j = job(&j, &id).unwrap();
        *seen.entry(format!("{what}: {}", st(j))).or_insert(0) += 1;
        if st(j) == "done" {
            assert_eq!(j["state"]["exit_code"], 0, "round {n}, {what}: {j}");
            let out = b.ok("job_output", json!({ "job": id })).await.to_string();
            assert!(["first", "last"].iter().all(|w| out.matches(w).count() == 1), "round {n}, {what}, each line once: {out}");
            assert_eq!(std::fs::read_to_string(d.join(format!("out{}.txt", n % 5))).unwrap().trim(), format!("round {n}"), "round {n}, {what}");
        } else {
            assert!(what.contains("giver") || what.contains("both"), "round {n}, {what}: {j}");
        }
        b.online(&ida).await;
        if n % 20 == 19 {
            println!("== {} rounds, {:.0} s: {seen:?}", n + 1, begin.elapsed().as_secs_f32());
        }
    }
    a.until("nothing left on the giving PC", |s| s["jobs"].as_array().unwrap().iter().all(ended)).await;
    a.log_ok().await;
    b.log_ok().await;
    println!("== {seen:?}");
}

/// Bob fills the PC of Ann, then Cid comes: he does not have to wait for the end of all of Bob's jobs.
#[tokio::test(flavor = "multi_thread")]
async fn two_people_share_one_pc_fairly() {
    let (mut a, mut b, g) = two().await;
    let mut c = Pc::new("Cid").await;
    let invite = a.ok("invite", json!({ "group": g })).await;
    pair(&mut a, &mut c, invite).await;
    c.borrow().await;
    let ida = a.id().await;
    c.online(&ida).await;
    let need = |threads: u32, ram: u64| json!({ "need": { "threads": threads, "ram_mib": ram, "vram_mib": 0, "disk_mib": 0 } });
    let running = |s: &Value, ids: &[String]| ids.iter().filter(|i| job(s, i).is_some_and(|j| st(j) == "running")).count();

    // Threads: all four are promised to Bob, three of his jobs wait. Cid still starts at once.
    let mut bobs = vec![];
    for _ in 0..5 {
        bobs.push(b.job(None, &sleep_cmd(60), need(2, 200)).await.unwrap());
    }
    b.until("two of Bob's jobs run", |s| running(s, &bobs) == 2).await;
    let mut cids = vec![];
    for _ in 0..5 {
        cids.push(c.job(None, &sleep_cmd(60), need(2, 200)).await.unwrap());
    }
    c.until("one of Cid's jobs runs", |s| running(s, &cids) == 1).await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(running(&c.state().await, &cids), 1, "not more than the fair part");
    assert_eq!(running(&b.state().await, &bobs), 2, "nothing of Bob was stopped");
    // One of Bob's ends: both have their half now, so nothing more starts.
    b.ok("stop_job", json!({ "job": bobs[0] })).await;
    b.until("one of Bob's jobs is left", |s| running(s, &bobs) == 1).await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!((running(&b.state().await, &bobs), running(&c.state().await, &cids)), (1, 1));
    for i in &bobs {
        b.ok("stop_job", json!({ "job": i })).await;
    }
    // Alone again: Cid gets everything.
    c.until("two of Cid's jobs run", |s| running(s, &cids) == 2).await;
    for i in &cids {
        c.ok("stop_job", json!({ "job": i })).await;
    }
    a.until("nothing booked", |s| s["pcs"][0]["offer"]["free"]["ram_mib"] == 4000).await;

    // RAM cannot be shared like that. The next free place goes to who has less.
    let mut bobs = vec![];
    for n in 0..5 {
        bobs.push(b.job(None, &sleep_cmd(if n == 0 { 8 } else { 60 }), need(1, 2000)).await.unwrap());
        if n < 2 {
            b.until_job(&bobs[n], "running", |j| st(j) == "running").await;
        }
    }
    let cid = c.job(None, &sleep_cmd(60), need(1, 2000)).await.unwrap();
    c.until_job(&cid, "is the next", |j| j["state"]["reason"].as_str().is_some_and(|r| r.contains("you get the next free place"))).await;
    b.until_job(&bobs[2], "says whose turn it is", |j| j["state"]["reason"].as_str().is_some_and(|r| r.contains("Cid has the next free place, then you"))).await;
    c.until_job(&cid, "running", |j| st(j) == "running").await;
    assert_eq!(running(&b.state().await, &bobs), 1, "Bob's third job waits for the next place");
    for i in &bobs {
        b.ok("stop_job", json!({ "job": i })).await;
    }
    c.ok("stop_job", json!({ "job": cid })).await;
    // The lender pauses: Cid reads its reason, not that Bob's PC lends nothing anyway.
    a.ok("pause", json!({ "finish": true, "until": null })).await;
    let late = c.job(None, &sleep_cmd(60), need(1, 200)).await.unwrap();
    c.until_job(&late, "reads the reason of the lender", |j| j["state"]["reason"].as_str().is_some_and(|r| r.contains("Sharing is paused"))).await;
    c.ok("stop_job", json!({ "job": late })).await;
    a.log_ok().await;
}

fn put_away(p: &Path) -> String {
    p.to_str().unwrap().to_string()
}
/// Direct use is for the own PCs only, off at first, and ends at once when it is turned off.
#[tokio::test(flavor = "multi_thread")]
async fn direct_use_only_of_own_pcs() {
    // Someone else's PC: neither side can do it.
    let (mut a, mut b, _) = two().await;
    let (ida, idb) = (a.id().await, b.id().await);
    let no = a.call("direct_on", json!({ "peer": idb, "agents": false })).await.unwrap_err();
    assert!(no.to_string().contains("own PCs"), "{no}");
    assert!(b.call("direct_hello", json!({ "peer": ida, "agent": false })).await.is_err());
    assert!(b.call("direct_run", json!({ "peer": ida, "command": "echo hi", "folder": null, "cols": 80, "rows": 24, "agent": false })).await.is_err());

    // Now both are PCs of the same person.
    let g = a.ok("create_group", json!({ "name": "My PCs", "personal": true })).await["id"].as_str().unwrap().to_string();
    let link = a.ok("invite", json!({ "group": g })).await["link"].clone();
    let view = b.ok("join", json!({ "code_or_link": link })).await;
    let s = a.until("asked", |s| s["pairs"].as_array().unwrap().iter().any(|p| p["state"] == "compare" && p["mine_to_approve"] == true)).await;
    let mine = s["pairs"].as_array().unwrap().iter().find(|p| p["state"] == "compare").unwrap()["id"].clone();
    a.ok("approve_pair", json!({ "pair": mine, "yes": true })).await;
    b.until("approved", |s| s["pairs"].as_array().unwrap().iter().any(|p| p["id"] == view["id"] && p["state"] == "approved")).await;

    // Off at first. It does not need sharing, and it does not come from sharing.
    let off = b.call("direct_hello", json!({ "peer": ida, "agent": false })).await.unwrap_err();
    assert!(off.to_string().contains("off there"), "{off}");
    a.ok("direct_on", json!({ "peer": idb, "agents": false })).await;
    let hi = b.ok("direct_hello", json!({ "peer": ida, "agent": false })).await;
    assert!(Path::new(hi["home"].as_str().unwrap()).is_dir(), "{hi}");
    assert_eq!(hi["agents"], false);
    // Only this way round.
    assert!(a.call("direct_hello", json!({ "peer": idb, "agent": false })).await.is_err());
    // Agents need their own yes.
    let no = b.call("direct_list", json!({ "peer": ida, "path": null, "agent": true })).await.unwrap_err();
    assert!(no.to_string().contains("AI agents"), "{no}");

    // A command, with its code.
    let run = |c: &str| json!({ "peer": ida, "command": c, "folder": null, "cols": 80, "rows": 24, "agent": false });
    let id = b.ok("direct_run", run("echo direct-works; exit 7")).await;
    let used = |s: &Value, id: &Value| s["direct"]["uses"].as_array().unwrap().iter().find(|u| u["id"] == *id).cloned();
    let s = b.until("the command ended", |s| used(s, &id).is_some_and(|u| !u["ended"].is_null())).await;
    assert_eq!(used(&s, &id).unwrap()["code"], 7);
    assert!(b.ok("job_output", json!({ "job": id })).await.to_string().contains("direct-works"));
    for p in [&mut a, &mut b] {
        p.logged("access", "echo direct-works").await;
    }

    // Turning it off ends what is open, at once.
    let id = b.ok("direct_run", run("ping -n 60 127.0.0.1")).await;
    a.until("in use", |s| s["direct"]["uses"].as_array().unwrap().iter().any(|u| u["here"] == true && u["ended"].is_null())).await;
    let start = Instant::now();
    a.ok("direct_off", json!({})).await;
    let s = b.until("it ended", |s| used(s, &id).is_some_and(|u| !u["ended"].is_null())).await;
    assert!(start.elapsed() < Duration::from_secs(8), "{:?}", start.elapsed());
    assert!(used(&s, &id).unwrap()["why"].as_str().unwrap().contains("turned off"));
    assert!(b.call("direct_run", run("echo hi")).await.is_err());

    // Stop from both sides.
    a.ok("direct_on", json!({ "peer": idb, "agents": true })).await;
    b.ok("direct_list", json!({ "peer": ida, "path": null, "agent": true })).await;
    let id = b.ok("direct_run", run("ping -n 60 127.0.0.1")).await;
    b.ok("direct_stop", json!({ "id": id })).await;
    a.until("nothing is open", |s| s["direct"]["uses"].as_array().unwrap().iter().all(|u| !u["ended"].is_null())).await;
    let id = b.ok("direct_run", run("ping -n 60 127.0.0.1")).await;
    let s = a.until("open", |s| s["direct"]["uses"].as_array().unwrap().iter().any(|u| u["ended"].is_null())).await;
    let there = s["direct"]["uses"].as_array().unwrap().iter().find(|u| u["ended"].is_null()).unwrap()["id"].clone();
    a.ok("direct_stop", json!({ "id": there })).await;
    b.until("stopped there", |s| used(s, &id).is_some_and(|u| u["why"].as_str().is_some_and(|w| w.contains("Stopped")))).await;

    // No longer my PC: over, also after it comes back.
    let id = b.ok("direct_run", run("ping -n 60 127.0.0.1")).await;
    a.ok("remove_member", json!({ "group": g, "peer": idb })).await;
    let s = a.until("the permission is gone", |s| s["direct"]["allowed"].is_null()).await;
    assert!(s["direct"]["allowed"].is_null());
    b.until("it ended", |s| used(s, &id).is_none_or(|u| !u["ended"].is_null())).await;
    assert!(b.call("direct_hello", json!({ "peer": ida, "agent": false })).await.is_err());
    a.log_ok().await;
    b.log_ok().await;
}
/// Files go both ways as they are, and nothing is replaced without a yes. Closing the window closes the terminal.
#[tokio::test(flavor = "multi_thread")]
async fn direct_use_files_and_terminal() {
    let (mut a, mut b) = tokio::join!(Pc::new("Ann"), Pc::new("Ann"));
    let g = a.ok("create_group", json!({ "name": "My PCs", "personal": true })).await["id"].clone();
    let invite = a.ok("invite", json!({ "group": g })).await;
    pair(&mut a, &mut b, invite).await;
    let (ida, idb) = (a.id().await, b.id().await);
    a.ok("direct_on", json!({ "peer": idb, "agents": false })).await;
    let (there, here) = (a.project_dir("there"), b.project_dir("here"));
    let big: Vec<u8> = (0..5_000_000u32).map(|i| (i.wrapping_mul(31) >> 3) as u8).collect();
    std::fs::write(here.join("big.bin"), &big).unwrap();
    let put = |replace: bool| json!({ "peer": ida, "path": put_away(&here.join("big.bin")), "folder": put_away(&there), "replace": replace, "agent": false });
    assert_eq!(b.ok("direct_put", put(false)).await, true);
    assert_eq!(std::fs::read(there.join("big.bin")).unwrap(), big);
    std::fs::write(there.join("big.bin"), "changed there").unwrap();
    assert_eq!(b.ok("direct_put", put(false)).await, false);
    assert_eq!(std::fs::read(there.join("big.bin")).unwrap(), b"changed there");
    assert_eq!(b.ok("direct_put", put(true)).await, true);
    assert_eq!(std::fs::read(there.join("big.bin")).unwrap(), big);

    let list = b.ok("direct_list", json!({ "peer": ida, "path": put_away(&there), "agent": false })).await;
    assert_eq!((list["items"][0]["name"].clone(), list["items"][0]["size"].clone()), (json!("big.bin"), json!(5_000_000)));
    let get = json!({ "peer": ida, "path": list["items"][0]["path"], "to": put_away(&here), "agent": false });
    let got = b.ok("direct_get", get).await;
    assert_eq!(got, put_away(&here.join("big (1).bin")));
    assert_eq!(std::fs::read(here.join("big (1).bin")).unwrap(), big);
    for (d, n) in [(&there, 1), (&here, 2)] {
        assert_eq!(std::fs::read_dir(d).unwrap().count(), n, "no part files stay behind");
    }
    assert!(b.call("direct_get", json!({ "peer": ida, "path": put_away(&there), "to": null, "agent": false })).await.is_err());
    for p in [&mut a, &mut b] {
        p.logged("file", "big.bin").await;
    }

    // A terminal: typing works, and it ends with the window that opened it.
    let mut window = Conn::open(&b.name).await;
    let id = window.try_call("direct_run", json!({ "peer": ida, "command": null, "folder": put_away(&there), "cols": 80, "rows": 24, "agent": false })).await.unwrap();
    // Windows asks the terminal where its cursor is and waits; a real window answers by itself.
    window.try_call("job_input", json!({ "job": id, "data": "\u{1b}[1;1R" })).await.unwrap();
    window.try_call("resize_job", json!({ "job": id, "cols": 90, "rows": 25 })).await.unwrap();
    window.try_call("job_input", json!({ "job": id, "data": "echo typed-$(1+1)\r" })).await.unwrap();
    let start = Instant::now();
    while !b.ok("job_output", json!({ "job": id })).await.to_string().contains("typed-2") {
        assert!(start.elapsed() < WAIT, "{}", b.ok("job_output", json!({ "job": id })).await);
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    drop(window);
    a.until("the terminal closed", |s| s["direct"]["uses"].as_array().unwrap().iter().all(|u| !u["ended"].is_null())).await;
}
