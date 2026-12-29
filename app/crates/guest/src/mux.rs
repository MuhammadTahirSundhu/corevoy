//! Many requests at once over one pipe pair.
//!
//! Each request is a stream with its own number. Every direction of a stream may have at most
//! `WINDOW` bytes on the way; the receiver gives room back as it reads. So a slow reader of one
//! stream never blocks the others, and memory stays limited on both sides.
use crate::proto::{Msg, Req};
use ps_core::{peer::StreamFrame, types::*};
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, sync::{atomic::{AtomicU32, AtomicUsize, Ordering}, Arc, Mutex, MutexGuard, PoisonError}};
use tokio::{io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt}, sync::{mpsc, watch, Semaphore}};

pub const WINDOW: usize = 1 << 20;
/// Largest piece of data in one message.
pub const CHUNK: usize = 64 << 10;
/// Largest message on the pipe.
pub const MAX_WIRE: usize = (1 << 20) + (64 << 10);
/// Requests open at the same moment.
pub const MAX_STREAMS: usize = 512;

#[derive(Serialize, Deserialize)]
enum Wire { Open { id: u32, req: Req }, Msg { id: u32, msg: Msg }, Credit { id: u32, bytes: u32 }, Close { id: u32 } }

/// `room`: bytes we may still send. `life` never has permits; it closes with the stream.
struct Entry { tx: mpsc::UnboundedSender<Msg>, room: Arc<Semaphore>, life: Arc<Semaphore>, waiting: Arc<AtomicUsize> }
impl Entry { fn close(&self) { self.room.close(); self.life.close(); } }
struct Shared {
    out: mpsc::UnboundedSender<Vec<u8>>,
    streams: Mutex<HashMap<u32, Entry>>,
    next: AtomicU32, dead: watch::Sender<bool>,
}
impl Shared {
    fn map(&self) -> MutexGuard<'_, HashMap<u32, Entry>> { self.streams.lock().unwrap_or_else(PoisonError::into_inner) }
    fn write(&self, w: &Wire) -> Result<()> {
        let mut buf = postcard::to_extend(w, vec![0u8; 4]).map_err(|e| PsError::Internal(e.to_string()))?;
        let len = buf.len() - 4;
        if len > MAX_WIRE { return Err(PsError::BadInput("The request is too large.".into())); }
        buf[..4].copy_from_slice(&(len as u32).to_le_bytes());
        if *self.dead.borrow() { return Err(gone()); }
        self.out.send(buf).map_err(|_| gone())
    }
    fn die(&self) {
        // Under the map lock, so no stream can be added after the cleaning.
        let mut m = self.map();
        self.dead.send_replace(true);
        for (_, e) in m.drain() { e.close(); }
    }
}
pub fn gone() -> PsError { PsError::NotReachable("The connection to our Ubuntu ended.".into()) }

fn cost(m: &Msg) -> usize {
    64 + match m { Msg::Bytes(b) | Msg::Frame(StreamFrame::Out(b) | StreamFrame::Err(b) | StreamFrame::In(b)) => b.len(), _ => 0 }
}

struct Guard { id: u32, sh: Arc<Shared> }
impl Drop for Guard {
    fn drop(&mut self) {
        let known = self.sh.map().remove(&self.id);
        // Not known any more = the other side closed first.
        if let Some(e) = known { e.close(); let _ = self.sh.write(&Wire::Close { id: self.id }); }
    }
}
#[derive(Clone)]
pub struct Tx { g: Arc<Guard>, room: Arc<Semaphore>, life: Arc<Semaphore> }
pub struct Rx { g: Arc<Guard>, rx: mpsc::UnboundedReceiver<Msg>, waiting: Arc<AtomicUsize>, owed: usize }
/// Both directions of one request. Dropping the last half closes it.
pub struct Stream { pub tx: Tx, pub rx: Rx }

