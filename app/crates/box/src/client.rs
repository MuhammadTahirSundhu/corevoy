//! Talks to the helper that keeps the spaces. Where the helper is, `place` knows.
use crate::{io::proc, place};
use async_trait::async_trait;
use ps_core::{peer::StreamFrame, traits::*, types::*};
use ps_guest::{check, mux::{gone, Mux, Stream}, proto::*};
use std::{net::{IpAddr, UdpSocket}, path::Path, sync::{atomic::{AtomicBool, Ordering}, Arc}, time::Duration};
use tokio::{process::Child, sync::{mpsc, Mutex}, time::{sleep, timeout, Instant}};

pub type Progress = mpsc::Sender<(String, u8)>;
fn int(e: impl std::fmt::Display) -> PsError { PsError::Internal(e.to_string()) }

pub struct Link { pub mux: Mux, pub _child: Option<Child> }
/// The place works, but a newer one can be made.
pub static OLD: AtomicBool = AtomicBool::new(false);
/// The closed spaces of this PC.
pub struct LocalSpaces(Arc<Conn>);
struct Conn { link: Mutex<Option<Link>> }

impl LocalSpaces {
    /// Installs or updates. Can be run again after any stop: finished steps are skipped. `disk` ("D:")
    /// counts only while nothing is installed: the place is never moved.
    pub async fn install(data: &Path, disk: Option<&str>, progress: Progress) -> Result<()> { place::install(data, disk, progress).await?; OLD.store(false, Ordering::Relaxed); Ok(()) }
    /// The disk of the place, if that disk is not connected now.
    pub fn away() -> Option<String> { place::away() }
    /// The place works, but lacks what a newer version of the app brings: call `install` again.
    pub fn old() -> bool { OLD.load(Ordering::Relaxed) }
    /// Deletes the place with all spaces in it, and what was downloaded for it.
    pub async fn remove(data: &Path) -> Result<()> { place::remove(data).await }
    /// Does the place hold much disk space without using it, and can it be given back now?
    pub async fn wasteful() -> Result<bool> { place::wasteful().await }
    /// Stops the place, so it takes no memory, and gives its empty disk space back. false = the disk is
    /// still in use, call `shrink` again later. Only without running jobs and after closing the connection.
    pub async fn rest() -> Result<bool> { place::rest().await }
    pub async fn shrink() -> Result<bool> { place::shrink().await }
    pub async fn connect(_data: &Path) -> Result<Arc<Self>> {
        match place::registered().await { Ok(true) => {} Ok(false) | Err(PsError::NotFound(_)) => return Err(place::missing()), Err(e) => return Err(e) }
        let c = Conn { link: Mutex::new(None) };
        c.mux().await?;
        Ok(Arc::new(Self(Arc::new(c))))
    }
}

impl Conn {
    /// The connection, made again if it ended (for example because the owner shut WSL down).
    async fn mux(&self) -> Result<Mux> {
        let mut l = self.link.lock().await;
        if let Some(k) = l.as_ref().filter(|k| !k.mux.is_dead()) { return Ok(k.mux.clone()); }
        *l = None;
        let k = place::link().await?;
        let m = k.mux.clone();
        *l = Some(k);
        Ok(m)
    }

