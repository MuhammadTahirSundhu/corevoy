//! Moving files between two PCs, also over a slow line that breaks: small pieces, pressed together
//! where that helps, and a big file goes on where it stopped.
use crate::app::{blocking, App};
use ps_core::{
    peer::PeerReply,
    types::{JobId, PeerId, PsError, Result},
};
use ps_net::PeerIo;
use std::{
    collections::{BTreeSet, HashMap, VecDeque},
    future::Future,
    io::SeekFrom,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering::Relaxed},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};
use tokio::{
    fs::File,
    io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt},
    sync::OwnedMutexGuard,
};
use tokio_util::sync::CancellationToken;

pub type Hash = [u8; 32];
/// What is sent and confirmed at once.
const PIECE: usize = 256 << 10;
/// A file up to this size is sent again from its start after a cut.
pub const SMALL: u64 = 1 << 20;
/// A bigger file waits on the disk and not in memory while it is sent.
const TO_DISK: usize = 8 << 20;
const MOST_AHEAD: u64 = 32;
const JOBS_PER_PC: usize = 4;
const KEEP: Duration = Duration::from_secs(2 * 24 * 3600);
const ANSWER: Duration = Duration::from_secs(600);
const RAW: u8 = 0;
const PRESSED: u8 = 1;

/// The first version that can do this.
pub fn can(version: &str) -> bool {
    since(version, (0, 1, 4))
}
/// Is `version` this one or newer?
pub fn since(version: &str, first: (u32, u32, u32)) -> bool {
    let mut n = version.split(['.', '-', '+']).map(|x| x.parse::<u32>().unwrap_or(0));
    let mut next = || n.next().unwrap_or(0);
    (next(), next(), next()) >= first
}
fn wrong() -> PsError {
    PsError::BadInput("The other PC sent wrong data".into())
}
fn disk(_: std::io::Error) -> PsError {
    PsError::NoRoom("A file cannot be written on this PC".into())
}
fn replaced() -> PsError {
    PsError::NotReachable("The connection was made again".into())
}

/// How far a transfer is. `raw` = bytes of the files, `wire` = what really went over the line.
#[derive(Default)]
pub struct Count {
    pub raw: AtomicU64,
    pub wire: AtomicU64,
}
impl Count {
    fn add(&self, raw: u64, wire: u64) {
        self.raw.fetch_add(raw, Relaxed);
        self.wire.fetch_add(wire, Relaxed);
    }
}
/// The speed of the last seconds.
#[derive(Default)]
pub struct Speed(VecDeque<(Instant, u64, u64)>);
impl Speed {
    /// Seconds that are left, and Mbit/s on the line. `None` as long as it is only a guess.
    pub fn now(&mut self, at: Instant, c: &Count, left: u64) -> (Option<u32>, Option<f32>) {
        let (raw, wire) = (c.raw.load(Relaxed), c.wire.load(Relaxed));
        self.0.push_back((at, raw, wire));
        while self.0.len() > 2 && at.duration_since(self.0[0].0) > Duration::from_secs(12) {
            self.0.pop_front();
        }
        let (t, r, w) = self.0[0];
        let secs = at.duration_since(t).as_secs_f64();
        if secs < 2.0 || raw <= r {
            return (None, None);
        }
        let eta = (left as f64 / ((raw - r) as f64 / secs)).ceil().min(f64::from(u32::MAX)) as u32;
        (Some(eta), (wire - w > SMALL / 2).then(|| ((wire - w) as f64 * 8.0 / 1e6 / secs) as f32))
    }
}

