//! Starting, finding and stopping jobs. Each job has its own supervisor (`supervise.rs`), so it
//! goes on when `serve` or the Windows side restarts.
//!
//! `/var/lib/corevoy/jobs/<user>/<job>/`: `meta.json`, `state.json`, `lock` (held while the
//! supervisor lives), `out-*`. Text with secrets (environment) is only in RAM, for a moment.
use super::{space::Space, sys::*};
use ps_core::types::*;
use ps_guest::{check, follow::Tick, mux::{Mux, Stream}, outlog, proto::{Msg, Req, Resp}};
use serde::{Deserialize, Serialize};
use std::{fs, path::{Path, PathBuf}, time::Duration};
use tokio::net::UnixStream;

const KEEP: usize = 50;
const RUNNING: usize = 32;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Meta { pub started: u64, pub project: Option<ProjectId>, pub ports: Vec<u16> }

#[derive(Clone)]
pub struct Job { pub space: Space, pub id: JobId, pub dir: PathBuf }
impl Job {
    pub fn new(s: &Space, id: &JobId) -> Result<Self> { check::job(id)?; Ok(Self { space: s.clone(), id: id.clone(), dir: s.jobs().join(&id.0) }) }
    pub fn unit(&self) -> String { format!("corevoy-job-{}-{}.service", self.space.short, self.id.0) }
    pub fn sock(&self) -> PathBuf { Path::new(PRIVATE).join(format!("{}-{}.sock", self.space.short, self.id.0)) }
    pub fn spec_file(&self) -> PathBuf { Path::new(PRIVATE).join(format!("{}-{}.spec", self.space.short, self.id.0)) }
    fn known(self) -> Result<Self> { if self.dir.join("meta.json").is_file() { Ok(self) } else { Err(PsError::NotFound("This job is not known here.".into())) } }
    pub fn meta(&self) -> Result<Meta> { load_json(&self.dir.join("meta.json"))?.ok_or_else(|| PsError::NotFound("This job is not known here.".into())) }
    /// The state on disk. A job whose supervisor is gone without an end state was cut off.
    pub fn state(&self) -> Result<JobState> {
        let f = self.dir.join("state.json");
        let st = load_json::<JobState>(&f)?.unwrap_or(JobState::Waiting { reason: "Starting.".into() });
        if st.ended() { return Ok(st); }
        match lock(&self.dir.join("lock"), false)? {
            None => Ok(st),
            Some(_held) => {
                // Read again: the supervisor may have written the end just before it left.
                if let Some(st) = load_json::<JobState>(&f)?.filter(JobState::ended) { return Ok(st); }
                // The start is on its way: the supervisor takes the lock, then this file.
                if self.spec_file().exists() { return Ok(st); }
                let st = JobState::Stopped { message: "The job was ended because the private Ubuntu on the sharing PC was stopped or restarted, or a part of it failed. You can start it again.".into() };
                save_json(&f, &st)?;
                Ok(st)
            }
        }
    }
}
pub fn get(s: &Space, id: &JobId) -> Result<Job> { Job::new(s, id)?.known() }
pub fn all(s: &Space) -> Vec<Job> {
    fs::read_dir(s.jobs()).into_iter().flatten().flatten().filter_map(|e| Job::new(s, &JobId(e.file_name().to_str()?.into())).ok()?.known().ok()).collect()
}
/// Forgets the oldest ended jobs.
pub fn prune(s: &Space) {
    let mut v: Vec<(u64, Job)> = all(s).into_iter().filter(|j| j.state().is_ok_and(|s| s.ended())).map(|j| (j.meta().map_or(0, |m| m.started), j)).collect();
    v.sort_by_key(|x| std::cmp::Reverse(x.0));
    for (_, j) in v.into_iter().skip(KEEP) { let _ = fs::remove_dir_all(j.dir); }
}

pub async fn start(s: &Space, spec: &JobSpec) -> Result<()> {
    check::spec(spec)?;
    dir(s.jobs(), 0o700)?;
    prune(s);
    if all(s).iter().filter(|j| j.state().is_ok_and(|s| !s.ended())).count() >= RUNNING { return Err(PsError::NoRoom("Too many jobs run in this space.".into())); }
    let j = Job::new(s, &spec.id)?;
    match fs::create_dir(&j.dir) {
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => return Err(PsError::BadInput("This job was started before.".into())),
        r => r.map_err(int)?,
    }
    let r = async {
        save_json(&j.spec_file(), spec)?;
        save_json(&j.dir.join("meta.json"), &Meta { started: now(), project: spec.project.clone(), ports: spec.ports.clone() })?;
        // Returns when the supervisor says that the program runs (or has ended).
        run("/usr/bin/systemd-run", &["--quiet", "--collect", &format!("--unit={}", j.unit()), &format!("--slice={}", s.slice()), "--property=Type=notify", "--property=NotifyAccess=main", "--property=Delegate=yes",
            "--property=TimeoutStartSec=60", "--property=TimeoutStopSec=15", "--property=LimitCORE=0", "--property=OOMScoreAdjust=-900", "--property=TasksMax=infinity",
            // The second network wall closes localhost for everything in our slice. Programs of a job have a
            // localhost of their own (their container's), which must work; the shared one stays closed by the first wall.
            "--property=IPAddressAllow=127.0.0.0/8", "--property=IPAddressAllow=::1/128", "--", SELF, "supervise", &s.short, &j.id.0], None, 90).await
    }.await;
    let _ = fs::remove_file(j.spec_file());
    if let Err(e) = r {
        // A program that ends at once can be over before systemd looks.
        if j.state().is_ok_and(|s| s.ended()) && load_json::<JobState>(&j.dir.join("state.json"))?.is_some_and(|s| !matches!(s, JobState::Stopped { .. })) { return Ok(()); }
        let _ = fs::remove_dir_all(&j.dir);
        return Err(PsError::NotReady(format!("The job could not be started: {e}")));
    }
    Ok(())
}

