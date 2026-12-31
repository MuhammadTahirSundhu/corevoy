//! Direct use: one PC of a person uses another PC of the same person like SSH does. There is no
//! space around it and there are no limits, so this is off until somebody turns it on at the PC
//! that is used, for one PC, and only a PC in the person's own group.
//!
//! `serve` is the side that is used. The rest of the second half is the side that uses.
use crate::{app::App, app::blocking, direct_files as files, direct_run, output::Utf8, records::DirectGrant, state::*};
use ps_core::{
    api::*,
    audit::Kind,
    peer::{DirectAsk, DirectReply, PeerReply, PeerRequest, StreamFrame},
    traits::Proc,
    types::*,
};
use ps_net::PeerIo;
use std::{
    pin::Pin,
    sync::{
        atomic::{AtomicU64, Ordering::Relaxed},
        Arc,
    },
    task::{Context, Poll},
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncWrite, ReadBuf},
    sync::mpsc,
    time::{interval, timeout},
};
use tokio_util::sync::CancellationToken;

/// The first version that knows direct use.
const SINCE: (u32, u32, u32) = (0, 1, 9);
const MAX_COMMAND: usize = 16 * 1024;
const MAX_FILE: u64 = 1 << 40;
const WAIT: Duration = Duration::from_secs(30);
/// Open streams ask again so often, and at once after every change of trust.
const RECHECK: Duration = Duration::from_secs(30);
/// What ended stays in the list for so long.
const SHOWN: u64 = 600;
const MANY: usize = 100;

pub struct Session {
    pub view: DirectUse,
    stop: CancellationToken,
    /// Only where this PC uses another one.
    input: Option<mpsc::Sender<StreamFrame>>,
    tail: String,
    client: Option<u64>,
}

