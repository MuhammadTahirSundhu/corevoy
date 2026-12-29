//! Frames and raw data on one stream. Every size is checked before memory is taken, and memory
//! grows only with bytes that really arrived.
use iroh::endpoint::{ConnectionError, ReadError, ReadExactError, RecvStream, SendStream, VarInt, WriteError};
use ps_core::{
    peer::{Live, PeerReply, StreamFrame, MAX_FRAME},
    traits::Proc,
    types::{PsError, Result},
};
use serde::{de::DeserializeOwned, Serialize};
use std::{
    future::Future,
    pin::Pin,
    task::{Context, Poll},
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf},
    sync::{mpsc, oneshot, OwnedSemaphorePermit},
    time::timeout,
};

/// Reading the rest of a frame that has begun.
pub(crate) const FRAME_TIME: Duration = Duration::from_secs(30);
/// Sending must move forward at least this often.
const WRITE_STALL: Duration = Duration::from_secs(60);
const CHUNK: usize = 256 * 1024;
/// Terminal data is cut into pieces of this size, so one frame never blocks the others for long.
const DATA_PIECE: usize = 64 * 1024;
/// The slowest transfer that is accepted: 16 KiB/s (plus 60 s to begin).
const MIN_SPEED: u64 = 16 * 1024;

/// Reasons for closing a connection. They tell a stranger nothing useful.
pub(crate) mod code {
    pub const DONE: u32 = 0;
    pub const NOT_KNOWN: u32 = 1;
    pub const REPLACED: u32 = 2;
    pub const NO_INVITE: u32 = 3;
    pub const BUSY: u32 = 4;
    pub const STOPPED: u32 = 5;
}

pub(crate) fn cut() -> PsError {
    PsError::NotReachable("the connection was cut".into())
}
fn too_big() -> PsError {
    PsError::BadInput("the message is too large".into())
}
pub(crate) fn slow() -> PsError {
    PsError::NotReachable("the other PC does not answer in time".into())
}
fn short_data() -> PsError {
    PsError::BadInput("the message is not complete".into())
}

pub(crate) fn conn_err(e: &ConnectionError) -> PsError {
    if let ConnectionError::ApplicationClosed(c) = e {
        let is = |x: u32| c.error_code == VarInt::from_u32(x);
        if is(code::NOT_KNOWN) {
            return PsError::NotAllowed("the other PC does not know this PC".into());
        }
        if is(code::NO_INVITE) {
            return PsError::Expired("there is no open invite on the other PC".into());
        }
        if is(code::BUSY) {
            return PsError::NoRoom("the other PC is busy, try again in a moment".into());
        }
    }
    cut()
}
fn read_err(e: ReadError) -> PsError {
    match e {
        ReadError::ConnectionLost(c) => conn_err(&c),
        ReadError::Reset(_) => PsError::NotReachable("the other PC stopped the transfer".into()),
        _ => cut(),
    }
}
fn write_err(e: WriteError) -> PsError {
    match e {
        WriteError::ConnectionLost(c) => conn_err(&c),
        WriteError::Stopped(_) => PsError::NotReachable("the other PC stopped the transfer".into()),
        _ => cut(),
    }
}
fn exact_err(e: ReadExactError) -> PsError {
    match e {
        ReadExactError::FinishedEarly(_) => short_data(),
        ReadExactError::ReadError(e) => read_err(e),
    }
}