type Lock = (CancellationToken, Arc<tokio::sync::Mutex<()>>);
/// Files that did not arrive completely yet.
pub struct Parts {
    dir: PathBuf,
    jobs: Mutex<HashMap<PathBuf, Lock>>,
}
/// The right to write the unfinished files of one job. A newer one ends this one.
pub struct Turn {
    dir: PathBuf,
    over: CancellationToken,
    _one: OwnedMutexGuard<()>,
}
fn short(p: &PeerId) -> &str {
    p.0.get(..20).unwrap_or(&p.0)
}
impl Parts {
    pub fn open(dir: PathBuf) -> Self {
        let _ = std::fs::remove_dir_all(dir.join("out"));
        Self { dir, jobs: Mutex::default() }
    }
    fn jobs(&self) -> std::sync::MutexGuard<'_, HashMap<PathBuf, Lock>> {
        self.jobs.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }
    pub async fn turn(&self, peer: &PeerId, job: &JobId) -> Result<Turn> {
        let pc = self.dir.join(short(peer));
        let dir = pc.join(&job.0);
        let over = CancellationToken::new();
        let lock = {
            let mut all = self.jobs();
            let x = all.entry(dir.clone()).or_default();
            std::mem::replace(&mut x.0, over.clone()).cancel();
            x.1.clone()
        };
        let one = lock.lock_owned().await;
        let d = dir.clone();
        blocking(move || {
            // Only the newest few jobs of a PC may leave something behind.
            let mut old: Vec<_> = std::fs::read_dir(&pc).into_iter().flatten().flatten().filter(|e| e.path() != d).filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path()))).collect();
            old.sort_by_key(|x| std::cmp::Reverse(x.0));
            for (_, p) in old.into_iter().skip(JOBS_PER_PC - 1) {
                let _ = std::fs::remove_dir_all(p);
            }
            Ok(())
        })
        .await?;
        Ok(Turn { dir, over, _one: one })
    }
    /// Everything of this job has arrived, or nobody wants it any more.
    pub async fn forget(&self, peer: &PeerId, job: Option<&JobId>) {
        let pc = self.dir.join(short(peer));
        let dir = job.map_or_else(|| pc.clone(), |j| pc.join(&j.0));
        self.jobs().retain(|k, x| {
            let gone = k.starts_with(&dir);
            if gone {
                x.0.cancel();
            }
            !gone
        });
        let _ = tokio::fs::remove_dir_all(dir).await;
    }
    /// Old rests, and those of PCs that are not known any more.
    pub fn clean(&self, known: &BTreeSet<PeerId>) {
        let list = |p: &Path| std::fs::read_dir(p).into_iter().flatten().flatten().map(|e| e.path()).collect::<Vec<_>>();
        for pc in list(&self.dir).into_iter().filter(|p| !p.ends_with("out")) {
            let stays = known.iter().any(|k| pc.ends_with(short(k)));
            for job in list(&pc) {
                let new = list(&job).iter().any(|f| f.metadata().and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().is_ok_and(|e| e < KEEP)));
                if !stays || !new {
                    let _ = std::fs::remove_dir_all(job);
                }
            }
            let _ = std::fs::remove_dir(pc);
        }
    }
    /// Puts big data on the disk, so it does not fill the memory while a slow line takes it.
    pub async fn source(&self, data: Vec<u8>) -> Result<Source> {
        if data.len() <= TO_DISK {
            return Ok(Source::Memory(data));
        }
        let dir = self.dir.join("out");
        tokio::fs::create_dir_all(&dir).await.map_err(disk)?;
        let path = dir.join(format!("{:032x}", rand::random::<u128>()));
        let gone = Gone(path.clone());
        tokio::fs::write(&path, &data).await.map_err(disk)?;
        Ok(Source::Disk(File::open(&path).await.map_err(disk)?, data.len() as u64, Some(gone)))
    }
}
pub struct Gone(PathBuf);
impl Drop for Gone {
    fn drop(&mut self) {
        // Windows removes it when the last handle is closed.
        let _ = std::fs::remove_file(&self.0);
    }
}
pub enum Source {
    Memory(Vec<u8>),
    Disk(File, u64, Option<Gone>),
}

