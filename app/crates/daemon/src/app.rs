//! Shared handles of the parts, and the start of the program.
use crate::{config::Config, hub::Hub, state::*, store::Store};
use ps_core::{
    audit::Kind,
    traits::Spaces,
    types::{JobId, PeerId, ProjectId, PsError, Result},
};
use ps_files::{BlobStore, Versions};
use ps_net::{Net, NetConfig};
use std::{
    collections::{HashMap, HashSet},
    future::Future,
    path::Path,
    sync::{Arc, Mutex, OnceLock, RwLock},
    time::{Duration, Instant},
};
use tokio::sync::{watch, Notify, Semaphore};
use tokio_util::sync::CancellationToken;

pub struct App {
    pub cfg: Config,
    pub me: PeerId,
    pub hub: Hub,
    net: OnceLock<Arc<Net>>,
    net_up: watch::Sender<bool>,
    pub spaces: watch::Sender<Option<Arc<dyn Spaces>>>,
    pub blobs: Arc<BlobStore>,
    pub versions: Arc<Versions>,
    pub parts: Arc<crate::parts::Parts>,
    /// Counts up after every change of trust or sharing; open streams check again then.
    pub trust_rev: watch::Sender<u64>,
    pub view_wake: Arc<Notify>,
    /// A waiting job may start now.
    pub jobs_wake: Notify,
    /// Somebody wants to know what other PCs offer.
    pub watch_rev: watch::Sender<u64>,
    /// Talk to all PCs now.
    pub sync_rev: watch::Sender<u64>,
    /// Limits must be computed again now.
    pub limit_wake: Notify,
    pub quit: CancellationToken,
    /// Memory for big files that pass through, in MiB.
    pub memory: Arc<Semaphore>,
    pub known: RwLock<HashSet<PeerId>>,
    pub person: RwLock<(String, String)>,
    project_locks: Mutex<HashMap<ProjectId, Arc<tokio::sync::Mutex<()>>>>,
    pub limits: tokio::sync::Mutex<crate::spaces::Applied>,
}
pub const MEMORY_MIB: u32 = 256;

impl App {
    pub fn net(&self) -> Result<&Arc<Net>> {
        self.net.get().ok_or_else(|| PsError::NotReady("The connection part is still starting".into()))
    }
    /// For actions of the user: right after the start the connection part needs a moment.
    pub async fn net_ready(&self) -> Result<&Arc<Net>> {
        let mut up = self.net_up.subscribe();
        let _ = tokio::time::timeout(Duration::from_secs(20), up.wait_for(|x| *x)).await;
        self.net()
    }
    /// To the windows, in order. Slows down for a slow reader, and drops it if it stands still.
    pub async fn show(&self, id: &JobId, text: String, err: bool) -> Result<()> {
        if text.is_empty() {
            return Ok(());
        }
        let id = id.clone();
        let mut ok = self.hub.read(move |s| Ok(s.output(&id, text, err))).await?;
        let start = Instant::now();
        while !ok {
            tokio::time::sleep(Duration::from_millis(20)).await;
            let late = start.elapsed() > Duration::from_secs(10);
            ok = self
                .hub
                .read(move |s| {
                    if late {
                        s.drop_slow();
                    }
                    Ok(late || !s.clients.values().any(|c| c.subscribed && c.slow()))
                })
                .await?;
        }
        Ok(())
    }
    pub fn space(&self) -> Result<Arc<dyn Spaces>> {
        self.spaces.borrow().clone().ok_or_else(|| PsError::NotReady("This PC is getting ready".into()))
    }
    /// One change of a project's files at a time.
    pub fn project_lock(&self, p: &ProjectId) -> Arc<tokio::sync::Mutex<()>> {
        let mut m = self.project_locks.lock().unwrap_or_else(|e| e.into_inner());
        m.retain(|_, l| Arc::strong_count(l) > 1);
        m.entry(p.clone()).or_default().clone()
    }
    pub async fn hold_memory(&self, bytes: u64) -> Result<tokio::sync::OwnedSemaphorePermit> {
        let n = (bytes.div_ceil(1 << 20)).clamp(1, u64::from(MEMORY_MIB)) as u32;
        self.memory.clone().acquire_many_owned(n).await.map_err(|_| PsError::Internal("closing".into()))
    }
    /// A task that ends with the program. An error is written to the technical log.
    pub fn spawn(self: &Arc<Self>, name: &'static str, f: impl Future<Output = Result<()>> + Send + 'static) {
        let quit = self.quit.clone();
        tokio::spawn(async move {
            tokio::select! {
                r = f => if let Err(e) = r { tracing::warn!("{name}: {e}") },
                _ = quit.cancelled() => {}
            }
        });
    }
    /// After every change of groups, passes, names, sharing or pause: remembers who is known, ends
    /// what is no longer allowed, and tells open streams to check again.
    pub async fn changed(self: &Arc<Self>) -> Result<()> {
        let app = self.clone();
        let actions = self
            .hub
            .with(move |s| {
                let known = s.callers().into_iter().collect();
                *app.known.write().unwrap_or_else(|e| e.into_inner()) = known;
                *app.person.write().unwrap_or_else(|e| e.into_inner()) = (s.meta.person.clone(), s.meta.pc_name.clone());
                s.enforce()
            })
            .await?;
        self.trust_rev.send_modify(|v| *v += 1);
        self.sync_rev.send_modify(|v| *v += 1);
        self.limit_wake.notify_one();
        self.jobs_wake.notify_one();
        self.act_on(actions);
        Ok(())
    }
    pub fn act_on(self: &Arc<Self>, actions: Vec<Action>) {
        if !actions.is_empty() {
            self.trust_rev.send_modify(|v| *v += 1);
        }
        for a in actions {
            let app = self.clone();
            self.spawn("access", async move { crate::sharer::act(&app, a).await });
        }
    }
}