/// `u32 length (little endian) || postcard`.
pub(crate) fn encode<T: Serialize>(v: &T) -> Result<Vec<u8>> {
    let mut b = postcard::to_extend(v, vec![0u8; 4]).map_err(|_| PsError::Internal("a message cannot be written".into()))?;
    let n = b.len() - 4;
    if n > MAX_FRAME {
        return Err(too_big());
    }
    b[..4].copy_from_slice(&(n as u32).to_le_bytes());
    Ok(b)
}
pub(crate) async fn write_all(s: &mut SendStream, data: &[u8]) -> Result<()> {
    for c in data.chunks(CHUNK) {
        timeout(WRITE_STALL, s.write_all(c)).await.map_err(|_| slow())?.map_err(write_err)?;
    }
    Ok(())
}
pub(crate) async fn write_frame<T: Serialize>(s: &mut SendStream, v: &T) -> Result<()> {
    write_all(s, &encode(v)?).await
}
/// `None` = the other side ended the stream cleanly before a new frame.
/// `first` limits the wait for the start of the frame, `FRAME_TIME` the rest of it.
pub(crate) async fn read_frame<T: DeserializeOwned>(r: &mut RecvStream, max: usize, first: Option<Duration>) -> Result<Option<T>> {
    let mut head = [0u8; 4];
    let start = async {
        match r.read_exact(&mut head).await {
            Ok(()) => Ok(true),
            Err(ReadExactError::FinishedEarly(0)) => Ok(false),
            Err(e) => Err(exact_err(e)),
        }
    };
    let more = match first {
        Some(d) => timeout(d, start).await.map_err(|_| slow())??,
        None => start.await?,
    };
    if !more {
        return Ok(None);
    }
    let len = u32::from_le_bytes(head) as usize;
    if len > max.min(MAX_FRAME) {
        return Err(too_big());
    }
    let time = first.unwrap_or(FRAME_TIME).min(FRAME_TIME);
    let body = timeout(time, read_len(r, len)).await.map_err(|_| slow())??;
    match postcard::take_from_bytes::<T>(&body) {
        Ok((v, [])) => Ok(Some(v)),
        _ => Err(PsError::BadInput("the message cannot be read".into())),
    }
}
async fn read_len(r: &mut RecvStream, len: usize) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(len.min(DATA_PIECE));
    while out.len() < len {
        match r.read_chunk((len - out.len()).min(CHUNK)).await.map_err(read_err)? {
            Some(b) => out.extend_from_slice(&b),
            None => return Err(short_data()),
        }
    }
    Ok(out)
}
fn raw_time(len: u64) -> Duration {
    Duration::from_secs(60 + len / MIN_SPEED)
}

/// One open request. Dropping it ends the stream, but everything already written still arrives.
/// To stop at once and let the other side see an error, use `abort`.
pub struct PeerIo {
    pub(crate) send: SendStream,
    pub(crate) recv: RecvStream,
    /// Counts against the limit of the caller.
    pub(crate) slot: Option<OwnedSemaphorePermit>,
}
/// Both directions of an open stream of `StreamFrame`s.
pub struct Frames {
    pub tx: mpsc::Sender<StreamFrame>,
    pub rx: mpsc::Receiver<StreamFrame>,
    /// Comes after the last frame of `rx`: `Ok` = the other side ended it, `Err` = why it was cut.
    pub end: oneshot::Receiver<Result<()>>,
}

impl PeerIo {
    /// The one answer to the request. Raw data or frames may follow.
    pub async fn reply(&mut self, r: &PeerReply) -> Result<()> {
        write_frame(&mut self.send, r).await
    }
    /// Another `PeerReply`, for example after `PutBlobs` when all blobs were taken.
    pub async fn recv_reply(&mut self, wait: Duration) -> Result<PeerReply> {
        match read_frame(&mut self.recv, MAX_FRAME, Some(wait)).await? {
            Some(PeerReply::Err(e)) => Err(e),
            Some(r) => Ok(r),
            None => Err(PsError::NotReachable("the other PC gave no answer".into())),
        }
    }
    /// For `Watch`: once a second.
    pub async fn send_live(&mut self, l: &Live) -> Result<()> {
        write_frame(&mut self.send, l).await
    }
    pub(crate) async fn recv_live(&mut self, wait: Duration) -> Result<Option<Live>> {
        read_frame(&mut self.recv, MAX_FRAME, Some(wait)).await
    }