impl State {
    /// The entry check for direct use. It does not depend on sharing: the space has no part in it.
    pub fn direct_gate(&self, from: &PeerId, agent: bool) -> Result<()> {
        let no = |w: &str| Err(PsError::NotAllowed(w.into()));
        let Some(g) = self.meta.direct.as_ref().filter(|g| g.peer == *from) else {
            return no("Direct use is off there. Turn it on at that PC first");
        };
        if !self.my_own(from) {
            return no("Direct use is only for PCs of the same person");
        }
        self.trust.access(&self.me, from, self.access_now())?;
        if agent && !g.agents {
            return no("AI agents may not use that PC directly. This can be allowed at that PC");
        }
        Ok(())
    }
    pub fn direct_view(&self) -> DirectView {
        let now = self.now();
        let mut uses: Vec<DirectUse> = self.direct.values().map(|s| s.view.clone()).filter(|v| v.ended.is_none_or(|t| t + SHOWN > now)).collect();
        uses.sort_by_key(|v| (v.ended.is_some(), std::cmp::Reverse(v.since)));
        DirectView { allowed: self.meta.direct.as_ref().map(|g| DirectAllowed { peer: g.peer.clone(), agents: g.agents, since: g.since }), uses }
    }
    /// Who left the group is not let in again when he comes back.
    pub fn direct_enforce(&mut self) -> Result<()> {
        let gone = self.meta.direct.as_ref().is_some_and(|g| !self.my_own(&g.peer));
        if let Some(g) = self.meta.direct.take_if(|_| gone) {
            self.save_meta()?;
            let name = self.pc_name(&g.peer);
            self.log_app(Kind::Access, "Direct use turned off", &format!("{name} is no longer one of your PCs"), true)?;
        }
        Ok(())
    }
    /// Written into the log first: what cannot be written down does not happen.
    fn direct_begin(&mut self, peer: &PeerId, here: bool, kind: DirectKind, text: &str, agent: bool, client: Option<u64>) -> Result<(JobId, CancellationToken)> {
        let now = self.now();
        self.direct.retain(|_, s| s.view.ended.is_none_or(|t| t + SHOWN > now));
        if self.direct.len() >= MANY {
            // The oldest that ended makes room.
            let old = self.direct.iter().filter_map(|(k, s)| Some((s.view.ended?, k.clone()))).min_by_key(|x| x.0);
            let Some((_, k)) = old else { return Err(PsError::NoRoom("Too many things are open at once".into())) };
            self.direct.remove(&k);
        }
        let (id, name) = (JobId(new_id()), self.pc_name(peer));
        let what = match (kind, here) {
            (DirectKind::Terminal, true) => "Opened a terminal on this PC".into(),
            (DirectKind::Command, true) => "Ran a command on this PC".into(),
            (DirectKind::Get, true) => "Took a file from this PC".into(),
            (DirectKind::Put, true) => "Sent a file to this PC".into(),
            (DirectKind::Terminal, false) => format!("Opened a terminal on {name}"),
            (DirectKind::Command, false) => format!("Ran a command on {name}"),
            (DirectKind::Get, false) => format!("Took a file from {name}"),
            (DirectKind::Put, false) => format!("Sent a file to {name}"),
        };
        let what = if agent { format!("{what} (AI agent, direct)") } else { format!("{what} (direct)") };
        let log = if matches!(kind, DirectKind::Get | DirectKind::Put) { Kind::File } else { Kind::Access };
        if here {
            let who = self.person_of(peer);
            self.log(log, &who, Some(peer), &what, text, true, Some(&id))?;
            if !self.direct.values().any(|s| s.view.here) {
                self.notice(&format!("{name} uses this PC directly now"), true);
            }
        } else {
            self.log_me(log, &what, text, true, Some(&id))?;
        }
        let stop = CancellationToken::new();
        let view = DirectUse {
            id: id.clone(),
            peer: peer.clone(),
            here,
            kind,
            text: clean_name(text, 300),
            agent,
            since: now,
            ended: None,
            code: None,
            why: None,
            percent: None,
        };
        self.direct.insert(id.clone(), Session { view, stop: stop.clone(), input: None, tail: String::new(), client });
        Ok((id, stop))
    }
    fn direct_end(&mut self, id: &JobId, code: Option<i32>, why: Option<String>) -> Result<()> {
        let now = self.now();
        let Some(s) = self.direct.get_mut(id).filter(|s| s.view.ended.is_none()) else { return Ok(()) };
        (s.view.ended, s.view.code, s.view.why, s.input) = (Some(now), code, why.clone(), None);
        let v = s.view.clone();
        let Some(why) = why else { return Ok(()) };
        // How it ended is only worth a line if it was not as planned.
        let detail = format!("{why}: {}", v.text);
        if v.here {
            let who = self.person_of(&v.peer);
            self.log(Kind::Access, &who, Some(&v.peer), "Direct use ended early", &detail, false, Some(id))
        } else {
            self.log_me(Kind::Access, "Direct use ended early", &detail, false, Some(id))
        }
    }
    pub fn direct_stop(&mut self, id: &JobId) -> Result<()> {
        let s = self.direct.get(id).ok_or_else(|| PsError::NotFound("This is not open any more".into()))?;
        s.stop.cancel();
        Ok(())
    }
    pub fn direct_client_gone(&self, client: u64) {
        self.direct.values().filter(|s| s.client == Some(client)).for_each(|s| s.stop.cancel());
    }
    pub fn direct_output(&mut self, id: &JobId, text: &str) {
        if let Some(s) = self.direct.get_mut(id) {
            s.tail.push_str(text);
            if s.tail.len() > 2 * TAIL {
                s.tail = last_text(&s.tail, TAIL).to_string();
            }
        }
    }
    pub fn direct_text(&self, id: &JobId) -> Option<String> {
        self.direct.get(id).map(|s| last_text(&s.tail, TAIL).to_string())
    }
    /// `None`: not a direct use.
    pub fn direct_input(&self, id: &JobId) -> Option<Result<&mpsc::Sender<StreamFrame>>> {
        self.direct.get(id).map(|s| s.input.as_ref().ok_or_else(|| PsError::NotReady("This is closed".into())))
    }
}

