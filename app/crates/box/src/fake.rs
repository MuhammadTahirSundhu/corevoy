//! Spaces without walls, for tests on any PC: each program is a child process in a folder.
//! Limits are kept but not enforced, `interactive` jobs get pipes instead of a terminal.
use crate::io::proc;
use async_trait::async_trait;
use ps_core::{peer::StreamFrame, traits::*, types::*};
use ps_files::{path, BlobStore, Manifest};
use ps_guest::{check, follow::{follow, Sink, Tick}, outlog::{Kind, Writer}};
use std::{collections::{BTreeSet, HashMap}, fs, path::{Path, PathBuf}, process::Stdio, sync::{Arc, Mutex, MutexGuard, PoisonError}, time::Duration};
use tokio::{io::{AsyncRead, AsyncReadExt, AsyncWriteExt}, net::TcpStream, process::Command, sync::{mpsc, watch}};

struct Job { spec: JobSpec, dir: PathBuf, tick: watch::Sender<Tick>, input: mpsc::Sender<StreamFrame>, stop: watch::Sender<bool> }
#[derive(Default)]
struct Inner { limits: HashMap<PeerId, SpaceLimits>, jobs: HashMap<(PeerId, JobId), Arc<Job>> }
pub struct FakeSpaces { root: PathBuf, inner: Mutex<Inner> }

fn err(e: impl std::fmt::Display) -> PsError { PsError::Internal(e.to_string()) }

impl FakeSpaces {
    pub async fn open(root: &Path) -> Result<Arc<Self>> {
        fs::create_dir_all(root).map_err(err)?;
        // Output of jobs from before: those jobs are not known any more.
        for d in fs::read_dir(root).map_err(err)?.flatten() { let _ = fs::remove_dir_all(d.path().join("jobs")); }
        Ok(Arc::new(Self { root: root.into(), inner: Mutex::default() }))
    }
    fn lock(&self) -> MutexGuard<'_, Inner> { self.inner.lock().unwrap_or_else(PoisonError::into_inner) }
    /// Who has a space, also from before a restart.
    fn peers(&self) -> Vec<(PeerId, SpaceUse)> {
        fs::read_dir(&self.root).into_iter().flatten().flatten().filter_map(|d| Some((PeerId(fs::read_to_string(d.path().join("peer")).ok()?), SpaceUse::default()))).collect()
    }
    /// The folder of a user; only after `ensure`.
    fn home(&self, u: &PeerId) -> Result<PathBuf> {
        let d = self.root.join(check::short(u)?);
        if d.join("home").is_dir() { Ok(d) } else { Err(PsError::NotFound("This user has no space here.".into())) }
    }
    fn blobs(&self, u: &PeerId) -> Result<BlobStore> { BlobStore::open(self.home(u)?.join("blobs")) }
    fn project(&self, u: &PeerId, p: &ProjectId) -> Result<PathBuf> { check::project(p)?; Ok(self.home(u)?.join("home/projects").join(&p.0)) }
    fn job(&self, u: &PeerId, j: &JobId) -> Result<Arc<Job>> {
        self.lock().jobs.get(&(u.clone(), j.clone())).cloned().ok_or_else(|| PsError::NotFound("This job is not known here.".into()))
    }
    /// For tests: what was set last.
    pub fn limits(&self, u: &PeerId) -> Option<SpaceLimits> { self.lock().limits.get(u).cloned() }
}

/// The folder a job starts in; made when missing. A link or a file in the way is refused.
fn folder(mut d: PathBuf, cwd: &str) -> Result<PathBuf> {
    if !d.is_dir() { return Err(PsError::NotFound("This project is not in the space.".into())); }
    for c in cwd.split('/').filter(|c| !c.is_empty()) {
        d.push(c);
        match fs::symlink_metadata(&d) {
            Ok(m) if m.is_dir() && !m.file_type().is_symlink() => {}
            Ok(_) => return Err(PsError::BadInput(format!("The job cannot start in \"{cwd}\": \"{c}\" is a link or a file, not a folder."))),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => fs::create_dir(&d).map_err(err)?,
            Err(e) => return Err(err(e)),
        }
    }
    Ok(d)
}