    /// `u64 length (little endian) || bytes`. Waits while the other side is slower.
    pub async fn send_raw(&mut self, data: &[u8]) -> Result<()> {
        write_all(&mut self.send, &(data.len() as u64).to_le_bytes()).await?;
        write_all(&mut self.send, data).await
    }
    /// The same from a file or another source, without holding all of it in memory.
    pub async fn send_raw_from(&mut self, len: u64, src: &mut (impl AsyncRead + Unpin + Send)) -> Result<()> {
        write_all(&mut self.send, &len.to_le_bytes()).await?;
        let mut buf = vec![0u8; CHUNK];
        let mut left = len;
        while left > 0 {
            let want = left.min(CHUNK as u64) as usize;
            let n = src.read(&mut buf[..want]).await.map_err(|_| PsError::Internal("a file cannot be read".into()))?;
            if n == 0 {
                return Err(PsError::Internal("a file became shorter while it was sent".into()));
            }
            write_all(&mut self.send, &buf[..n]).await?;
            left -= n as u64;
        }
        Ok(())
    }
    async fn raw_len(&mut self, max: u64) -> Result<u64> {
        let mut h = [0u8; 8];
        timeout(Duration::from_secs(60), self.recv.read_exact(&mut h)).await.map_err(|_| slow())?.map_err(exact_err)?;
        let len = u64::from_le_bytes(h);
        if len > max {
            return Err(PsError::BadInput("the data is larger than allowed".into()));
        }
        Ok(len)
    }
    /// Refuses more than `max` bytes before taking memory for them.
    pub async fn recv_raw(&mut self, max: u64) -> Result<Vec<u8>> {
        let len = self.raw_len(max).await?;
        let n = usize::try_from(len).map_err(|_| too_big())?;
        timeout(raw_time(len), read_len(&mut self.recv, n)).await.map_err(|_| slow())?
    }
    /// Like `recv_raw`, and the bytes must have this blake3 hash.
    pub async fn recv_blob(&mut self, hash: &[u8; 32], max: u64) -> Result<Vec<u8>> {
        let b = self.recv_raw(max).await?;
        if blake3::hash(&b) != blake3::Hash::from_bytes(*hash) {
            return Err(PsError::BadInput("the data does not match its hash".into()));
        }
        Ok(b)
    }
    /// Writes to `to` while it arrives. Returns length and blake3 hash; the caller checks the hash
    /// before it uses the data.
    pub async fn recv_raw_to(&mut self, max: u64, to: &mut (impl AsyncWrite + Unpin + Send)) -> Result<(u64, [u8; 32])> {
        let len = self.raw_len(max).await?;
        let disk = |_| PsError::Internal("the data cannot be written to the disk".into());
        let mut hash = blake3::Hasher::new();
        let work = async {
            let mut left = len;
            while left > 0 {
                let want = left.min(CHUNK as u64) as usize;
                let Some(b) = self.recv.read_chunk(want).await.map_err(read_err)? else {
                    return Err(short_data());
                };
                hash.update(&b);
                to.write_all(&b).await.map_err(disk)?;
                left -= b.len() as u64;
            }
            to.flush().await.map_err(disk)
        };
        timeout(raw_time(len), work).await.map_err(|_| slow())??;
        Ok((len, *hash.finalize().as_bytes()))
    }