pub async fn turn_on(app: &Arc<App>, peer: PeerId, agents: bool) -> Result<()> {
    not_admin()?;
    app.hub
        .with(move |s| {
            if peer == s.me || !s.my_own(&peer) {
                return Err(PsError::NotAllowed("Only one of your own PCs can use this PC directly".into()));
            }
            let since = s.now();
            let name = s.pc_name(&peer);
            let detail = format!("{name}{}", if agents { ", also its AI agents" } else { "" });
            s.log_me(Kind::Access, "Direct use of this PC turned on", &detail, true, None)?;
            s.meta.direct = Some(DirectGrant { peer, agents, since });
            s.save_meta()
        })
        .await?;
    app.changed().await
}
pub async fn turn_off(app: &Arc<App>) -> Result<()> {
    app.hub
        .with(|s| {
            if let Some(g) = s.meta.direct.take() {
                s.save_meta()?;
                let name = s.pc_name(&g.peer);
                s.log_me(Kind::Access, "Direct use of this PC turned off", &name, true, None)?;
            }
            Ok(())
        })
        .await?;
    app.changed().await
}
fn not_admin() -> Result<()> {
    // The test build may: the test PCs of GitHub always run as administrator.
    if crate::os::is_admin() && !cfg!(feature = "fake") {
        return Err(PsError::NotReady("Corevoy runs as administrator there. Start it as a normal user for direct use".into()));
    }
    Ok(())
}

/// Counts what goes through, for the progress.
struct Counted<T>(T, Arc<AtomicU64>);
impl<T: AsyncRead + Unpin> AsyncRead for Counted<T> {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<std::io::Result<()>> {
        let had = buf.filled().len();
        let r = Pin::new(&mut self.0).poll_read(cx, buf);
        self.1.fetch_add((buf.filled().len() - had) as u64, Relaxed);
        r
    }
}
impl<T: AsyncWrite + Unpin> AsyncWrite for Counted<T> {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<std::io::Result<usize>> {
        let r = Pin::new(&mut self.0).poll_write(cx, buf);
        if let Poll::Ready(Ok(n)) = &r {
            self.1.fetch_add(*n as u64, Relaxed);
        }
        r
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.0).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.0).poll_shutdown(cx)
    }
}

impl App {
    async fn direct_check(&self, from: &PeerId, agent: bool) -> Result<()> {
        let from = from.clone();
        self.hub.read(move |s| s.direct_gate(&from, agent)).await
    }
    /// Resolves with the reason when an open direct use must end.
    async fn direct_over(&self, from: &PeerId, agent: bool, stop: &CancellationToken) -> String {
        let mut rev = self.trust_rev.subscribe();
        loop {
            if self.direct_check(from, agent).await.is_err() {
                return "Direct use was turned off".into();
            }
            tokio::select! {
                _ = timeout(RECHECK, rev.changed()) => {}
                _ = stop.cancelled() => return "Stopped at the PC".into(),
                _ = self.quit.cancelled() => return "Corevoy was closed there".into(),
            }
        }
    }
    async fn direct_done(&self, id: &JobId, code: Option<i32>, why: Option<String>) -> Result<()> {
        let id = id.clone();
        self.hub.with(move |s| s.direct_end(&id, code, why)).await
    }
    async fn direct_open(&self, peer: &PeerId, here: bool, kind: DirectKind, text: String, agent: bool, client: Option<u64>) -> Result<(JobId, CancellationToken)> {
        let peer = peer.clone();
        self.hub.with(move |s| s.direct_begin(&peer, here, kind, &text, agent, client)).await
    }
    /// Shows how far a file is, until it is dropped.
    async fn direct_progress(&self, id: &JobId, done: &AtomicU64, all: u64) -> std::convert::Infallible {
        let mut t = interval(Duration::from_millis(500));
        let mut last = None;
        loop {
            t.tick().await;
            let p = Some((done.load(Relaxed).saturating_mul(100) / all.max(1)).min(100) as u8);
            if p != last {
                last = p;
                let id = id.clone();
                let _ = self
                    .hub
                    .with(move |s| {
                        if let Some(x) = s.direct.get_mut(&id) {
                            x.view.percent = p;
                        }
                        Ok(())
                    })
                    .await;
            }
        }
    }
}

// ---- the PC that is used