/// Joins files with what `have` said.
pub fn with(files: &[(Hash, u64)], have: &[u64]) -> Vec<(Hash, u64, u64)> {
    files.iter().zip(have).map(|(f, n)| (f.0, f.1, *n)).collect()
}
impl Turn {
    fn file(&self, h: &Hash) -> PathBuf {
        self.dir.join(&hex::encode(h)[..32])
    }
    /// How much of each file is here already.
    pub async fn have(&self, files: &[(Hash, u64)]) -> Vec<u64> {
        let mut v = Vec::with_capacity(files.len());
        for (h, size) in files {
            let n = if *size > SMALL { tokio::fs::metadata(self.file(h)).await.map_or(0, |m| m.len()) } else { 0 };
            v.push(if n > *size { 0 } else { n });
        }
        v
    }
    async fn piece(&self, io: &mut PeerIo, count: &Count) -> Result<Vec<u8>> {
        let b = tokio::select! { b = io.recv_raw(PIECE as u64 + 1) => b?, () = self.over.cancelled() => return Err(replaced()) };
        let raw = match b.split_first() {
            Some((&RAW, d)) => d.to_vec(),
            // Never more than one piece, whatever the data claims.
            Some((&PRESSED, d)) => zstd::bulk::decompress(d, PIECE).map_err(|_| wrong())?,
            _ => return Err(wrong()),
        };
        if raw.is_empty() {
            return Err(wrong());
        }
        count.add(raw.len() as u64, b.len() as u64);
        Ok(raw)
    }
    /// Takes the files: number, size, and how much is here already. `confirm`: the sender wants an answer to every piece.
    pub async fn receive<F, S>(&self, io: &mut PeerIo, files: &[(Hash, u64, u64)], confirm: bool, count: &Count, app: &App, mut store: S) -> Result<()>
    where
        S: FnMut(Hash, Vec<u8>) -> F,
        F: Future<Output = Result<()>>,
    {
        let (mut buf, mut at, mut open) = (vec![], 0usize, false);
        for (hash, size, have) in files {
            let mut left = size - have.min(size);
            let path = self.file(hash);
            let mut memory = vec![];
            let mut big = if *size > SMALL {
                tokio::fs::create_dir_all(&self.dir).await.map_err(disk)?;
                let mut o = tokio::fs::OpenOptions::new();
                Some(if *have > 0 { o.append(true) } else { o.write(true).create(true).truncate(true) }.open(&path).await.map_err(disk)?)
            } else {
                None
            };
            while left > 0 {
                if at == buf.len() {
                    if open && confirm {
                        io.reply(&PeerReply::Ok).await?;
                    }
                    (buf, at, open) = (self.piece(io, count).await?, 0, true);
                }
                let n = left.min((buf.len() - at) as u64) as usize;
                let part = &buf[at..at + n];
                match &mut big {
                    // Flushed: the next one that asks sees the true length.
                    Some(f) => {
                        f.write_all(part).await.map_err(disk)?;
                        f.flush().await.map_err(disk)?;
                    }
                    None => memory.extend_from_slice(part),
                }
                (at, left) = (at + n, left - n as u64);
            }
            let _hold = if big.take().is_some() {
                let hold = app.hold_memory(*size).await?;
                memory = tokio::fs::read(&path).await.map_err(disk)?;
                Some(hold)
            } else {
                None
            };
            let want = *hash;
            let (good, data) = blocking(move || Ok((blake3::hash(&memory) == blake3::Hash::from_bytes(want), memory))).await?;
            if !good {
                let _ = tokio::fs::remove_file(&path).await;
                return Err(if *have > 0 { PsError::NotReachable("A file did not arrive whole and is sent again".into()) } else { wrong() });
            }
            store(*hash, data).await?;
            if *size > SMALL {
                let _ = tokio::fs::remove_file(&path).await;
            }
        }
        if at != buf.len() {
            return Err(wrong());
        }
        if open && confirm {
            io.reply(&PeerReply::Ok).await?;
        }
        Ok(())
    }
}