fn place(root: &Path, m: &Manifest, blobs: &BlobStore) -> Result<()> {
    fs::create_dir_all(root).map_err(err)?;
    let mut dirs = vec![(root.to_path_buf(), String::new())];
    while let Some((d, rel)) = dirs.pop() {
        for e in fs::read_dir(&d).map_err(err)?.flatten() {
            let Ok(name) = e.file_name().into_string() else { continue };
            let p = if rel.is_empty() { name.clone() } else { format!("{rel}/{name}") };
            if e.file_type().map_err(err)?.is_dir() {
                if !path::skipped_dir(&name) { dirs.push((e.path(), p)); }
            } else if !m.files.contains_key(&p) && !m.left_out.contains(&p) { fs::remove_file(e.path()).map_err(err)?; }
        }
    }
    for (p, f) in &m.files {
        let to = root.join(p);
        if let Some(d) = to.parent() { fs::create_dir_all(d).map_err(err)?; }
        fs::write(to, blobs.get(&f.hash)?).map_err(err)?;
    }
    Ok(())
}

#[async_trait]
impl Spaces for FakeSpaces {
    async fn ready(&self) -> Result<String> { Ok("Test spaces (no walls)".into()) }
    async fn ensure(&self, u: &PeerId, l: &SpaceLimits) -> Result<()> {
        // For tests: a PC whose spaces do not start.
        if self.root.join("no-start").exists() { return Err(PsError::NotReady(format!("{SPACE_FAULT}: pasta failed"))); }
        fs::create_dir_all(self.root.join(check::short(u)?).join("home/projects")).map_err(err)?;
        fs::write(self.home(u)?.join("peer"), &u.0).map_err(err)?;
        self.lock().limits.insert(u.clone(), l.clone());
        Ok(())
    }
    async fn set_limits(&self, u: &PeerId, l: &SpaceLimits) -> Result<()> { self.home(u)?; self.lock().limits.insert(u.clone(), l.clone()); Ok(()) }
    async fn set_total(&self, _: &Power) -> Result<()> { Ok(()) }
    async fn missing_blobs(&self, u: &PeerId, hashes: &[[u8; 32]]) -> Result<Vec<[u8; 32]>> {
        let b = self.blobs(u)?;
        Ok(hashes.iter().filter(|h| !b.has(h)).copied().collect())
    }
    async fn put_blob(&self, u: &PeerId, hash: [u8; 32], data: Vec<u8>) -> Result<()> { self.blobs(u)?.put_checked(&hash, &data) }
    async fn get_blob(&self, u: &PeerId, hash: [u8; 32]) -> Result<Vec<u8>> { self.blobs(u)?.get(&hash) }
    async fn place(&self, u: &PeerId, p: &ProjectId, manifest: &[u8]) -> Result<()> { place(&self.project(u, p)?, &Manifest::decode(manifest)?, &self.blobs(u)?) }
    async fn manifest(&self, u: &PeerId, p: &ProjectId) -> Result<Vec<u8>> {
        let (dir, blobs) = (self.project(u, p)?, self.blobs(u)?);
        let mut m = ps_files::scan(&dir, true, None)?.manifest;
        for (p, f) in &mut m.files { if !blobs.has(&f.hash) { f.hash = blobs.put_file(&dir.join(p))?; f.size = blobs.len_of(&f.hash).unwrap_or(f.size); } }
        m.encode()
    }
    async fn start(&self, u: &PeerId, spec: &JobSpec) -> Result<()> {
        check::spec(spec)?;
        // For the tests: a moment in which the job is asked for but not known here yet.
        if spec.name == "slow start" { tokio::time::sleep(Duration::from_secs(3)).await; }
        let home = self.home(u)?;
        let key = (u.clone(), spec.id.clone());
        if self.lock().jobs.contains_key(&key) { return Err(PsError::BadInput("This job was started before.".into())); }
        let cwd = match &spec.project { Some(p) => folder(self.project(u, p)?, &spec.cwd)?, None => home.join("home") };
        if !cwd.is_dir() { return Err(PsError::NotFound("The folder of the job is not there.".into())); }
        let dir = home.join("jobs").join(&spec.id.0);
        fs::create_dir_all(&dir).map_err(err)?;
        let log = Arc::new(Mutex::new(Writer::create(&dir).map_err(err)?));
        let mut c = Command::new(&spec.argv[0]);
        c.args(&spec.argv[1..]).envs(spec.env.iter().map(|(k, v)| (k, v))).current_dir(&cwd).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
        #[cfg(unix)]
        c.process_group(0);
        let tick = watch::Sender::new(Tick { total: 0, state: JobState::Running });
        let (input, mut input_rx) = mpsc::channel::<StreamFrame>(16);
        let stop = watch::Sender::new(false);
        let job = Arc::new(Job { spec: spec.clone(), dir, tick, input, stop });
        let mut child = match c.spawn() {
            Ok(c) => c,
            Err(e) => {
                let code = if e.kind() == std::io::ErrorKind::NotFound { 127 } else { 126 };
                job.tick.send_modify(|t| t.state = JobState::Failed { exit_code: Some(code), message: "The command was not found or cannot run.".into() });
                self.lock().jobs.insert(key, job);
                return Ok(());
            }
        };
        let group = group::Group::new(&child)?;
        self.lock().jobs.insert(key, job.clone());
        let pump = |r: Option<Box<dyn AsyncRead + Unpin + Send>>, kind: Kind| {
            let (log, job) = (log.clone(), job.clone());
            tokio::spawn(async move {
                let Some(mut r) = r else { return };
                let mut b = vec![0u8; 32 << 10];
                while let Ok(n @ 1..) = r.read(&mut b).await {
                    let total = { let mut l = log.lock().unwrap_or_else(PoisonError::into_inner); let _ = l.add(kind, &b[..n]); l.total() };
                    job.tick.send_modify(|t| t.total = t.total.max(total));
                }
            })
        };
        let pumps = [pump(child.stdout.take().map(|r| Box::new(r) as _), Kind::Out), pump(child.stderr.take().map(|r| Box::new(r) as _), Kind::Err)];
        let mut stdin = child.stdin.take();
        tokio::spawn(async move {
            while let Some(f) = input_rx.recv().await {
                match f { StreamFrame::In(b) => if let Some(s) = &mut stdin { let _ = s.write_all(&b).await; let _ = s.flush().await; }, StreamFrame::InEnd => stdin = None, _ => {} }
            }
        });
        tokio::spawn(async move {
            let mut stop = job.stop.subscribe();
            let ended = tokio::select! { r = child.wait() => Some(r), _ = async { let _ = stop.wait_for(|s| *s).await; } => None };
            let state = match ended {
                Some(r) => match r.ok().and_then(|s| s.code()) { Some(exit_code) => JobState::Done { exit_code }, None => JobState::Failed { exit_code: None, message: "The program was ended by the system.".into() } },
                None => { group.end(); let _ = child.wait().await; JobState::Stopped { message: "Stopped on request.".into() } }
            };
            // The whole group ends with the job; then the pipes close too.
            group.end();
            for p in pumps { let _ = tokio::time::timeout(Duration::from_secs(5), p).await; }
            job.tick.send_modify(|t| t.state = state);
        });
        Ok(())
    }
    async fn attach(&self, u: &PeerId, j: &JobId, from: u64) -> Result<Proc> {
        let job = self.job(u, j)?;
        let (p, mut input, out) = proc();
        let to = job.input.clone();
        tokio::spawn(async move { while let Some(f) = input.recv().await { if to.send(f).await.is_err() { break; } } });
        tokio::spawn(async move { let _ = follow(&job.dir, from, job.tick.subscribe(), &Sink::Chan(out)).await; });
        Ok(p)
    }
    async fn stop(&self, u: &PeerId, j: &JobId) -> Result<()> {
        let job = self.job(u, j)?;
        job.stop.send_replace(true);
        let mut t = job.tick.subscribe();
        let done = tokio::time::timeout(Duration::from_secs(15), t.wait_for(|t| t.state.ended())).await.is_ok_and(|r| r.is_ok());
        if done { Ok(()) } else { Err(PsError::Internal("The job did not stop.".into())) }
    }
    async fn status(&self, u: &PeerId, j: &JobId) -> Result<JobState> { Ok(self.job(u, j)?.tick.borrow().state.clone()) }
    async fn tunnel(&self, u: &PeerId, j: &JobId, port: u16) -> Result<Proc> {
        let job = self.job(u, j)?;
        if !job.spec.ports.contains(&port) { return Err(PsError::NotAllowed("This port was not asked for when the job started.".into())); }
        if job.tick.borrow().state.ended() { return Err(PsError::NotFound("The job has ended.".into())); }
        let s = TcpStream::connect(("127.0.0.1", port)).await.map_err(|_| PsError::NotReachable(format!("Nothing answers on port {port} in the space.")))?;
        let (p, mut input, out) = proc();
        let (mut r, mut w) = s.into_split();
        let up = tokio::spawn(async move {
            while let Some(f) = input.recv().await { match f { StreamFrame::In(b) => if w.write_all(&b).await.is_err() { break }, StreamFrame::InEnd => { let _ = w.shutdown().await; } _ => {} } }
        });
        tokio::spawn(async move {
            let mut b = vec![0u8; 32 << 10];
            while let Ok(n @ 1..) = r.read(&mut b).await { if out.send(StreamFrame::Out(b[..n].to_vec())).await.is_err() { break; } }
            let _ = out.send(StreamFrame::Exit(0)).await;
            up.abort();
        });
        Ok(p)
    }
    async fn usage(&self) -> Result<Vec<(PeerId, SpaceUse)>> { Ok(self.peers()) }
    async fn jobs(&self) -> Result<Vec<(PeerId, JobId)>> { Ok(self.lock().jobs.iter().filter(|(_, j)| !j.tick.borrow().state.ended()).map(|(k, _)| k.clone()).collect()) }
    async fn wipe_secrets(&self, u: &PeerId) -> Result<()> {
        let h = self.home(u)?.join("home");
        for d in [".claude", ".codex", ".ssh"] { let _ = fs::remove_dir_all(h.join(d)); }
        for f in [".claude.json", ".git-credentials"] { let _ = fs::remove_file(h.join(f)); }
        Ok(())
    }
    async fn forget(&self, u: &PeerId, project: Option<&ProjectId>) -> Result<()> {
        // Nothing to delete is fine.
        let Ok(home) = self.home(u) else { return Ok(()) };
        let jobs: Vec<JobId> = self.lock().jobs.iter().filter(|((p, _), j)| p == u && (project.is_none() || j.spec.project.as_ref() == project)).map(|((_, j), _)| j.clone()).collect();
        for j in &jobs { self.stop(u, j).await?; }
        let dir = match project { Some(p) => self.project(u, p)?, None => home };
        if dir.exists() { fs::remove_dir_all(dir).map_err(err)?; }
        let mut l = self.lock();
        for j in jobs { l.jobs.remove(&(u.clone(), j)); }
        if project.is_none() { l.limits.remove(u); }
        Ok(())
    }
    async fn clean(&self) -> Result<u64> {
        let users: Vec<PeerId> = self.lock().limits.keys().cloned().collect();
        let mut n = 0;
        for u in users { n += self.blobs(&u)?.prune(&BTreeSet::new())?; }
        Ok(n)
    }
}