/// Everything another PC asks for directly. The caller's identity is already proven by the connection.
pub async fn serve(app: &Arc<App>, from: &PeerId, agent: bool, ask: DirectAsk, mut io: PeerIo) -> Result<()> {
    let ready = async {
        app.direct_check(from, agent).await?;
        not_admin()
    };
    if let Err(e) = ready.await {
        tracing::info!("direct use refused: {e}");
        return io.reply(&PeerReply::Err(e)).await;
    }
    let r = match ask {
        DirectAsk::Run { command, folder, size, input } => return serve_run(app, from, agent, (command, folder, size, input), io).await,
        DirectAsk::Hello => app.direct_hello().await.map(|h| PeerReply::Direct(DirectReply::Hello(h))),
        DirectAsk::List { path } => blocking(move || files::list(path.as_deref())).await.map(|f| PeerReply::Direct(DirectReply::Folder(f))),
        DirectAsk::Get { path } => return serve_get(app, from, agent, path, io).await,
        DirectAsk::Put { folder, name, size, replace } => return serve_put(app, from, agent, (folder, name, size, replace), io).await,
    };
    io.reply(&r.unwrap_or_else(PeerReply::Err)).await
}
impl App {
    async fn direct_hello(&self) -> Result<DirectHello> {
        let agents = self.hub.read(|s| Ok(s.meta.direct.as_ref().is_some_and(|g| g.agents))).await?;
        let home = files::home()?;
        Ok(DirectHello { user: ps_core::pc::user_name().unwrap_or_default(), home: home.to_string_lossy().into_owned(), windows: cfg!(windows), agents })
    }
}

type Run = (Option<String>, Option<String>, (u16, u16), bool);
async fn serve_run(app: &Arc<App>, from: &PeerId, agent: bool, (command, folder, size, input): Run, mut io: PeerIo) -> Result<()> {
    let kind = if command.is_some() { DirectKind::Command } else { DirectKind::Terminal };
    let start = async {
        if command.as_ref().is_some_and(|c| c.trim().is_empty() || c.len() > MAX_COMMAND || c.contains('\0')) {
            return Err(PsError::BadInput("This command is empty or too long".into()));
        }
        let dir = blocking(move || {
            let d = files::whole(folder.as_deref())?;
            if d.is_dir() { Ok(d) } else { Err(PsError::NotFound(format!("The folder {} does not exist", d.display()))) }
        })
        .await?;
        let (id, stop) = app.direct_open(from, true, kind, command.clone().unwrap_or_default(), agent, None).await?;
        let r = blocking({
            let h = tokio::runtime::Handle::current();
            move || {
                let _in = h.enter();
                match command {
                    Some(c) => direct_run::command(&c, &dir, input),
                    None => direct_run::terminal(&dir, size),
                }
            }
        })
        .await;
        match r {
            Ok(p) => Ok((id, stop, p)),
            Err(e) => {
                app.direct_done(&id, None, Some(e.sentence())).await?;
                Err(e)
            }
        }
    };
    let (id, stop, (mut proc, running)) = match start.await {
        Ok(x) => x,
        Err(e) => return io.reply(&PeerReply::Err(e)).await,
    };
    if let Err(e) = io.reply(&PeerReply::Direct(DirectReply::Go)).await {
        drop(running);
        app.direct_done(&id, None, Some("The connection was cut".into())).await?;
        return Err(e);
    }
    let gone = io.closed();
    let (tx, output) = mpsc::channel(16);
    let join = io.join_proc(Proc { input: proc.input, output });
    tokio::pin!(join);
    let pass_on = async {
        let mut code = None;
        while let Some(f) = proc.output.recv().await {
            if let StreamFrame::Exit(c) = &f {
                code = Some(*c);
            }
            if tx.send(f).await.is_err() {
                break;
            }
        }
        code
    };
    enum End {
        Exit(Option<i32>),
        Over(String),
        Cut,
    }
    let end = tokio::select! {
        c = pass_on => End::Exit(c),
        why = app.direct_over(from, agent, &stop) => End::Over(why),
        _ = gone => End::Cut,
        _ = &mut join => End::Cut,
    };
    // First the programs, then the news about it.
    drop(running);
    let (code, why) = match end {
        End::Exit(c) => (c, None),
        End::Over(why) => {
            let last = StreamFrame::State(JobState::Stopped { message: why.clone() });
            let _ = tokio::select! { r = timeout(Duration::from_secs(3), tx.send(last)) => r.is_ok(), _ = &mut join => false };
            (None, Some(why))
        }
        End::Cut => {
            // The other side closed it, or the network did.
            app.direct_done(&id, None, None).await?;
            return Ok(());
        }
    };
    app.direct_done(&id, code, why).await?;
    drop(tx);
    let _ = timeout(WAIT, join).await;
    Ok(())
}

