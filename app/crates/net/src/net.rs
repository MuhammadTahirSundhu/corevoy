//! The endpoint, connections to known PCs, and requests.
use crate::{
    addr::{relays, Addr},
    discover::{self, Lan},
    lock,
    pair::{self, Pairing},
    short, to_endpoint, to_peer,
    wire::{code, conn_err, cut, encode, read_frame, write_all, PeerIo},
};
use async_trait::async_trait;
use ed25519_dalek::SigningKey;
use iroh::{
    endpoint::{presets, BindOpts, Connection, Incoming, IncomingAddr, QuicTransportConfig, VarInt},
    Endpoint, NetReportConfig, RelayMode, RelayUrl, SecretKey, TransportAddr,
};
use ps_core::{
    api::{LinkView, Relay, WhyOff},
    peer::{Live, PeerReply, PeerRequest, ALPN, ALPN_PAIR, MAX_FRAME},
    types::{PeerId, PsError, Result},
};
use std::{
    collections::HashMap,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};
use tokio::{
    sync::{mpsc, Notify, OwnedSemaphorePermit, Semaphore},
    time::timeout,
};
use tokio_util::sync::CancellationToken;

pub(crate) const DIAL_TIME: Duration = Duration::from_secs(10);
const HANDSHAKE_TIME: Duration = Duration::from_secs(10);
/// While many handshakes run, one from an address where no known PC was seen ends sooner. Without
/// such a crowd a slow PC keeps the full time.
const STRANGER_HANDSHAKE_TIME: Duration = Duration::from_secs(4);
/// A caller must send its whole request within this time.
const REQUEST_TIME: Duration = Duration::from_secs(10);
/// How often open connections are checked against `known`.
const RECHECK: Duration = Duration::from_secs(30);
/// The other side sends `Live` once a second.
const LIVE_TIME: Duration = Duration::from_secs(8);
/// Late packets of a PC that just died have come by then. What is left of `LIVE_TIME` is longer
/// than the 5 s between keep-alives, so a connection that works is never fully silent in it.
const SETTLE: Duration = Duration::from_secs(2);
const PAUSES: [u64; 7] = [1, 2, 4, 8, 15, 30, 60];

const MAX_HANDSHAKES: usize = 32;
const MAX_HANDSHAKES_PER_IP: u32 = 8;
/// More places, only for addresses where a known PC really was. Who calls is proved only by the
/// handshake, so the address is all there is to choose by. Strangers cannot use these up.
const KEPT_HANDSHAKES: usize = 16;
const KEPT_HANDSHAKES_PER_IP: u32 = 4;
/// Of the 16 addresses that are dialed, so many at most come from mDNS.
const MAX_LAN_ADDRS: usize = 8;
const MAX_CONNS_PER_PEER: usize = 4;
/// Requests of one PC that are open at the same time, over all its connections.
const MAX_STREAMS: usize = 256;
/// Requests of one PC that are being read at the same time (each up to 1 MiB of memory).
const MAX_READING: usize = 32;
/// Before a PC is known it gets almost nothing.
const STRANGER_STREAMS: u32 = 1;
const STRANGER_WINDOW: u32 = 64 * 1024;
const STREAM_WINDOW: u32 = 8 << 20;
const CONN_WINDOW: u32 = 24 << 20;

#[async_trait]
pub trait PeerHandler: Send + Sync {
    /// One request of a known PC. `from` is the key that the connection proved.
    /// Runs in its own task. Must still check `ps_core::trust` access for this request.
    async fn handle(&self, from: PeerId, req: PeerRequest, io: PeerIo);
    /// Is this PC in any roster or pass right now? Fast, no waiting. Strangers are refused before
    /// anything of them is read; open connections are asked again every 30 s.
    fn known(&self, peer: &PeerId) -> bool;
    /// Name of the person and of this PC. Sent only to a PC that proved the invite code.
    fn person(&self) -> (String, String);
}

pub struct NetConfig {
    pub key: SigningKey,
    pub relay: Relay,
    /// `None`: all network cards, on a port that stays the same for this key if it is free.
    pub bind: Option<SocketAddr>,
    pub discover_local: bool,
}

/// Dropping the last `Arc<Net>` stops everything; `close` does it in a clean way.
pub struct Net {
    pub(crate) inner: Arc<Inner>,
}
struct Live0 {
    /// `None` only while the endpoint is made again.
    ep: Option<Endpoint>,
    relays: Vec<RelayUrl>,
    token: CancellationToken,
}
pub(crate) struct Inner {
    pub me: PeerId,
    key: SigningKey,
    bind: Option<SocketAddr>,
    discover: bool,
    pub handler: Arc<dyn PeerHandler>,
    live: Mutex<Live0>,
    switching: tokio::sync::Mutex<()>,
    peers: Mutex<HashMap<PeerId, Arc<Peer>>>,
    book: Mutex<HashMap<PeerId, Addr>>,
    pub lan: Lan,
    places: Places,
    pub pairing: Pairing,
    pub token: CancellationToken,
}
struct Peer {
    id: PeerId,
    /// Newest last. False: it seems dead, so nothing new is opened on it, but what runs may go on.
    conns: Mutex<Vec<(Connection, bool)>>,
    dialing: tokio::sync::Mutex<()>,
    failed: Mutex<Option<(Instant, PsError)>>,
    /// A new connection or a new address.
    poke: Notify,
    /// An address was heard that no open connection uses: maybe the PC started again there.
    moved: AtomicBool,
    streams: Arc<Semaphore>,
    reading: Arc<Semaphore>,
}
impl Peer {
    fn live(&self) -> Option<Connection> {
        let mut c = lock(&self.conns);
        c.retain(|c| c.0.close_reason().is_none());
        c.iter().rev().find(|c| c.1).map(|c| c.0.clone())
    }
    fn doubt(&self, id: usize) {
        lock(&self.conns).iter_mut().filter(|c| c.0.stable_id() == id).for_each(|c| c.1 = false);
    }
}