/// The sending side of one request.
pub struct Sender<'a> {
    io: &'a mut PeerIo,
    count: &'a Count,
    confirm: bool,
    buf: Vec<u8>,
    /// Sent, not confirmed: size in the files, size on the line.
    ahead: VecDeque<(u64, u64)>,
    began: Instant,
    confirmed: u64,
    /// So many pieces are sent as they are: the last one did not become smaller.
    dense: u32,
}
impl<'a> Sender<'a> {
    pub fn new(io: &'a mut PeerIo, count: &'a Count, confirm: bool) -> Self {
        Self { io, count, confirm, buf: Vec::with_capacity(PIECE), ahead: VecDeque::new(), began: Instant::now(), confirmed: 0, dense: 0 }
    }
    pub async fn add(&mut self, mut src: Source, from: u64) -> Result<()> {
        match &mut src {
            Source::Memory(d) => {
                let mut d = d.get(from as usize..).ok_or_else(wrong)?;
                while !d.is_empty() {
                    let (a, b) = d.split_at(d.len().min(PIECE - self.buf.len()));
                    self.buf.extend_from_slice(a);
                    d = b;
                    self.full().await?;
                }
            }
            Source::Disk(f, len, _) => {
                let mut left = len.checked_sub(from).ok_or_else(wrong)?;
                let cannot = |_| PsError::BadInput("A file cannot be read".into());
                f.seek(SeekFrom::Start(from)).await.map_err(cannot)?;
                while left > 0 {
                    let (old, n) = (self.buf.len(), left.min((PIECE - self.buf.len()) as u64) as usize);
                    self.buf.resize(old + n, 0);
                    f.read_exact(&mut self.buf[old..]).await.map_err(cannot)?;
                    left -= n as u64;
                    self.full().await?;
                }
            }
        }
        Ok(())
    }
    async fn full(&mut self) -> Result<()> {
        if self.buf.len() == PIECE { self.piece().await } else { Ok(()) }
    }
    async fn piece(&mut self) -> Result<()> {
        let mut out = vec![RAW];
        if self.dense > 0 {
            self.dense -= 1;
        } else if let Ok(z) = zstd::bulk::compress(&self.buf, 3) {
            if z.len() < self.buf.len() / 20 * 19 {
                out[0] = PRESSED;
                out.extend_from_slice(&z);
            } else {
                self.dense = 7;
            }
        }
        if out[0] == RAW {
            out.extend_from_slice(&self.buf);
        }
        let size = (self.buf.len() as u64, out.len() as u64);
        self.buf.clear();
        if let Err(e) = self.io.send_raw(&out).await {
            // It may have said why before it stopped to listen.
            return Err(loop {
                match self.io.recv_reply(Duration::from_secs(5)).await {
                    Ok(_) => {}
                    Err(PsError::NotReachable(_)) => break e,
                    Err(why) => break why,
                }
            });
        }
        if !self.confirm {
            self.count.add(size.0, size.1);
            return Ok(());
        }
        self.ahead.push_back(size);
        // About one second of the line, so the numbers shown are true and a cut costs little.
        let a_second = self.confirmed as f64 / self.began.elapsed().as_secs_f64().max(0.001) / PIECE as f64;
        while self.ahead.len() as u64 >= (a_second as u64).clamp(2, MOST_AHEAD) {
            self.confirmed().await?;
        }
        Ok(())
    }
    async fn confirmed(&mut self) -> Result<()> {
        self.io.recv_reply(ANSWER).await?;
        if let Some((raw, wire)) = self.ahead.pop_front() {
            self.confirmed += wire;
            self.count.add(raw, wire);
        }
        Ok(())
    }
    pub async fn finish(mut self) -> Result<()> {
        if !self.buf.is_empty() {
            self.piece().await?;
        }
        while !self.ahead.is_empty() {
            self.confirmed().await?;
        }
        // The last answer says that everything is stored.
        if self.confirm {
            self.io.recv_reply(ANSWER).await?;
        }
        Ok(())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    #[test]
    fn versions() {
        assert!(can("0.1.4") && can("0.2.0") && can("1.0.0") && can("0.1.10-beta"));
        assert!(!can("0.1.3") && !can("0.0.9") && !can("") && !can("x"));
    }
    #[test]
    fn speed_needs_two_seconds() {
        let (c, t, mut s) = (Count::default(), Instant::now(), Speed::default());
        assert_eq!(s.now(t, &c, 100), (None, None));
        c.add(8_000_000, 2_000_000);
        assert_eq!(s.now(t + Duration::from_secs(1), &c, 100), (None, None));
        let (left, mbit) = s.now(t + Duration::from_secs(4), &c, 4_000_000);
        assert_eq!((left, mbit), (Some(2), Some(4.0)));
    }
    #[tokio::test]
    async fn a_newer_turn_ends_the_old_one_and_rests_are_found() {
        let d = tempfile::tempdir().unwrap();
        let p = Arc::new(Parts::open(d.path().join("parts")));
        let (pc, job) = (PeerId("a".repeat(64)), JobId("b".repeat(32)));
        let a = p.turn(&pc, &job).await.unwrap();
        let big = ([7; 32], SMALL + 10);
        tokio::fs::create_dir_all(&a.dir).await.unwrap();
        tokio::fs::write(a.file(&big.0), b"12345").await.unwrap();
        let (p2, pc2, job2) = (p.clone(), pc.clone(), job.clone());
        let b = tokio::spawn(async move { p2.turn(&pc2, &job2).await.unwrap() });
        a.over.cancelled().await;
        drop(a);
        let b = b.await.unwrap();
        assert_eq!(b.have(&[big, ([7; 32], 3), ([8; 32], SMALL * 2)]).await, vec![5, 0, 0]);
        drop(b);
        p.clean(&[pc.clone()].into());
        assert_eq!(p.turn(&pc, &job).await.unwrap().have(&[big]).await, vec![5]);
        p.clean(&BTreeSet::new());
        assert_eq!(p.turn(&pc, &job).await.unwrap().have(&[big]).await, vec![0]);
    }
}