/// Runs CPU or disk work away from the async threads.
pub async fn blocking<R: Send + 'static>(f: impl FnOnce() -> Result<R> + Send + 'static) -> Result<R> {
    tokio::task::spawn_blocking(f).await.map_err(|_| PsError::Internal("a worker stopped".into()))?
}

fn load_key(data: &Path) -> Result<ed25519_dalek::SigningKey> {
    const PURPOSE: &[u8] = b"corevoy key of this PC v1";
    let path = data.join("key.bin");
    let io = |e: std::io::Error| PsError::Internal(format!("key file: {e}"));
    match std::fs::read(&path) {
        Ok(b) => {
            let raw: [u8; 32] =
                crate::os::unprotect(&b, PURPOSE)?.try_into().map_err(|_| PsError::Internal("The key file of this PC is damaged".into()))?;
            Ok(ed25519_dalek::SigningKey::from_bytes(&raw))
        }
        // Never make a new key over an old one that cannot be read: groups know the old key.
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(io(e)),
        Err(_) if data.join("corevoy.db").exists() => Err(PsError::NotReady("The key file of this PC is missing".into())),
        Err(_) => {
            let key = ed25519_dalek::SigningKey::from_bytes(&rand::random());
            let tmp = data.join("key.tmp");
            crate::os::write_private(&tmp, &crate::os::protect(&key.to_bytes(), PURPOSE)?).map_err(io)?;
            std::fs::rename(&tmp, &path).map_err(io)?;
            Ok(key)
        }
    }
}

/// Ctrl+C, and on Linux also the usual signal at the end of a session.
async fn told_to_end() {
    #[cfg(unix)]
    if let Ok(mut term) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = term.recv() => {}
        }
        return;
    }
    let _ = tokio::signal::ctrl_c().await;
}

/// Runs until the program is told to end.
pub async fn run(cfg: Config) -> Result<()> {
    // The pipe comes first: it is also the lock against a second copy of this program.
    let pipe = crate::os::Door::first(&cfg.address()?)?;
    crate::os::private_dir(&cfg.data).map_err(|e| PsError::Internal(format!("data folder: {e}")))?;
    crate::logfile::start(&cfg.data.join("log"));
    tracing::info!("start {VERSION}, instance {}", cfg.instance);

    let (data, offset) = (cfg.data.clone(), cfg.clock_offset);
    let (state, key) = blocking(move || {
        let key = load_key(&data)?;
        let store = Store::open(&data.join("corevoy.db"))?;
        Ok((State::load(store, data.clone(), key.clone(), ps_metrics::facts(), offset)?, key))
    })
    .await?;
    let me = state.me.clone();
    let relay = state.meta.settings.relay.clone();
    let addrs: Vec<(PeerId, Vec<u8>)> = state.peers.iter().map(|(k, p)| (k.clone(), p.rec.addr.clone())).filter(|(_, a)| !a.is_empty()).collect();
    let view_wake = Arc::new(Notify::new());
    let wake = view_wake.clone();
    let (hub, thread) = Hub::start(state, move || wake.notify_one())?;
    let app = Arc::new(App {
        blobs: Arc::new(BlobStore::open(cfg.data.join("blobs"))?),
        versions: Arc::new(Versions::open(cfg.data.join("versions"))?),
        parts: Arc::new(crate::parts::Parts::open(cfg.data.join("parts"))),
        cfg,
        me,
        hub,
        net: OnceLock::new(),
        net_up: watch::Sender::new(false),
        spaces: watch::Sender::new(None),
        trust_rev: watch::Sender::new(0),
        view_wake,
        jobs_wake: Notify::new(),
        sync_rev: watch::Sender::new(0),
        watch_rev: watch::Sender::new(0),
        limit_wake: Notify::new(),
        quit: CancellationToken::new(),
        memory: Arc::new(Semaphore::new(MEMORY_MIB as usize)),
        known: RwLock::default(),
        person: RwLock::default(),
        project_locks: Mutex::default(),
        limits: Default::default(),
    });
    app.changed().await?;
    app.hub.with(|s| s.log_app(Kind::Access, "App started", "", true)).await?;
    app.spawn("window view", crate::view::publish(app.clone()));
    app.spawn("pipe", crate::pipe::serve(pipe, app.clone()));

    let net_cfg = NetConfig { key, relay, bind: app.cfg.bind, discover_local: app.cfg.discover };
    let net = Net::start(net_cfg, Arc::new(crate::sharer::Handler(app.clone()))).await?;
    for (p, a) in addrs {
        let _ = net.remember(&p, a);
    }
    let _ = app.net.set(net.clone());
    app.net_up.send_replace(true);
    app.spawn("spaces", crate::spaces::keep(app.clone()));
    app.spawn("limits", crate::limit::run(app.clone()));
    app.spawn("shared jobs", crate::sharer::watch_jobs(app.clone()));
    app.spawn("peers", crate::sync::run(app.clone()));
    app.spawn("pairing", crate::groups::pair_events(app.clone()));
    app.spawn("jobs", crate::user::schedule(app.clone()));
    app.spawn("upkeep", crate::upkeep::run(app.clone()));

    tokio::select! {
        () = told_to_end() => {}
        _ = app.quit.cancelled() => {}
    }
    tracing::info!("stop");
    app.quit.cancel();
    let _ = tokio::time::timeout(Duration::from_secs(3), net.close()).await;
    // Dropping the last handle ends the state thread after its last work.
    drop(app);
    let end = Duration::from_secs(3);
    let _ = tokio::time::timeout(end, tokio::task::spawn_blocking(move || thread.join())).await;
    Ok(())
}