/// The same port after a restart, so the last known address of this PC stays right.
fn own_port(me: &PeerId) -> u16 {
    let h = blake3::hash(me.0.as_bytes());
    42_000 + u16::from_le_bytes([h.as_bytes()[0], h.as_bytes()[1]]) % 6_000
}
fn transport() -> QuicTransportConfig {
    QuicTransportConfig::builder()
        .max_concurrent_bidi_streams(VarInt::from_u32(STRANGER_STREAMS))
        .max_concurrent_uni_streams(VarInt::from_u32(0))
        .datagram_receive_buffer_size(None)
        .receive_window(VarInt::from_u32(STRANGER_WINDOW))
        .stream_receive_window(VarInt::from_u32(STREAM_WINDOW))
        .send_window(u64::from(CONN_WINDOW))
        .max_idle_timeout(Some(VarInt::from_u32(20_000).into()))
        .build()
}
async fn bind(key: &SigningKey, relays: &[RelayUrl], public: bool, at: Option<SocketAddr>, ports: &[u16]) -> Result<Endpoint> {
    let failed = |_| PsError::Internal("this PC cannot open a network port".into());
    for port in ports.iter().copied().chain([0]) {
        // `Minimal` sets only the crypto library: no relay, no address lookup service.
        let mut b = Endpoint::builder(presets::Minimal)
            .secret_key(SecretKey::from_bytes(&key.to_bytes()))
            .alpns(vec![ALPN.to_vec(), ALPN_PAIR.to_vec()])
            .transport_config(transport())
            .clear_address_lookup()
            .clear_ip_transports();
        b = if relays.is_empty() {
            b.relay_mode(RelayMode::Disabled).net_report_config(NetReportConfig::minimal())
        } else {
            let mut n = NetReportConfig::default();
            n.captive_portal_check = false;
            let mode = if public { RelayMode::Custom(iroh::defaults::prod::default_relay_map()) } else { RelayMode::custom(relays.iter().cloned()) };
            b.relay_mode(mode).net_report_config(n)
        };
        b = match at {
            Some(a) => b.bind_addr(SocketAddr::new(a.ip(), port)).map_err(failed)?,
            None => {
                let six = BindOpts::default().set_is_required(false);
                b.bind_addr((Ipv4Addr::UNSPECIFIED, port)).map_err(failed)?.bind_addr_with_opts((Ipv6Addr::UNSPECIFIED, port), six).map_err(failed)?
            }
        };
        match b.bind().await {
            Ok(ep) => return Ok(ep),
            Err(e) => tracing::debug!(port, error = %e, "a network port cannot be used"),
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Err(PsError::Internal("this PC cannot open a network port".into()))
}

/// `allowed` = "Over the internet" is on here, `here` and `there` = this PC, that PC can be found over
/// the internet.
fn why(allowed: bool, here: bool, there: bool) -> WhyOff {
    match (allowed, here, there) {
        (false, ..) => WhyOff::OnlyHere,
        (_, false, _) => WhyOff::NoInternet,
        (.., false) => WhyOff::OffThere,
        _ => WhyOff::Gone,
    }
}
/// An address inside a home or an office. Those of a VPN (100.64.0.0/10) are not near.
fn near(ip: std::net::IpAddr) -> bool {
    match ip.to_canonical() {
        std::net::IpAddr::V4(a) => a.is_private() || a.is_link_local() || a.is_loopback(),
        std::net::IpAddr::V6(a) => a.is_unique_local() || a.is_unicast_link_local() || a.is_loopback(),
    }
}
/// How long the answer to a request may take.
fn reply_time(r: &PeerRequest) -> Duration {
    Duration::from_secs(match r {
        PeerRequest::PlaceProject { .. } | PeerRequest::ResultManifest { .. } | PeerRequest::Forget { .. } | PeerRequest::Start { .. } => 600,
        _ => 30,
    })
}
/// May be sent a second time when the connection broke before the answer came.
fn repeatable(r: &PeerRequest) -> bool {
    use PeerRequest::*;
    matches!(r, Hello { .. } | Watch | Release { .. } | Missing { .. } | GetBlobs { .. } | GetParts { .. } | PlaceProject { .. } | Attach { .. } | Stop { .. } | ResultManifest { .. } | JobStatus { .. } | AuditSince { .. })
}

impl Net {
    pub async fn start(cfg: NetConfig, handler: Arc<dyn PeerHandler>) -> Result<Arc<Net>> {
        let own = relays(&cfg.relay)?;
        let me = PeerId(hex::encode(cfg.key.verifying_key().as_bytes()));
        let ports = match cfg.bind {
            Some(a) if a.port() == 0 => vec![],
            Some(a) => vec![a.port()],
            None => vec![own_port(&me)],
        };
        let ep = bind(&cfg.key, &own, cfg.relay == Relay::Public, cfg.bind, &ports).await?;
        if let Some(a) = cfg.bind {
            // Somebody asked for exactly this port.
            if a.port() != 0 && !ep.bound_sockets().iter().any(|s| s.port() == a.port()) {
                ep.close().await;
                return Err(PsError::NotReady(format!("port {} is used by another program", a.port())));
            }
        }
        let token = CancellationToken::new();
        let inner = Arc::new(Inner {
            me,
            key: cfg.key,
            bind: cfg.bind,
            discover: cfg.discover_local,
            handler,
            live: Mutex::new(Live0 { ep: Some(ep), relays: own, token: token.child_token() }),
            switching: Default::default(),
            peers: Default::default(),
            book: Default::default(),
            lan: Lan::default(),
            places: Places::default(),
            pairing: Pairing::default(),
            token,
        });
        inner.run();
        inner.wait_for_addresses().await;
        Ok(Arc::new(Net { inner }))
    }
    pub fn me(&self) -> PeerId {
        self.inner.me.clone()
    }
    /// How other PCs reach this one now. For `remember` on the other side; no secret in it.
    pub fn my_addr(&self) -> Vec<u8> {
        self.inner.my_addr().encode()
    }
    /// Keeps an address for a PC. Several addresses are kept, the newest first.
    pub fn remember(&self, peer: &PeerId, addr: Vec<u8>) -> Result<()> {
        let a = Addr::decode(&addr)?;
        if to_endpoint(peer)?.as_bytes() != &a.id {
            return Err(PsError::BadInput("this address belongs to another PC".into()));
        }
        self.inner.heard(peer, &a.ips);
        self.inner.note(peer, a.ips, a.relays);
        self.inner.poke(peer);
        Ok(())
    }
    /// The newest known addresses of a PC, also those seen on its connections. Store it and give
    /// it to `remember` after a restart, or send it to a guest as `sharer_addr`.
    pub fn addr_of(&self, peer: &PeerId) -> Option<Vec<u8>> {
        if *peer == self.inner.me {
            return Some(self.my_addr());
        }
        lock(&self.inner.book).get(peer).filter(|a| !a.ips.is_empty() || !a.relays.is_empty()).map(Addr::encode)
    }
    /// One request, one answer. `PeerReply::Err` becomes `Err`.
    pub async fn call(&self, to: &PeerId, req: PeerRequest) -> Result<PeerReply> {
        self.inner.open(to, req, true).await.map(|x| x.0)
    }
    /// Like `call`, and the stream stays open for blobs, frames or raw bytes.
    pub async fn open(&self, to: &PeerId, req: PeerRequest) -> Result<(PeerReply, PeerIo)> {
        self.inner.open(to, req, false).await
    }
    /// Live numbers of a sharer. Connects again by itself, with growing pauses up to a minute,
    /// until the receiver is dropped. No value for some seconds means: not reachable now.
    /// If the reader is slow it misses values instead of getting old ones.
    pub async fn watch(&self, to: &PeerId) -> Result<mpsc::Receiver<Live>> {
        let peer = self.inner.peer(to)?;
        let (tx, rx) = mpsc::channel(4);
        let inner = self.inner.clone();
        tokio::spawn(async move {
            let token = inner.token.clone();
            tokio::select! { _ = inner.keep_watching(&peer, &tx) => {}, _ = tx.closed() => {}, _ = token.cancelled() => {} }
        });
        Ok(rx)
    }
    pub fn connected(&self, to: &PeerId) -> bool {
        self.inner.live_conn(to).is_some()
    }
    /// The way the data takes now, and the time to the other PC and back, measured by the
    /// connection itself. `None` = not connected.
    pub fn link(&self, to: &PeerId) -> Option<LinkView> {
        let c = self.inner.live_conn(to)?;
        let paths = c.paths();
        let p = paths.iter().find(|p| p.is_selected()).or_else(|| paths.iter().next())?;
        let near = matches!(p.remote_addr(), TransportAddr::Ip(a) if near(a.ip()));
        let delay_ms = (p.rtt().as_secs_f64() * 1000.0).round().max(1.0) as u32;
        Some(LinkView { relay: matches!(p.remote_addr(), TransportAddr::Relay(_)), near, delay_ms, mbit: None })
    }
    /// The most likely reason why this PC cannot be reached.
    pub fn why_off(&self, to: &PeerId) -> WhyOff {
        let i = &self.inner;
        why(i.online_allowed(), !i.my_addr().relays.is_empty(), lock(&i.book).get(to).is_some_and(|a| !a.relays.is_empty()))
    }
    /// Cuts all connections with this PC now, for example after it was removed.
    pub fn disconnect(&self, peer: &PeerId) {
        let p = lock(&self.inner.peers).get(peer).cloned();
        if let Some(p) = p {
            for (c, _) in lock(&p.conns).drain(..) {
                c.close(VarInt::from_u32(code::NOT_KNOWN), b"");
            }
        }
    }
    /// Takes effect at once. The endpoint is made again, so that with `Off` no part of it knows
    /// any relay any more. Open streams are cut and must be opened again.
    pub async fn set_relay(&self, relay: Relay) -> Result<()> {
        self.inner.set_relay(relay).await
    }
    pub async fn close(&self) {
        let i = &self.inner;
        let _one = i.switching.lock().await;
        i.token.cancel();
        i.drop_conns();
        if let Ok(ep) = i.ep() {
            let _ = timeout(Duration::from_secs(5), ep.close()).await;
        }
    }
}
impl Drop for Net {
    fn drop(&mut self) {
        self.inner.token.cancel();
        self.inner.drop_conns();
    }
}

impl Inner {
    pub fn ep(&self) -> Result<Endpoint> {
        lock(&self.live).ep.clone().ok_or_else(|| PsError::NotReady("the network part starts again".into()))
    }
    pub fn discovery_endpoint(&self) -> Option<Endpoint> {
        if self.discover { self.ep().ok() } else { None }
    }
    pub fn my_addr(&self) -> Addr {
        self.ep().map(|e| Addr::of(&e.addr())).unwrap_or_default()
    }
    /// "Over the internet" is on.
    pub fn online_allowed(&self) -> bool {
        !lock(&self.live).relays.is_empty()
    }
    /// Where to dial, without any relay that is not in our own setting.
    pub fn dial_addr(&self, a: &Addr, wide: bool) -> Result<iroh::EndpointAddr> {
        let id = iroh::EndpointId::from_bytes(&a.id).map_err(|_| PsError::BadInput("this is not a PC id".into()))?;
        let d = a.dial(id, &lock(&self.live).relays, wide);
        if d.is_empty() {
            return Err(PsError::NotReachable("no address of this PC is known yet".into()));
        }
        Ok(d)
    }
    fn peer(&self, id: &PeerId) -> Result<Arc<Peer>> {
        to_endpoint(id)?;
        if *id == self.me {
            return Err(PsError::BadInput("this is the same PC".into()));
        }
        let new = || {
            Arc::new(Peer {
                id: id.clone(),
                conns: Default::default(),
                dialing: Default::default(),
                failed: Default::default(),
                poke: Notify::new(),
                moved: AtomicBool::new(false),
                streams: Arc::new(Semaphore::new(MAX_STREAMS)),
                reading: Arc::new(Semaphore::new(MAX_READING)),
            })
        };
        Ok(lock(&self.peers).entry(id.clone()).or_insert_with(new).clone())
    }
    fn live_conn(&self, id: &PeerId) -> Option<Connection> {
        let p = lock(&self.peers).get(id).cloned()?;
        p.live()
    }
    pub fn heard(&self, id: &PeerId, ips: &[SocketAddr]) {
        let Some(p) = lock(&self.peers).get(id).cloned() else { return };
        let Some(c) = p.live() else { return };
        let used = c.paths().iter().any(|x| matches!(x.remote_addr(), TransportAddr::Ip(a) if ips.contains(a)));
        p.moved.store(!used && !ips.is_empty(), Ordering::Relaxed);
    }
    pub fn poke(&self, id: &PeerId) {
        if let Some(p) = lock(&self.peers).get(id) {
            p.poke.notify_waiters();
        }
    }
    pub fn note(&self, peer: &PeerId, ips: Vec<SocketAddr>, relays: Vec<String>) {
        let Ok(id) = to_endpoint(peer) else { return };
        lock(&self.book).entry(peer.clone()).or_insert_with(|| Addr { id: *id.as_bytes(), ..Default::default() }).add(ips, relays);
    }
    /// The address that the connection really uses is a good one to dial later.
    pub fn note_paths(&self, conn: &Connection, peer: &PeerId) {
        let (mut ips, mut relays) = (vec![], vec![]);
        for p in conn.paths().iter() {
            match p.remote_addr() {
                TransportAddr::Ip(a) if p.is_selected() => ips.insert(0, *a),
                TransportAddr::Ip(a) => ips.push(*a),
                TransportAddr::Relay(u) => relays.push(u.to_string()),
                _ => {}
            }
        }
        if !ips.is_empty() || !relays.is_empty() {
            self.note(peer, ips, relays);
        }
    }
    fn drop_conns(&self) {
        let all: Vec<_> = lock(&self.peers).values().cloned().collect();
        for p in all {
            for (c, _) in lock(&p.conns).drain(..) {
                c.close(VarInt::from_u32(code::DONE), b"");
            }
        }
    }

    /// Accepting and finding, for the endpoint that is there now.
    fn run(self: &Arc<Self>) {
        let (ep, token) = {
            let l = lock(&self.live);
            (l.ep.clone(), l.token.clone())
        };
        let Some(ep) = ep else { return };
        if self.discover {
            discover::start(&ep, Arc::downgrade(self), token.clone(), false);
        }
        discover::set_invite_flag(&ep, self.pairing.has_code());
        tokio::spawn(self.clone().accept(ep, token));
    }
    async fn wait_for_addresses(&self) {
        for _ in 0..100 {
            if !self.my_addr().ips.is_empty() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
    async fn set_relay(self: &Arc<Self>, relay: Relay) -> Result<()> {
        let own = relays(&relay)?;
        let _one = self.switching.lock().await;
        if self.token.is_cancelled() {
            return Err(PsError::NotReady("the network part is closed".into()));
        }
        let old = {
            let mut l = lock(&self.live);
            if l.relays == own && l.ep.is_some() {
                return Ok(());
            }
            l.token.cancel();
            l.ep.take()
        };
        self.drop_conns();
        let mut port = None;
        if let Some(old) = old {
            port = old.bound_sockets().first().map(|a| a.port());
            let _ = timeout(Duration::from_secs(5), old.close()).await;
        }
        // The old socket is free when the last task has let go of the old endpoint.
        let ports = vec![port.unwrap_or_else(|| own_port(&self.me)); 10];
        let ep = bind(&self.key, &own, relay == Relay::Public, self.bind, &ports).await?;
        *lock(&self.live) = Live0 { ep: Some(ep), relays: own, token: self.token.child_token() };
        self.lan.clear();
        self.run();
        self.wait_for_addresses().await;
        let all: Vec<_> = lock(&self.peers).values().cloned().collect();
        all.iter().for_each(|p| p.poke.notify_waiters());
        Ok(())
    }

    // ---- incoming ----
    async fn accept(self: Arc<Self>, ep: Endpoint, token: CancellationToken) {
        loop {
            let i = tokio::select! { i = ep.accept() => i, _ = token.cancelled() => return };
            let Some(i) = i else { return };
            let from = Source::of(&i.remote_addr());
            // Under load the sender must first show that its address is real.
            let proved = i.remote_addr_validated();
            let open = if proved || self.places.open.free() >= MAX_HANDSHAKES / 4 * 3 { self.places.open.take(&from) } else { None };
            let place = match open {
                Some(p) => p,
                None if !proved => {
                    let _ = i.retry();
                    continue;
                }
                None => match self.known_source(&from).then(|| self.places.kept.take(&from)).flatten() {
                    Some(p) => p,
                    None => {
                        i.refuse();
                        continue;
                    }
                },
            };
            let (me, token) = (self.clone(), token.clone());
            tokio::spawn(async move {
                tokio::select! { _ = me.incoming(i, from, place) => {}, _ = token.cancelled() => {} }
            });
        }
    }
    /// Was a PC that is known now really seen at this address? What mDNS says does not count,
    /// because anybody in the network can say it.
    fn known_source(&self, s: &Source) -> bool {
        let ip = match s {
            // The relay has checked this key.
            Source::Relay(p) => return self.handler.known(p),
            Source::Ip(ip) => *ip,
            Source::Other => return false,
        };
        let here: Vec<_> = lock(&self.book).iter().filter(|(_, a)| a.ips.iter().any(|x| x.ip().to_canonical() == ip)).map(|(p, _)| p.clone()).collect();
        here.iter().any(|p| self.handler.known(p))
    }
    async fn incoming(self: Arc<Self>, i: Incoming, source: Source, place: Place) {
        let calm = self.places.open.free() >= MAX_HANDSHAKES / 4 * 3;
        let time = if calm || self.known_source(&source) { HANDSHAKE_TIME } else { STRANGER_HANDSHAKE_TIME };
        let Ok(a) = i.accept() else { return };
        let Ok(Ok(conn)) = timeout(time, a).await else { return };
        drop(place);
        let from = to_peer(&conn.remote_id());
        if conn.alpn() == ALPN_PAIR {
            pair::serve(self, conn, from).await;
        } else if conn.alpn() == ALPN && self.handler.known(&from) {
            self.adopt(conn, &from);
        } else {
            tracing::debug!(peer = short(&from), "an unknown PC was refused");
            conn.close(VarInt::from_u32(code::NOT_KNOWN), b"");
        }
    }
    /// Takes a connection of either direction into use.
    fn adopt(self: &Arc<Self>, conn: Connection, from: &PeerId) {
        let Ok(p) = self.peer(from) else { return conn.close(VarInt::from_u32(code::NOT_KNOWN), b"") };
        conn.set_receive_window(VarInt::from_u32(CONN_WINDOW));
        conn.set_max_concurrent_bi_streams(VarInt::from_u32(MAX_STREAMS as u32));
        {
            let mut c = lock(&p.conns);
            c.retain(|c| c.0.close_reason().is_none());
            if c.len() >= MAX_CONNS_PER_PEER {
                c.remove(0).0.close(VarInt::from_u32(code::REPLACED), b"");
            }
            c.push((conn.clone(), true));
        }
        // Its address gets a kept place from now on.
        self.note_paths(&conn, from);
        *lock(&p.failed) = None;
        p.moved.store(false, Ordering::Relaxed);
        p.poke.notify_waiters();
        tracing::debug!(peer = short(from), "connected");
        let (me, token) = (self.clone(), lock(&self.live).token.clone());
        tokio::spawn(async move {
            tokio::select! {
                _ = me.serve(&conn, &p) => {}
                _ = token.cancelled() => conn.close(VarInt::from_u32(code::DONE), b""),
            }
            tracing::debug!(peer = short(&p.id), "disconnected");
        });
    }
    async fn serve(self: &Arc<Self>, conn: &Connection, p: &Arc<Peer>) {
        let stranger = || conn.close(VarInt::from_u32(code::NOT_KNOWN), b"");
        let start = tokio::time::Instant::now() + Duration::from_secs(1);
        let mut tick = tokio::time::interval_at(start, RECHECK);
        loop {
            let next = async {
                // First a free place, then the stream: more requests wait at the caller.
                let slot = p.streams.clone().acquire_owned().await.ok()?;
                Some((slot, conn.accept_bi().await.ok()?))
            };
            let (slot, (send, recv)) = tokio::select! {
                _ = tick.tick() => {
                    self.note_paths(conn, &p.id);
                    if !self.handler.known(&p.id) { return stranger(); }
                    continue;
                }
                n = next => match n { Some(n) => n, None => return },
            };
            if !self.handler.known(&p.id) {
                return stranger();
            }
            let (me, p) = (self.clone(), p.clone());
            tokio::spawn(async move {
                let mut io = PeerIo { send, recv, slot: Some(slot) };
                let req = {
                    let Ok(_reading) = p.reading.acquire().await else { return };
                    read_frame::<PeerRequest>(&mut io.recv, MAX_FRAME, Some(REQUEST_TIME)).await
                };
                match req {
                    Ok(Some(req)) => me.handler.handle(p.id.clone(), req, io).await,
                    Ok(None) => {}
                    Err(e) => {
                        tracing::debug!(peer = short(&p.id), error = %e, "a bad request");
                        let _ = io.reply(&PeerReply::Err(e)).await;
                        let _ = io.recv.stop(VarInt::from_u32(code::STOPPED));
                    }
                }
            });
        }
    }

    // ---- outgoing ----
    async fn connection(self: &Arc<Self>, p: &Arc<Peer>) -> Result<Connection> {
        if let Some(c) = p.live() {
            return Ok(c);
        }
        let began = Instant::now();
        let _one = p.dialing.lock().await;
        if let Some(c) = p.live() {
            return Ok(c);
        }
        let last = lock(&p.failed).clone();
        match &last {
            // Somebody else tried while we waited: the same answer for all.
            Some((at, e)) if *at >= began => return Err(e.clone()),
            _ => {}
        }
        let came_in = async {
            loop {
                p.poke.notified().await;
                if let Some(c) = p.live() {
                    return c;
                }
            }
        };
        let r = tokio::select! { r = self.dial(p, last.is_some()) => r, c = came_in => return Ok(c) };
        if let Err(e) = &r {
            *lock(&p.failed) = Some((Instant::now(), e.clone()));
        }
        r
    }
    async fn dial(self: &Arc<Self>, p: &Arc<Peer>, wide: bool) -> Result<Connection> {
        let id = to_endpoint(&p.id)?;
        let mut a = lock(&self.book).get(&p.id).cloned().unwrap_or(Addr { id: *id.as_bytes(), ..Default::default() });
        // Not all of them: false mDNS answers must not push out the addresses that worked.
        a.add(self.lan.addrs(&p.id).into_iter().take(MAX_LAN_ADDRS), []);
        let to = self.dial_addr(&a, wide)?;
        let no = || PsError::NotReachable("the other PC does not answer. It may be off or in another network".into());
        let conn = timeout(DIAL_TIME, self.ep()?.connect(to, ALPN)).await.map_err(|_| no())?.map_err(|_| no())?;
        self.adopt(conn.clone(), &p.id);
        Ok(conn)
    }
    async fn open(self: &Arc<Self>, to: &PeerId, req: PeerRequest, only_reply: bool) -> Result<(PeerReply, PeerIo)> {
        let p = self.peer(to)?;
        let frame = encode(&req)?;
        let mut second = false;
        loop {
            let conn = self.connection(&p).await?;
            let r = self.open_on(&conn, &frame, &req, only_reply).await;
            // Once more on a new connection, if the old one was dead.
            let (e, sent) = match r {
                Ok(x) => return Ok(x),
                Err(x) => x,
            };
            let dead = conn.close_reason().is_some() && matches!(e, PsError::NotReachable(_));
            if second || !dead || (sent && !repeatable(&req)) {
                return Err(e);
            }
            second = true;
        }
    }
    /// The error says if the request may have reached the other side.
    async fn open_on(&self, conn: &Connection, frame: &[u8], req: &PeerRequest, only_reply: bool) -> std::result::Result<(PeerReply, PeerIo), (PsError, bool)> {
        let (send, recv) = match timeout(REQUEST_TIME, conn.open_bi()).await {
            Ok(Ok(s)) => s,
            Ok(Err(e)) => return Err((conn_err(&e), false)),
            Err(_) => return Err((PsError::NoRoom("too many requests to this PC are open".into()), false)),
        };
        let mut io = PeerIo { send, recv, slot: None };
        // A refusal can stop our sending before we read the reason: read it anyway.
        let sent = write_all(&mut io.send, frame).await;
        if only_reply {
            let _ = io.send.finish();
        }
        let r = match read_frame::<PeerReply>(&mut io.recv, MAX_FRAME, Some(reply_time(req))).await {
            Ok(Some(PeerReply::Err(e))) => return Err((e, true)),
            Ok(Some(r)) => r,
            Ok(None) => return Err((PsError::NotReachable("the other PC gave no answer".into()), true)),
            Err(e) => {
                let e = conn.close_reason().map(|c| conn_err(&c)).unwrap_or(e);
                return Err((sent.err().filter(|_| e == cut()).unwrap_or(e), true));
            }
        };
        Ok((r, io))
    }
    async fn keep_watching(self: &Arc<Self>, p: &Arc<Peer>, tx: &mpsc::Sender<Live>) {
        let mut fails = 0usize;
        loop {
            let e = match self.open(&p.id, PeerRequest::Watch, false).await {
                Ok((_, mut io)) => {
                    let conn = p.live();
                    let id = conn.as_ref().map(|c| c.stable_id());
                    // The other PC started again and came to us: change to the new connection now.
                    let newer = async {
                        loop {
                            p.poke.notified().await;
                            if p.live().is_some_and(|c| Some(c.stable_id()) != id) {
                                return;
                            }
                        }
                    };
                    let read = async {
                        loop {
                            let mut got = None;
                            let next = {
                                let next = io.recv_live(LIVE_TIME);
                                tokio::pin!(next);
                                match timeout(SETTLE, &mut next).await {
                                    Ok(r) => r,
                                    Err(_) => {
                                        got = conn.as_ref().map(|c| c.stats().udp_rx.datagrams);
                                        next.await
                                    }
                                }
                            };
                            match next {
                                Ok(Some(l)) => {
                                    fails = 0;
                                    let _ = tx.try_send(l);
                                }
                                Ok(None) => return cut(),
                                Err(e) => {
                                    // Silence: try a new connection, once. If not even a keep-alive
                                    // came and the PC was heard at another address, the old one is dead.
                                    if let (0, Some(c)) = (fails, &conn) {
                                        p.doubt(c.stable_id());
                                        if got == Some(c.stats().udp_rx.datagrams) && p.moved.load(Ordering::Relaxed) {
                                            tracing::debug!(peer = short(&p.id), "a dead connection was closed");
                                            c.close(VarInt::from_u32(code::REPLACED), b"");
                                        }
                                    }
                                    return e;
                                }
                            }
                        }
                    };
                    let e = tokio::select! { e = read => Some(e), _ = newer => None };
                    let Some(e) = e else { continue };
                    e
                }
                Err(e) => e,
            };
            let refused = matches!(e, PsError::NotAllowed(_));
            let secs = if refused { 60 } else { PAUSES[fails.min(PAUSES.len() - 1)] };
            fails += 1;
            let wait = Duration::from_millis(secs * (850 + u64::from(rand::random::<u8>()) * 300 / 255));
            // A new address or connection ends the pause early, but never below a second.
            let early = async {
                p.poke.notified().await;
                tokio::time::sleep(Duration::from_secs(1)).await;
            };
            tokio::select! { _ = tokio::time::sleep(wait) => {}, _ = early => {} }
        }
    }
}

/// Where a handshake comes from.
#[derive(Clone, PartialEq, Eq, Hash)]
enum Source {
    Ip(IpAddr),
    Relay(PeerId),
    Other,
}
impl Source {
    fn of(a: &IncomingAddr) -> Self {
        match a {
            IncomingAddr::Ip(a) => Self::Ip(a.ip().to_canonical()),
            IncomingAddr::Relay { endpoint_id, .. } => Self::Relay(to_peer(endpoint_id)),
            _ => Self::Other,
        }
    }
}
/// Places for handshakes that run, with a limit for each source.
struct Pool {
    all: Arc<Semaphore>,
    each: u32,
    /// One PC has very many IPv6 addresses, so its whole /64 network counts as one source.
    by_net: bool,
    running: Arc<Mutex<HashMap<Source, u32>>>,
}
impl Pool {
    fn new(all: usize, each: u32, by_net: bool) -> Self {
        Self { all: Arc::new(Semaphore::new(all)), each, by_net, running: Default::default() }
    }
    fn free(&self) -> usize {
        self.all.available_permits()
    }
    fn take(&self, from: &Source) -> Option<Place> {
        let source = match from {
            Source::Ip(IpAddr::V6(a)) if self.by_net => Source::Ip(Ipv6Addr::from_bits(a.to_bits() >> 64 << 64).into()),
            s => s.clone(),
        };
        let slot = self.all.clone().try_acquire_owned().ok()?;
        let mut g = lock(&self.running);
        let n = g.entry(source.clone()).or_insert(0);
        if *n >= self.each {
            return None;
        }
        *n += 1;
        Some(Place { _slot: slot, running: self.running.clone(), source })
    }
}
struct Places {
    /// For everybody.
    open: Pool,
    /// Only for addresses of known PCs.
    kept: Pool,
}
impl Default for Places {
    fn default() -> Self {
        Self { open: Pool::new(MAX_HANDSHAKES, MAX_HANDSHAKES_PER_IP, true), kept: Pool::new(KEPT_HANDSHAKES, KEPT_HANDSHAKES_PER_IP, false) }
    }
}
/// Given back when dropped.
struct Place {
    _slot: OwnedSemaphorePermit,
    running: Arc<Mutex<HashMap<Source, u32>>>,
    source: Source,
}
impl Drop for Place {
    fn drop(&mut self) {
        let mut g = lock(&self.running);
        if let Some(n) = g.get_mut(&self.source) {
            *n -= 1;
            if *n == 0 {
                g.remove(&self.source);
            }
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use iroh::Watcher;
    struct Nobody;
    #[async_trait]
    impl PeerHandler for Nobody {
        async fn handle(&self, _: PeerId, _: PeerRequest, _: PeerIo) {}
        fn known(&self, _: &PeerId) -> bool {
            false
        }
        fn person(&self) -> (String, String) {
            Default::default()
        }
    }
    /// Asks iroh itself. Without relays its network report (the only part that contacts relays
    /// without a connection) never runs, and there is no service that could look up or publish
    /// addresses.
    fn nothing_public(n: &Net) {
        let ep = n.inner.ep().unwrap();
        assert!(ep.home_relay_status().get().is_empty());
        assert_eq!(ep.addr().relay_urls().count(), 0);
        assert!(ep.address_lookup().unwrap().is_empty());
        assert_eq!(ep.metrics().net_report.reports.get(), 0);
    }
    #[tokio::test]
    async fn relay_off_means_no_relay_and_no_lookup_service() {
        let key = SigningKey::from_bytes(&[90; 32]);
        let cfg = NetConfig { key, relay: Relay::Off, bind: Some("127.0.0.1:0".parse().unwrap()), discover_local: false };
        let n = Net::start(cfg, Arc::new(Nobody)).await.unwrap();
        tokio::time::sleep(Duration::from_secs(2)).await;
        nothing_public(&n);
        // On and off again: no trace of the relay stays.
        n.set_relay(Relay::Custom("https://127.0.0.1:9".into())).await.unwrap();
        assert!(n.inner.ep().unwrap().address_lookup().unwrap().is_empty(), "a relay never brings a lookup service");
        n.set_relay(Relay::Off).await.unwrap();
        nothing_public(&n);
        n.close().await;
    }

    /// Knows one PC and answers every request.
    struct Knows(PeerId);
    #[async_trait]
    impl PeerHandler for Knows {
        async fn handle(&self, _: PeerId, _: PeerRequest, mut io: PeerIo) {
            let _ = io.reply(&PeerReply::Ok).await;
        }
        fn known(&self, p: &PeerId) -> bool {
            *p == self.0
        }
        fn person(&self) -> (String, String) {
            Default::default()
        }
    }
    async fn pc(n: u8, at: &str, knows: u8) -> Arc<Net> {
        let key = |n| SigningKey::from_bytes(&[n; 32]);
        let other = PeerId(hex::encode(key(knows).verifying_key().as_bytes()));
        let cfg = NetConfig { key: key(n), relay: Relay::Off, bind: Some(format!("{at}:0").parse().unwrap()), discover_local: false };
        Net::start(cfg, Arc::new(Knows(other))).await.unwrap()
    }
    /// A network address of an attacker: what it sends arrives, but of the answers only the
    /// address check (QUIC "Retry") comes through, so no handshake is ever finished.
    async fn hole(at: &str, to: SocketAddr) -> SocketAddr {
        let bind = || tokio::net::UdpSocket::bind(format!("{at}:0"));
        let front = Arc::new(bind().await.unwrap());
        let own = front.local_addr().unwrap();
        let back = Arc::new(bind().await.unwrap());
        tokio::spawn(async move {
            let (mut a, mut b) = (vec![0u8; 65_536], vec![0u8; 65_536]);
            let mut client = None;
            loop {
                tokio::select! {
                    r = front.recv_from(&mut a) => if let Ok((n, from)) = r {
                        client = Some(from);
                        let _ = back.send_to(&a[..n], to).await;
                    },
                    r = back.recv_from(&mut b) => if let (Ok((n, _)), Some(c)) = (r, client) {
                        if n > 0 && b[0] & 0xb0 == 0xb0 {
                            let _ = front.send_to(&b[..n], c).await;
                        }
                    },
                }
            }
        });
        own
    }
    #[tokio::test(flavor = "multi_thread")]
    async fn strangers_cannot_hold_all_handshake_places() {
        let (a, b) = (pc(91, "127.0.0.1", 92).await, pc(92, "127.0.0.2", 91).await);
        b.remember(&a.me(), a.my_addr()).unwrap();
        b.call(&a.me(), PeerRequest::Time).await.unwrap();

        let port = a.inner.ep().unwrap().bound_sockets()[0];
        let id = to_endpoint(&a.me()).unwrap();
        let mut crowd = tokio::task::JoinSet::new();
        for n in 0..40u64 {
            let at = hole(&format!("127.0.0.{}", 11 + n % 4), port).await;
            crowd.spawn(async move {
                let ep = Endpoint::builder(presets::Minimal).relay_mode(RelayMode::Disabled).clear_ip_transports().bind_addr("127.0.0.1:0").unwrap().bind().await.unwrap();
                tokio::time::sleep(Duration::from_millis(n * 60)).await;
                loop {
                    let to = iroh::EndpointAddr::from_parts(id, [TransportAddr::Ip(at)]);
                    let _ = timeout(Duration::from_secs(3), ep.connect(to, ALPN)).await;
                }
            });
        }
        let places = &a.inner.places;
        let full = async {
            while places.open.free() > 0 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        timeout(Duration::from_secs(20), full).await.expect("the strangers did not fill the open places");

        let again = || async {
            b.disconnect(&a.me());
            timeout(Duration::from_secs(3), b.call(&a.me(), PeerRequest::Time)).await.is_ok_and(|r| r.is_ok())
        };
        // Without the kept places the known PC is really locked out, so this test tests something.
        let held = places.kept.all.clone().acquire_many_owned(KEPT_HANDSHAKES as u32).await.unwrap();
        let mut locked_out = 0;
        for _ in 0..5 {
            locked_out += u32::from(!again().await);
        }
        drop(held);
        assert!(locked_out > 0, "the crowd did not block anything");
        for n in 0..10 {
            assert!(again().await, "the known PC was locked out at try {n}");
        }
        assert_eq!(places.kept.running.lock().unwrap().keys().filter(|s| **s != Source::Ip([127, 0, 0, 2].into())).count(), 0);
        println!("without kept places locked out {locked_out} of 5 times, with them 0 of 10");
        crowd.shutdown().await;
        a.close().await;
        b.close().await;
    }
    #[test]
    fn the_first_thing_to_fix_is_named() {
        for there in [false, true] {
            assert_eq!(why(false, false, there), WhyOff::OnlyHere);
            assert_eq!(why(true, false, there), WhyOff::NoInternet);
        }
        assert_eq!(why(true, true, false), WhyOff::OffThere);
        assert_eq!(why(true, true, true), WhyOff::Gone);
    }
    #[test]
    fn places_are_counted_for_each_source() {
        let p = Pool::new(10, 2, true);
        let s = |t: &str| Source::Ip(t.parse().unwrap());
        let one = p.take(&s("2001:db8::1")).unwrap();
        let _two = p.take(&s("2001:db8::2")).unwrap();
        assert!(p.take(&s("2001:db8::3")).is_none(), "one IPv6 network is one source");
        assert_eq!(p.free(), 8, "a refused one keeps no place");
        assert!(p.take(&s("2001:db8:0:1::1")).is_some());
        drop(one);
        assert!(p.take(&s("2001:db8::3")).is_some());
    }
}