    async fn open(&self, req: Req) -> Result<Stream> { self.mux().await?.open(req) }
    /// One question, one answer.
    async fn ask(&self, req: Req, secs: u64) -> Result<Resp> {
        let work = async { let mut st = self.open(req).await?; reply(&mut st).await };
        timeout(Duration::from_secs(secs), work).await.map_err(|_| PsError::NotReady("The part for closed spaces did not answer in time.".into()))?
    }
    async fn ok(&self, req: Req, secs: u64) -> Result<()> { self.ask(req, secs).await.map(|_| ()) }
    /// Sends data after the request, then waits for the answer.
    async fn send(&self, req: Req, data: &[u8], secs: u64) -> Result<()> {
        let work = async {
            let mut st = self.open(req).await?;
            // An early refusal closes the stream; the reason is in the answer.
            let sent = st.tx.bytes(data).await;
            match reply(&mut st).await { Ok(_) => sent, e => e.map(|_| ()) }
        };
        timeout(Duration::from_secs(secs), work).await.map_err(|_| PsError::NotReady("The copy into the space took too long.".into()))?
    }
    async fn fetch(&self, req: Req, max: u64, secs: u64) -> Result<Vec<u8>> {
        let work = async {
            let mut st = self.open(req).await?;
            match reply(&mut st).await? { Resp::Len(n) if n <= max => st.read_all(n).await, _ => Err(int("a wrong answer")) }
        };
        timeout(Duration::from_secs(secs), work).await.map_err(|_| PsError::NotReady("The copy out of the space took too long.".into()))?
    }
    async fn open_attach(&self, user: &PeerId, job: &JobId, from: u64) -> Result<Stream> {
        let mut st = self.open(Req::Attach { user: user.clone(), job: job.clone(), from }).await?;
        timeout(Duration::from_secs(15), reply(&mut st)).await.map_err(|_| PsError::NotReady("The job does not answer.".into()))??;
        Ok(st)
    }
}
async fn reply(st: &mut Stream) -> Result<Resp> { match st.rx.recv().await { Some(Msg::Reply(r)) => r, Some(_) => Err(int("a wrong answer")), None => Err(gone()) } }

pub async fn hello(m: &Mux, secs: u64) -> Result<(u32, String, u32)> {
    let work = async { let mut st = m.open(Req::Hello { block: own_addresses() })?; reply(&mut st).await };
    match timeout(Duration::from_secs(secs), work).await.map_err(|_| PsError::NotReady("The part for closed spaces did not answer in time.".into()))?? {
        Resp::Hello { version, build, setup } => Ok((version, build, setup)), _ => Err(int("a wrong answer")),
    }
}
impl Drop for Link { fn drop(&mut self) { self.mux.close(); } }

/// The addresses this PC uses on its network. "Connecting" UDP sends nothing; it only asks
/// the system which address it would use. The helper blocks them, also when they are public ones.
fn own_addresses() -> Vec<IpAddr> {
    [("0.0.0.0:0", "192.0.2.1:9"), ("[::]:0", "[2001:db8::1]:9")].iter()
        .filter_map(|(b, t)| { let s = UdpSocket::bind(b).ok()?; s.connect(t).ok()?; Some(s.local_addr().ok()?.ip()) }).filter(|i| !i.is_unspecified() && !i.is_loopback()).collect()
}

enum End { Done, CallerGone, Cut }
/// Copies frames both ways and counts output, until the job ends or a side goes away.
async fn pump(st: Stream, input: &mut mpsc::Receiver<StreamFrame>, input_open: &mut bool, out: &mpsc::Sender<StreamFrame>, at: &mut u64) -> End {
    let Stream { tx, mut rx } = st;
    // Input waits in its own task, so a program that does not read never stops the output.
    let (itx, mut irx) = mpsc::channel::<StreamFrame>(1);
    let feed = tokio::spawn(async move { while let Some(f) = irx.recv().await { if tx.send(Msg::Frame(f)).await.is_err() { break; } } });
    let mut waiting: Option<StreamFrame> = None;
    let end = loop {
        let has = waiting.is_some();
        tokio::select! {
            m = rx.recv() => match m {
                Some(Msg::Frame(f)) => {
                    match &f { StreamFrame::Out(b) | StreamFrame::Err(b) => *at += b.len() as u64, StreamFrame::Skipped(n) => *at += n, _ => {} }
                    let last = matches!(f, StreamFrame::Exit(_));
                    if out.send(f).await.is_err() { break End::CallerGone; }
                    if last { break End::Done; }
                }
                Some(_) => {}
                None => break End::Cut,
            },
            f = input.recv(), if *input_open && !has => match f { Some(f) => waiting = Some(f), None => *input_open = false },
            p = itx.reserve(), if has => match p { Ok(p) => match waiting.take() {
                Some(StreamFrame::In(mut b)) if b.len() > 32 << 10 => { let rest = b.split_off(32 << 10); p.send(StreamFrame::In(b)); waiting = Some(StreamFrame::In(rest)); }
                Some(f) => p.send(f), None => {}
            }, Err(_) => waiting = None },
            () = out.closed() => break End::CallerGone,
        }
    };
    feed.abort();
    end
}