impl Tx {
    /// Waits until the other side has room.
    pub async fn send(&self, m: Msg) -> Result<()> {
        let n = cost(&m);
        if n > CHUNK + 64 { return Err(PsError::Internal("A message is too large.".into())); }
        self.room.acquire_many(n as u32).await.map_err(|_| gone())?.forget();
        self.g.sh.write(&Wire::Msg { id: self.g.id, msg: m })
    }
    pub async fn bytes(&self, data: &[u8]) -> Result<()> {
        for c in data.chunks(CHUNK) { self.send(Msg::Bytes(c.to_vec())).await?; }
        Ok(())
    }
    pub async fn reply(&self, r: Result<crate::proto::Resp>) -> Result<()> { self.send(Msg::Reply(r)).await }
    /// Resolves when the other side closed the stream or the pipe ended.
    pub async fn closed(&self) { let _ = self.life.acquire().await; }
}
impl Rx {
    /// `None` = closed by the other side.
    pub async fn recv(&mut self) -> Option<Msg> {
        let m = self.rx.recv().await?;
        let n = cost(&m);
        self.owed += n;
        if self.owed >= WINDOW / 4 {
            self.waiting.fetch_sub(self.owed, Ordering::AcqRel);
            let _ = self.g.sh.write(&Wire::Credit { id: self.g.id, bytes: self.owed as u32 });
            self.owed = 0;
        }
        Some(m)
    }
}
impl Stream {
    /// Reads exactly `len` bytes that were announced before.
    pub async fn read_all(&mut self, len: u64) -> Result<Vec<u8>> {
        let mut v = Vec::with_capacity(len.min(1 << 20) as usize);
        while (v.len() as u64) < len {
            match self.rx.recv().await {
                Some(Msg::Bytes(b)) if v.len() as u64 + b.len() as u64 <= len => v.extend_from_slice(&b),
                Some(Msg::Reply(Err(e))) => return Err(e),
                Some(_) => return Err(PsError::BadInput("Unexpected data in a request.".into())),
                None => return Err(gone()),
            }
        }
        Ok(v)
    }
}

#[derive(Clone)]
pub struct Mux { sh: Arc<Shared> }
impl Mux {
    /// Starts reading and writing. The receiver gives the requests of the other side.
    /// Runs until the pipe ends or `close`.
    pub fn start(r: impl AsyncRead + Unpin + Send + 'static, w: impl AsyncWrite + Unpin + Send + 'static) -> (Mux, mpsc::Receiver<(Req, Stream)>) {
        let (out, mut out_rx) = mpsc::unbounded_channel::<Vec<u8>>();
        let sh = Arc::new(Shared { out, streams: Mutex::default(), next: AtomicU32::new(1), dead: watch::Sender::new(false) });
        let (req_tx, req_rx) = mpsc::channel(MAX_STREAMS);
        let s = sh.clone();
        tokio::spawn(async move {
            let mut dead = s.dead.subscribe();
            let work = async {
                let mut w = tokio::io::BufWriter::with_capacity(128 << 10, w);
                while let Some(b) = out_rx.recv().await {
                    w.write_all(&b).await?;
                    while let Ok(b) = out_rx.try_recv() { w.write_all(&b).await?; }
                    w.flush().await?;
                }
                std::io::Result::Ok(())
            };
            tokio::select! { _ = work => {}, _ = dead.wait_for(|d| *d) => {} }
            s.die();
        });
        let s = sh.clone();
        tokio::spawn(async move {
            let mut dead = s.dead.subscribe();
            let work = async {
                let mut r = tokio::io::BufReader::with_capacity(128 << 10, r);
                while let Ok(len) = r.read_u32_le().await {
                    if len as usize > MAX_WIRE { break; }
                    let mut b = vec![0u8; len as usize];
                    if r.read_exact(&mut b).await.is_err() { break; }
                    let Ok(w) = postcard::from_bytes::<Wire>(&b) else { break };
                    if !Self::take(&s, w, &req_tx) { break; }
                }
            };
            tokio::select! { _ = work => {}, _ = dead.wait_for(|d| *d) => {} }
            s.die();
        });
        (Mux { sh }, req_rx)
    }
    /// false = the other side broke the rules: end the connection.
    fn take(s: &Arc<Shared>, w: Wire, reqs: &mpsc::Sender<(Req, Stream)>) -> bool {
        match w {
            Wire::Open { id, req } => {
                let st = {
                    let mut map = s.map();
                    if map.contains_key(&id) || map.len() >= MAX_STREAMS { return false; }
                    Self::add(s, &mut map, id)
                };
                reqs.try_send((req, st)).is_ok()
            }
            Wire::Msg { id, msg } => {
                let n = cost(&msg);
                if n > CHUNK + 64 { return false; }
                if let Some(e) = s.map().get(&id) {
                    if e.waiting.fetch_add(n, Ordering::AcqRel) + n > WINDOW { return false; }
                    let _ = e.tx.send(msg);
                }
                true
            }
            Wire::Credit { id, bytes } => {
                if let Some(e) = s.map().get(&id) {
                    if e.room.available_permits() + bytes as usize > WINDOW { return false; }
                    e.room.add_permits(bytes as usize);
                }
                true
            }
            Wire::Close { id } => { if let Some(e) = s.map().remove(&id) { e.close(); } true }
        }
    }
    fn add(s: &Arc<Shared>, map: &mut HashMap<u32, Entry>, id: u32) -> Stream {
        let (tx, rx) = mpsc::unbounded_channel();
        let (room, life, waiting) = (Arc::new(Semaphore::new(WINDOW)), Arc::new(Semaphore::new(0)), Arc::new(AtomicUsize::new(0)));
        map.insert(id, Entry { tx, room: room.clone(), life: life.clone(), waiting: waiting.clone() });
        let g = Arc::new(Guard { id, sh: s.clone() });
        Stream { tx: Tx { g: g.clone(), room, life }, rx: Rx { g, rx, waiting, owed: 0 } }
    }
    pub fn open(&self, req: Req) -> Result<Stream> {
        let id = self.sh.next.fetch_add(1, Ordering::Relaxed);
        let st = {
            let mut map = self.sh.map();
            if *self.sh.dead.borrow() { return Err(gone()); }
            if map.len() >= MAX_STREAMS / 2 { return Err(PsError::NoRoom("Too many requests at the same time. Try again.".into())); }
            Self::add(&self.sh, &mut map, id)
        };
        self.sh.write(&Wire::Open { id, req })?;
        Ok(st)
    }
    pub fn open_streams(&self) -> usize { self.sh.map().len() }
    pub fn is_dead(&self) -> bool { *self.sh.dead.borrow() }
    pub async fn ended(&self) { let _ = self.sh.dead.subscribe().wait_for(|d| *d).await; }
    pub fn close(&self) { self.sh.die(); }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::proto::Resp;
    use std::time::Duration;