async fn serve_get(app: &Arc<App>, from: &PeerId, agent: bool, path: String, mut io: PeerIo) -> Result<()> {
    let start = async {
        let (p, f, size) = blocking(move || files::open(&path)).await?;
        let (id, stop) = app.direct_open(from, true, DirectKind::Get, p.to_string_lossy().into_owned(), agent, None).await?;
        Ok((id, stop, f, size))
    };
    let (id, stop, f, size) = match start.await {
        Ok(x) => x,
        Err(e) => return io.reply(&PeerReply::Err(e)).await,
    };
    let count = Arc::new(AtomicU64::new(0));
    let mut f = Counted(tokio::fs::File::from_std(f), count.clone());
    let r = tokio::select! {
        r = async {
            io.reply(&PeerReply::Direct(DirectReply::File { size })).await?;
            io.send_raw_from(size, &mut f).await
        } => r,
        why = app.direct_over(from, agent, &stop) => Err(PsError::NotAllowed(why)),
        never = app.direct_progress(&id, &count, size) => match never {},
    };
    app.direct_done(&id, None, r.as_ref().err().map(PsError::sentence)).await?;
    match r {
        Ok(()) => io.finish().await,
        Err(e) => {
            io.abort();
            Err(e)
        }
    }
}

async fn serve_put(app: &Arc<App>, from: &PeerId, agent: bool, (folder, name, size, replace): (String, String, u64, bool), mut io: PeerIo) -> Result<()> {
    let start = async {
        if size > MAX_FILE {
            return Err(PsError::BadInput("This file is too big".into()));
        }
        let n = name.clone();
        let (dir, free) = blocking(move || files::may_put(&folder, &n, replace)).await?;
        if !free {
            return Ok(None);
        }
        let text = dir.join(&name).to_string_lossy().into_owned();
        let new = blocking(move || files::NewFile::in_dir(&dir)).await?;
        let w = new.writer()?;
        let (id, stop) = app.direct_open(from, true, DirectKind::Put, text, agent, None).await?;
        Ok(Some((id, stop, new, w)))
    };
    let (id, stop, new, w) = match start.await {
        Ok(Some(x)) => x,
        Ok(None) => return io.reply(&PeerReply::Direct(DirectReply::Exists)).await,
        Err(e) => return io.reply(&PeerReply::Err(e)).await,
    };
    let count = Arc::new(AtomicU64::new(0));
    let mut w = Counted(tokio::fs::File::from_std(w), count.clone());
    let r = tokio::select! {
        r = async {
            io.reply(&PeerReply::Direct(DirectReply::Go)).await?;
            let (got, _) = io.recv_raw_to(size, &mut w).await?;
            if got != size {
                return Err(PsError::Internal("The file changed while it was sent".into()));
            }
            Ok(())
        } => r,
        why = app.direct_over(from, agent, &stop) => Err(PsError::NotAllowed(why)),
        never = app.direct_progress(&id, &count, size) => match never {},
    };
    // Closed before it gets its name.
    drop(w);
    let r = match r {
        Ok(()) => blocking(move || new.save(&name, replace)).await,
        Err(e) => Err(e),
    };
    let (reply, why) = match r {
        Ok(Some(_)) => (PeerReply::Direct(DirectReply::Done), None),
        Ok(None) => (PeerReply::Direct(DirectReply::Exists), Some("A file with this name came first".to_string())),
        Err(e) => (PeerReply::Err(e.clone()), Some(e.sentence())),
    };
    app.direct_done(&id, None, why).await?;
    io.reply(&reply).await?;
    io.finish().await
}

// ---- the PC that uses