#[async_trait]
impl Spaces for LocalSpaces {
    /// Fails within 15 seconds when the connection is dead; the next call makes a new one.
    async fn ready(&self) -> Result<String> {
        let work = async {
            let m = self.0.mux().await?;
            let r = hello(&m, 12).await;
            if r.is_err() { m.close(); }
            r
        };
        // Starting a stopped Ubuntu goes on in the background if it takes longer.
        let c = self.0.clone();
        match timeout(Duration::from_secs(15), work).await {
            Ok(r) => r.map(|(v, build, _)| format!("Closed spaces, helper {v}-{}", &build[..build.len().min(8)])),
            Err(_) => { tokio::spawn(async move { let _ = c.mux().await; }); Err(PsError::NotReady("The part for closed spaces is starting.".into())) }
        }
    }
    async fn ensure(&self, u: &PeerId, l: &SpaceLimits) -> Result<()> { self.0.ok(Req::Ensure { user: u.clone(), limits: l.into() }, 400).await }
    async fn set_limits(&self, u: &PeerId, l: &SpaceLimits) -> Result<()> { self.0.ok(Req::SetLimits { user: u.clone(), limits: l.into() }, 60).await }
    async fn set_total(&self, t: &Power) -> Result<()> { self.0.ok(Req::SetTotal { total: *t }, 30).await }
    async fn missing_blobs(&self, u: &PeerId, hashes: &[[u8; 32]]) -> Result<Vec<[u8; 32]>> {
        let mut out = vec![];
        for h in hashes.chunks(MAX_HASHES) {
            match self.0.ask(Req::Missing { user: u.clone(), hashes: h.to_vec() }, 60).await? { Resp::Missing(m) => out.extend(m), _ => return Err(int("a wrong answer")) }
        }
        Ok(out)
    }
    async fn put_blob(&self, u: &PeerId, hash: [u8; 32], data: Vec<u8>) -> Result<()> { self.0.send(Req::PutBlob { user: u.clone(), hash, len: data.len() as u64 }, &data, 900).await }
    async fn get_blob(&self, u: &PeerId, hash: [u8; 32]) -> Result<Vec<u8>> {
        let b = self.0.fetch(Req::GetBlob { user: u.clone(), hash }, MAX_BLOB, 900).await?;
        if blake3::hash(&b) != blake3::Hash::from_bytes(hash) { return Err(int("A file from the space does not match its hash.")); }
        Ok(b)
    }
    async fn place(&self, u: &PeerId, p: &ProjectId, m: &[u8]) -> Result<()> { check::project(p)?; self.0.send(Req::Place { user: u.clone(), project: p.clone(), len: m.len() as u64 }, m, 1800).await }
    async fn manifest(&self, u: &PeerId, p: &ProjectId) -> Result<Vec<u8>> { self.0.fetch(Req::Manifest { user: u.clone(), project: p.clone() }, MAX_MANIFEST, 1800).await }
    async fn start(&self, u: &PeerId, s: &JobSpec) -> Result<()> { check::spec(s)?; self.0.ok(Req::Start { user: u.clone(), spec: s.clone() }, 200).await }
    async fn attach(&self, u: &PeerId, j: &JobId, from: u64) -> Result<Proc> {
        let st = self.0.open_attach(u, j, from).await?;
        let (p, mut input, out) = proc();
        let (c, u, j) = (self.0.clone(), u.clone(), j.clone());
        tokio::spawn(async move {
            let (mut st, mut at, mut open) = (st, from, true);
            // After a cut the view goes on where it was; the job itself was never touched.
            while let End::Cut = pump(st, &mut input, &mut open, &out, &mut at).await {
                let until = Instant::now() + Duration::from_secs(90);
                st = loop {
                    if out.is_closed() { return; }
                    match c.open_attach(&u, &j, at).await {
                        Ok(s) => break s,
                        Err(PsError::NotFound(m) | PsError::BadInput(m)) => return lost(&out, m).await,
                        Err(e) if Instant::now() > until => return lost(&out, e.to_string()).await,
                        Err(_) => sleep(Duration::from_secs(1)).await,
                    }
                };
            }
        });
        Ok(p)
    }
    async fn stop(&self, u: &PeerId, j: &JobId) -> Result<()> { self.0.ok(Req::Stop { user: u.clone(), job: j.clone() }, 60).await }
    async fn status(&self, u: &PeerId, j: &JobId) -> Result<JobState> {
        match self.0.ask(Req::Status { user: u.clone(), job: j.clone() }, 30).await? { Resp::Status(s) => Ok(s), _ => Err(int("a wrong answer")) }
    }
    async fn tunnel(&self, u: &PeerId, j: &JobId, port: u16) -> Result<Proc> {
        let work = async { let mut st = self.0.open(Req::Tunnel { user: u.clone(), job: j.clone(), port }).await?; reply(&mut st).await.map(|_| st) };
        let st = timeout(Duration::from_secs(20), work).await.map_err(|_| PsError::NotReachable(format!("Nothing answers on port {port} in the space.")))??;
        let (p, mut input, out) = proc();
        tokio::spawn(async move { if let End::Cut = pump(st, &mut input, &mut true, &out, &mut 0).await { let _ = out.send(StreamFrame::Exit(-1)).await; } });
        Ok(p)
    }
    async fn usage(&self) -> Result<Vec<(PeerId, SpaceUse)>> {
        match self.0.ask(Req::Usage, 20).await? {
            Resp::Usage(v) => Ok(v.into_iter().map(|x| (x.user, SpaceUse { cpu_secs: x.cpu_secs, ram_mib: x.ram_mib, disk_mib: x.disk_mib, tasks: x.tasks })).collect()), _ => Err(int("a wrong answer")),
        }
    }
    async fn jobs(&self) -> Result<Vec<(PeerId, JobId)>> {
        match self.0.ask(Req::Jobs, 20).await? { Resp::Jobs(v) => Ok(v), _ => Err(int("a wrong answer")) }
    }
    async fn wipe_secrets(&self, u: &PeerId) -> Result<()> { self.0.ok(Req::WipeSecrets { user: u.clone() }, 60).await }
    async fn forget(&self, u: &PeerId, p: Option<&ProjectId>) -> Result<()> { self.0.ok(Req::Forget { user: u.clone(), project: p.cloned() }, 300).await }
    async fn clean(&self) -> Result<u64> { match self.0.ask(Req::Clean, 1800).await? { Resp::Freed(n) => Ok(n), _ => Err(int("a wrong answer")) } }
}
async fn lost(out: &mpsc::Sender<StreamFrame>, message: String) {
    let _ = out.send(StreamFrame::State(JobState::Stopped { message })).await;
    let _ = out.send(StreamFrame::Exit(-1)).await;
}
/// Deletes a folder. A scanner or a program that is just ending may hold a file for some seconds.
pub async fn wipe(d: &Path) -> Result<()> {
    let mut last = None;
    for _ in 0..20 {
        match std::fs::remove_dir_all(d) {
            Ok(()) => return Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => last = Some(e),
        }
        sleep(Duration::from_millis(500)).await;
    }
    Err(PsError::NotReady(format!("{} could not be deleted: {}", d.display(), last.map(|e| e.to_string()).unwrap_or_default())))
}