    /// Says "nothing more from me" and waits (at most 30 s) until the other side has everything.
    pub async fn finish(mut self) -> Result<()> {
        if self.send.finish().is_err() {
            return Ok(());
        }
        match timeout(FRAME_TIME, self.send.stopped()).await {
            Ok(Ok(_)) => Ok(()),
            _ => Err(cut()),
        }
    }
    /// Ends the stream now. The other side sees an error, not a normal end.
    pub fn abort(mut self) {
        let c = VarInt::from_u32(code::STOPPED);
        let _ = self.send.reset(c);
        let _ = self.recv.stop(c);
    }
    /// Resolves when the other side does not listen any more (or the connection is gone).
    pub fn closed(&self) -> impl Future<Output = ()> + Send + 'static {
        let s = self.send.stopped();
        async move {
            let _ = s.await;
        }
    }

    /// For `Attach`. When `rx` ends without `Exit` or an ended `State`, the connection was cut:
    /// attach again with the output offset. Dropping both ends stops the stream.
    pub fn into_frames(self) -> (mpsc::Sender<StreamFrame>, mpsc::Receiver<StreamFrame>) {
        let f = self.frames();
        (f.tx, f.rx)
    }
    /// Like `into_frames`, and tells why it ended. At most 64 frames wait in each direction.
    pub fn frames(self) -> Frames {
        let Self { mut send, mut recv, slot } = self;
        let (tx, mut out) = mpsc::channel::<StreamFrame>(64);
        let (inc, rx) = mpsc::channel::<StreamFrame>(64);
        let (end_tx, end) = oneshot::channel();
        tokio::spawn(async move {
            let gone = send.stopped();
            tokio::pin!(gone);
            loop {
                let f = tokio::select! { f = out.recv() => f, _ = &mut gone => return };
                let Some(f) = f else {
                    let _ = send.finish();
                    return;
                };
                if write_stream_frame(&mut send, f).await.is_err() {
                    let _ = send.reset(VarInt::from_u32(code::STOPPED));
                    return;
                }
            }
        });
        tokio::spawn(async move {
            let _slot = slot;
            let done = VarInt::from_u32(code::DONE);
            let r = loop {
                let f = tokio::select! {
                    f = read_frame::<StreamFrame>(&mut recv, MAX_FRAME, None) => f,
                    _ = inc.closed() => { let _ = recv.stop(done); break Ok(()) }
                };
                match f {
                    Ok(Some(f)) => {
                        if inc.send(f).await.is_err() {
                            let _ = recv.stop(done);
                            break Ok(());
                        }
                    }
                    Ok(None) => break Ok(()),
                    Err(e) => {
                        let _ = recv.stop(VarInt::from_u32(code::STOPPED));
                        break Err(e);
                    }
                }
            };
            let _ = end_tx.send(r);
        });
        Frames { tx, rx, end }
    }
    /// Sharer side of `Attach`: joins the stream with a program until its output ends.
    /// Dropping the future stops it, so it can run beside a repeated access check.
    pub async fn join_proc(self, mut p: Proc) -> Result<()> {
        let Self { mut send, mut recv, slot: _slot } = self;
        let input = async {
            while let Some(f) = read_frame::<StreamFrame>(&mut recv, MAX_FRAME, None).await? {
                match f {
                    StreamFrame::In(_) | StreamFrame::InEnd | StreamFrame::Resize { .. } => {
                        if p.input.send(f).await.is_err() {
                            break;
                        }
                    }
                    _ => return Err(PsError::BadInput("this frame is not allowed here".into())),
                }
            }
            Ok(())
        };
        let output = async {
            while let Some(f) = p.output.recv().await {
                write_stream_frame(&mut send, f).await?;
            }
            Ok(())
        };
        until_output_ends(input, output).await?;
        let _ = send.finish();
        Ok(())
    }

    /// Raw bytes both ways, for tunnels. Shutting the writer down ends that direction only.
    pub fn into_raw(self) -> (impl AsyncWrite + Send + Unpin + 'static, impl AsyncRead + Send + Unpin + 'static) {
        (self.send, RawRead { recv: self.recv, _slot: self.slot })
    }
    /// Joins the raw bytes with another connection until both directions have ended.
    pub async fn join_bytes(self, mut other: impl AsyncRead + AsyncWrite + Unpin + Send) -> Result<()> {
        let (w, r) = self.into_raw();
        let mut mine = tokio::io::join(r, w);
        let r = tokio::io::copy_bidirectional_with_sizes(&mut mine, &mut other, DATA_PIECE, DATA_PIECE).await;
        r.map(|_| ()).map_err(|_| cut())
    }
    /// Sharer side of `Tunnel`: `Proc` carries the bytes in `In` and `Out` frames.
    pub async fn join_tunnel(self, mut p: Proc) -> Result<()> {
        let Self { mut send, mut recv, slot: _slot } = self;
        let input = async {
            while let Some(b) = recv.read_chunk(DATA_PIECE).await.map_err(read_err)? {
                if p.input.send(StreamFrame::In(b.to_vec())).await.is_err() {
                    return Ok(());
                }
            }
            let _ = p.input.send(StreamFrame::InEnd).await;
            Ok(())
        };
        let output = async {
            while let Some(f) = p.output.recv().await {
                match f {
                    StreamFrame::Out(b) => write_all(&mut send, &b).await?,
                    StreamFrame::Exit(_) => break,
                    _ => {}
                }
            }
            Ok(())
        };
        until_output_ends(input, output).await?;
        let _ = send.finish();
        Ok(())
    }
}
struct RawRead {
    recv: RecvStream,
    _slot: Option<OwnedSemaphorePermit>,
}
impl AsyncRead for RawRead {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<std::io::Result<()>> {
        AsyncRead::poll_read(Pin::new(&mut self.recv), cx, buf)
    }
}

/// The end of the input is not the end: output may still come. An error on either side is.
async fn until_output_ends(input: impl Future<Output = Result<()>>, output: impl Future<Output = Result<()>>) -> Result<()> {
    tokio::pin!(input, output);
    tokio::select! {
        r = &mut output => r,
        r = &mut input => { r?; output.await }
    }
}
type MakeFrame = fn(Vec<u8>) -> StreamFrame;
async fn write_stream_frame(s: &mut SendStream, f: StreamFrame) -> Result<()> {
    let (b, make): (Vec<u8>, MakeFrame) = match f {
        StreamFrame::Out(b) => (b, StreamFrame::Out),
        StreamFrame::Err(b) => (b, StreamFrame::Err),
        StreamFrame::In(b) => (b, StreamFrame::In),
        f => return write_frame(s, &f).await,
    };
    if b.len() <= DATA_PIECE {
        return write_frame(s, &make(b)).await;
    }
    for c in b.chunks(DATA_PIECE) {
        write_frame(s, &make(c.to_vec())).await?;
    }
    Ok(())
}