/// Passes a request on to another of our processes and all messages both ways.
pub async fn pass(m: &Mux, req: Req, st: Stream) -> Result<()> { join(st, m.open(req)?).await; Ok(()) }
async fn join(caller: Stream, other: Stream) {
    let Stream { tx: ctx, rx: mut crx } = caller;
    let Stream { tx: dtx, rx: mut drx } = other;
    let up = async { while let Some(m) = crx.recv().await { if dtx.send(m).await.is_err() { break; } } };
    let down = async { while let Some(m) = drx.recv().await { if ctx.send(m).await.is_err() { break; } } };
    tokio::pin!(up, down);
    // The answer decides the end; the caller may finish sending long before.
    tokio::select! { () = &mut down => {}, () = async { (&mut up).await; ctx.closed().await } => {} }
}
async fn supervisor(j: &Job) -> Result<Mux> {
    let s = UnixStream::connect(j.sock()).await.map_err(|_| PsError::NotReady("The job is ending.".into()))?;
    let (r, w) = s.into_split();
    Ok(Mux::start(r, w).0)
}

pub async fn attach(j: Job, from: u64, st: Stream) -> Result<()> {
    // More tries: the job may end between the look and the connection.
    for _ in 0..50 {
        let state = j.state()?;
        if state.ended() {
            let total = outlog::end(&j.dir).map_err(int)?;
            if from > total { return Err(PsError::BadInput("There is not so much output.".into())); }
            st.tx.reply(Ok(Resp::Ok)).await?;
            let t = tokio::sync::watch::Sender::new(Tick { total, state });
            return ps_guest::follow::follow(&j.dir, from, t.subscribe(), &ps_guest::follow::Sink::Mux(st.tx)).await;
        }
        if let Ok(m) = supervisor(&j).await {
            if let Ok(mut other) = m.open(Req::Attach { user: PeerId(String::new()), job: j.id.clone(), from }) {
                // No answer = the job ended just now; then its files tell the rest.
                if let Some(first) = other.rx.recv().await {
                    st.tx.send(first).await?;
                    join(st, other).await;
                    m.close();
                    return Ok(());
                }
            }
            m.close();
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Err(PsError::NotReady("The job does not answer.".into()))
}
/// Asks nicely, then ends the whole group after 10 seconds.
pub async fn stop(j: &Job) -> Result<()> {
    if j.state()?.ended() { return Ok(()); }
    let ask = async {
        let m = supervisor(j).await?;
        let mut st = m.open(Req::Stop { user: PeerId(String::new()), job: j.id.clone() })?;
        let r = match st.rx.recv().await { Some(Msg::Reply(r)) => r.map(|_| ()), _ => Err(int("no answer")) };
        m.close();
        r
    };
    let _ = tokio::time::timeout(Duration::from_secs(20), ask).await;
    if !j.state()?.ended() {
        // The supervisor hangs or is gone: systemd ends the group.
        let _ = run("/usr/bin/systemctl", &["kill", "--kill-whom=all", "--signal=KILL", &j.unit()], None, 20).await;
        for _ in 0..50 { if j.state()?.ended() { break; } tokio::time::sleep(Duration::from_millis(100)).await; }
    }
    if j.state()?.ended() { Ok(()) } else { Err(int("The job did not stop.")) }
}

/// WSL ends a distribution some seconds after the last program started from Windows is gone, even
/// when services run. This small process stays while jobs run, also when the Windows side restarts.
pub fn keep_alive() -> Result<()> {
    let _ = rustix::process::setsid();
    let Some(_one) = lock(&Path::new(PRIVATE).join("keepalive"), false)? else { return Ok(()) };
    let mut quiet = 0;
    while quiet < 4 {
        std::thread::sleep(Duration::from_secs(5));
        let busy = fs::read_dir(PRIVATE).map_err(int)?.flatten().any(|e| e.path().extension().is_some_and(|x| x == "sock") && std::os::unix::net::UnixStream::connect(e.path()).is_ok());
        quiet = if busy { 0 } else { quiet + 1 };
    }
    Ok(())
}