/// Is it one of mine, and new enough?
async fn target(app: &Arc<App>, peer: &PeerId) -> Result<String> {
    let p = peer.clone();
    app.hub
        .read(move |s| {
            let name = s.pc_name(&p);
            if p == s.me || !s.my_own(&p) {
                return Err(PsError::NotAllowed(format!("{name} is not one of your own PCs. Only those can be used directly")));
            }
            let theirs = s.peers.get(&p).map(|x| x.version.clone()).unwrap_or_default();
            // An unknown version is given a try.
            if !theirs.is_empty() && theirs != VERSION && !crate::parts::since(&theirs, SINCE) {
                return Err(PsError::NotReady(format!("{name} has Corevoy {theirs}. Direct use needs {}.{}.{} or newer there", SINCE.0, SINCE.1, SINCE.2)));
            }
            Ok(name)
        })
        .await
}
fn strange() -> PsError {
    PsError::Internal("The other PC gave a strange answer".into())
}
async fn call(app: &Arc<App>, peer: &PeerId, agent: bool, ask: DirectAsk) -> Result<DirectReply> {
    target(app, peer).await?;
    match app.net_ready().await?.call(peer, PeerRequest::Direct { agent, ask }).await? {
        PeerReply::Direct(r) => Ok(r),
        _ => Err(strange()),
    }
}
async fn open(app: &Arc<App>, peer: &PeerId, agent: bool, ask: DirectAsk) -> Result<(DirectReply, PeerIo)> {
    target(app, peer).await?;
    match app.net_ready().await?.open(peer, PeerRequest::Direct { agent, ask }).await? {
        (PeerReply::Direct(r), io) => Ok((r, io)),
        _ => Err(strange()),
    }
}
/// Texts of another PC are shown in a window: short, and no tricks.
pub async fn hello(app: &Arc<App>, peer: &PeerId, agent: bool) -> Result<DirectHello> {
    match call(app, peer, agent, DirectAsk::Hello).await? {
        DirectReply::Hello(h) => Ok(DirectHello { user: clean_name(&h.user, 60), ..h }),
        _ => Err(strange()),
    }
}
pub async fn list(app: &Arc<App>, peer: &PeerId, path: Option<String>, agent: bool) -> Result<DirectFolder> {
    match call(app, peer, agent, DirectAsk::List { path }).await? {
        DirectReply::Folder(f) => Ok(f),
        _ => Err(strange()),
    }
}

pub struct RunAsk {
    pub peer: PeerId,
    pub command: Option<String>,
    pub folder: Option<String>,
    pub size: (u16, u16),
    pub agent: bool,
}
pub async fn run(app: &Arc<App>, client: u64, r: RunAsk) -> Result<JobId> {
    let RunAsk { peer, command, folder, size, agent } = r;
    let kind = if command.is_some() { DirectKind::Command } else { DirectKind::Terminal };
    let text = command.clone().unwrap_or_default();
    let (reply, io) = open(app, &peer, agent, DirectAsk::Run { command, folder, size, input: false }).await?;
    if !matches!(reply, DirectReply::Go) {
        return Err(strange());
    }
    // If this fails, dropping the stream ends it there too.
    let (id, stop) = app.direct_open(&peer, false, kind, text, agent, Some(client)).await?;
    let (tx, rx) = io.into_frames();
    let here = id.clone();
    app.hub
        .with(move |s| {
            // The window may have closed while the other PC answered.
            let there = s.clients.contains_key(&client);
            if let Some(x) = s.direct.get_mut(&here) {
                x.input = Some(tx);
                if !there {
                    x.stop.cancel();
                }
            }
            Ok(())
        })
        .await?;
    let (a, i) = (app.clone(), id.clone());
    app.spawn("direct use", async move { follow(&a, &i, rx, stop).await });
    Ok(id)
}
async fn follow(app: &Arc<App>, id: &JobId, mut rx: mpsc::Receiver<StreamFrame>, stop: CancellationToken) -> Result<()> {
    let (mut out, mut err) = (Utf8::default(), Utf8::default());
    let (code, why) = loop {
        let f = tokio::select! {
            f = rx.recv() => f,
            _ = stop.cancelled() => break (None, None),
        };
        match f {
            Some(StreamFrame::Out(b)) => app.show(id, out.push(&b), false).await?,
            Some(StreamFrame::Err(b)) => app.show(id, err.push(&b), true).await?,
            Some(StreamFrame::Exit(c)) => break (Some(c), None),
            Some(StreamFrame::State(JobState::Stopped { message })) => break (None, Some(clean_name(&message, 200))),
            Some(_) => {}
            None => break (None, Some("The connection was cut".into())),
        }
    };
    app.show(id, out.end(), false).await?;
    app.show(id, err.end(), true).await?;
    app.direct_done(id, code, why).await
}