/// The programs of a job have a group of their own and end together.
#[cfg(unix)]
mod group {
    use super::err;
    use ps_core::types::Result;
    pub struct Group(u32);
    impl Group {
        pub fn new(c: &tokio::process::Child) -> Result<Self> { c.id().map(Self).ok_or_else(|| err("The program ended at once.")) }
        pub fn end(&self) { let _ = std::process::Command::new("kill").args(["-KILL", "--", &format!("-{}", self.0)]).stderr(std::process::Stdio::null()).status(); }
    }
}

/// A Windows job object: all child programs end together, also when this process dies.
#[cfg(windows)]
mod group {
    #![allow(unsafe_code)] // Windows calls with plain values; the handle belongs to `Group`.
    use super::err;
    use ps_core::types::Result;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Win32::System::JobObjects::*;
    pub struct Group(OwnedHandle);
    impl Group {
        pub fn new(c: &tokio::process::Child) -> Result<Self> {
            let p = c.raw_handle().ok_or_else(|| err("The program ended at once."))?;
            // SAFETY: a new handle that only we own; the struct is zeroed as Windows asks and lives during the call.
            unsafe {
                let h = CreateJobObjectW(std::ptr::null(), std::ptr::null());
                if h.is_null() { return Err(err(std::io::Error::last_os_error())); }
                let g = Self(OwnedHandle::from_raw_handle(h));
                let mut i: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
                i.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                let ok = SetInformationJobObject(h, JobObjectExtendedLimitInformation, (&raw const i).cast(), size_of_val(&i) as u32) != 0 && AssignProcessToJobObject(h, p) != 0;
                if ok { Ok(g) } else { Err(err(std::io::Error::last_os_error())) }
            }
        }
        // SAFETY: the handle is ours and open.
        pub fn end(&self) { unsafe { TerminateJobObject(self.0.as_raw_handle(), 1); } }
    }
}