    fn pair() -> (Mux, mpsc::Receiver<(Req, Stream)>, Mux) {
        let (a, b) = tokio::io::duplex(32 << 10);
        let ((ar, aw), (br, bw)) = (tokio::io::split(a), tokio::io::split(b));
        let (c, _) = Mux::start(ar, aw);
        let (s, reqs) = Mux::start(br, bw);
        (c, reqs, s)
    }
    #[tokio::test]
    async fn a_slow_reader_does_not_block_others_and_nothing_is_lost() {
        let (c, mut reqs, _s) = pair();
        tokio::spawn(async move {
            while let Some((req, mut st)) = reqs.recv().await {
                tokio::spawn(async move {
                    match req {
                        Req::Clean => { let _ = st.tx.bytes(&vec![7u8; 5 << 20]).await; }
                        Req::PutBlob { len, .. } => { let v = st.read_all(len).await.unwrap(); st.tx.reply(Ok(Resp::Freed(v.iter().map(|b| *b as u64).sum()))).await.unwrap(); }
                        _ => { st.tx.reply(Ok(Resp::Ok)).await.unwrap(); }
                    }
                });
            }
        });
        let mut slow = c.open(Req::Clean).unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;
        for _ in 0..300 {
            let mut s = c.open(Req::Usage).unwrap();
            let m = tokio::time::timeout(Duration::from_secs(5), s.rx.recv()).await.unwrap();
            assert!(matches!(m, Some(Msg::Reply(Ok(Resp::Ok)))));
        }
        let mut up = c.open(Req::PutBlob { user: PeerId(String::new()), hash: [0; 32], len: 3 << 20 }).unwrap();
        up.tx.bytes(&vec![1u8; 3 << 20]).await.unwrap();
        assert!(matches!(up.rx.recv().await, Some(Msg::Reply(Ok(Resp::Freed(n)))) if n == 3 << 20));
        assert_eq!(slow.read_all(5 << 20).await.unwrap().len(), 5 << 20);
        assert!(slow.rx.recv().await.is_none());
    }
    #[tokio::test]
    async fn closing_and_garbage() {
        let (c, mut reqs, s) = pair();
        let st = c.open(Req::Usage).unwrap();
        let (_, server) = reqs.recv().await.unwrap();
        drop(st);
        tokio::time::timeout(Duration::from_secs(5), server.tx.closed()).await.unwrap();
        s.close();
        tokio::time::timeout(Duration::from_secs(5), c.ended()).await.unwrap();
        assert!(c.open(Req::Usage).is_err());
        // A length that is too large ends the connection before memory is taken.
        let (mut raw, other) = tokio::io::duplex(1024);
        let (r, w) = tokio::io::split(other);
        let (m, _reqs) = Mux::start(r, w);
        raw.write_all(&u32::MAX.to_le_bytes()).await.unwrap();
        tokio::time::timeout(Duration::from_secs(5), m.ended()).await.unwrap();
    }
}