/// The new file, in `to` or in Downloads. Another file is never replaced: the new one gets a number.
pub async fn get(app: &Arc<App>, client: u64, peer: &PeerId, path: String, to: Option<String>, agent: bool) -> Result<String> {
    let dir = match to {
        Some(t) => files::whole(Some(&t))?,
        None => crate::os::downloads().ok_or_else(|| PsError::NotFound("There is no Downloads folder on this PC".into()))?,
    };
    // Before anything is asked for: is there a place for it?
    let new = blocking(move || files::NewFile::in_dir(&dir)).await?;
    // `/` ends a folder on both systems, `\` only on Windows, where whole paths have a `:` or start with it.
    let windows = path.starts_with('\\') || path.get(1..2) == Some(":");
    let name = files::local_name(&path, windows);
    let (reply, mut io) = open(app, peer, agent, DirectAsk::Get { path: path.clone() }).await?;
    let DirectReply::File { size } = reply else { return Err(strange()) };
    let (id, stop) = app.direct_open(peer, false, DirectKind::Get, path, agent, Some(client)).await?;
    let count = Arc::new(AtomicU64::new(0));
    let mut w = Counted(tokio::fs::File::from_std(new.writer()?), count.clone());
    let r = tokio::select! {
        r = async {
            let (got, _) = io.recv_raw_to(size.min(MAX_FILE), &mut w).await?;
            if got == size { Ok(()) } else { Err(strange()) }
        } => r,
        _ = stop.cancelled() => Err(PsError::NotReady("Stopped".into())),
        never = app.direct_progress(&id, &count, size) => match never {},
    };
    drop(w);
    let r = match r {
        Ok(()) => blocking(move || new.save_beside(&name)).await,
        Err(e) => {
            io.abort();
            Err(e)
        }
    };
    app.direct_done(&id, None, r.as_ref().err().map(PsError::sentence)).await?;
    r.map(|p| p.to_string_lossy().into_owned())
}
/// `false`: a file with this name is there. It was not touched.
pub async fn put(app: &Arc<App>, client: u64, peer: &PeerId, path: String, folder: String, replace: bool, agent: bool) -> Result<bool> {
    let (p, f, size) = blocking(move || files::open(&path)).await?;
    let name = p.file_name().and_then(|n| n.to_str()).ok_or_else(|| PsError::BadInput("This file name cannot be sent".into()))?.to_string();
    let (reply, mut io) = open(app, peer, agent, DirectAsk::Put { folder, name, size, replace }).await?;
    match reply {
        DirectReply::Go => {}
        DirectReply::Exists => return Ok(false),
        _ => return Err(strange()),
    }
    let (id, stop) = app.direct_open(peer, false, DirectKind::Put, p.to_string_lossy().into_owned(), agent, Some(client)).await?;
    let count = Arc::new(AtomicU64::new(0));
    let mut f = Counted(tokio::fs::File::from_std(f), count.clone());
    let r = tokio::select! {
        r = async {
            io.send_raw_from(size, &mut f).await?;
            // The other PC may still write to a slow disk.
            match io.recv_reply(Duration::from_secs(300)).await? {
                PeerReply::Direct(DirectReply::Done) => Ok(true),
                PeerReply::Direct(DirectReply::Exists) => Ok(false),
                PeerReply::Err(e) => Err(e),
                _ => Err(strange()),
            }
        } => r,
        _ = stop.cancelled() => Err(PsError::NotReady("Stopped".into())),
        never = app.direct_progress(&id, &count, size) => match never {},
    };
    let why = match &r {
        Ok(true) => None,
        Ok(false) => Some("A file with this name is there".into()),
        Err(e) => Some(e.sentence()),
    };
    app.direct_done(&id, None, why).await?;
    if r.is_err() {
        io.abort();
    }
    r
}
