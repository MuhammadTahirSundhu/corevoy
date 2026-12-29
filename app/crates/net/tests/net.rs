//! Real endpoints on 127.0.0.1: in one process, and with a second process.
//! Speeds are printed: `cargo test -p ps-net --release -- --nocapture`.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use async_trait::async_trait;
use ed25519_dalek::SigningKey;
use iroh::{
    endpoint::{presets, Connection, ConnectionError, ReadError, ReadExactError, RecvStream, SendStream},
    Endpoint, EndpointAddr, EndpointId, SecretKey,
};
use ps_core::{
    api::Relay,
    peer::{Live, PairMsg, PeerReply, PeerRequest, StreamFrame, ALPN, ALPN_PAIR},
    traits::Proc,
    types::{GroupId, JobId, JobState, PeerId, PsError},
};
use ps_net::{InviteKind, Net, NetConfig, PairAnswer, PairEvent, PeerHandler, PeerIo};
use std::{
    collections::HashSet,
    io::{BufRead, BufReader},
    net::SocketAddr,
    process::{Child, Command, Stdio},
    sync::{
        atomic::{AtomicU32, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    sync::mpsc,
    time::{sleep, timeout},
};

const LOCAL: &str = "127.0.0.1:0";

#[derive(Default)]
struct Host {
    /// `None` = everybody.
    known: Mutex<Option<HashSet<PeerId>>>,
    callers: Mutex<Vec<PeerId>>,
    handled: AtomicU32,
}
impl Host {
    fn only(peers: &[PeerId]) -> Arc<Self> {
        Arc::new(Self { known: Mutex::new(Some(peers.iter().cloned().collect())), ..Default::default() })
    }
}
fn blob(n: usize) -> Vec<u8> {
    (0..n).map(|i| (i * 31 + i / 251) as u8).collect()
}
/// A program that gives back what it gets.
fn echo_program() -> Proc {
    let (input, mut i) = mpsc::channel(8);
    let (o, output) = mpsc::channel(8);
    tokio::spawn(async move {
        while let Some(f) = i.recv().await {
            let f = match f {
                StreamFrame::In(b) => StreamFrame::Out(b),
                StreamFrame::InEnd => StreamFrame::Exit(7),
                _ => continue,
            };
            let last = matches!(f, StreamFrame::Exit(_));
            if o.send(f).await.is_err() || last {
                return;
            }
        }
    });
    Proc { input, output }
}
#[async_trait]
impl PeerHandler for Host {
    async fn handle(&self, from: PeerId, req: PeerRequest, mut io: PeerIo) {
        self.handled.fetch_add(1, Ordering::SeqCst);
        self.callers.lock().unwrap().push(from);
        match req {
            PeerRequest::JobStatus { .. } => {
                let _ = io.reply(&PeerReply::Status(JobState::Running)).await;
            }
            PeerRequest::Missing { hashes, .. } => {
                let _ = io.reply(&PeerReply::Missing(hashes)).await;
            }
            PeerRequest::Stop { .. } => {
                let _ = io.reply(&PeerReply::Err(PsError::NotFound("job".into()))).await;
            }
            PeerRequest::PutBlobs { hashes, .. } => {
                if io.reply(&PeerReply::Ok).await.is_err() {
                    return;
                }
                for h in hashes {
                    if let Err(e) = io.recv_blob(&h, 300 << 20).await {
                        let _ = io.reply(&PeerReply::Err(e)).await;
                        return;
                    }
                }
                let _ = io.reply(&PeerReply::Ok).await;
            }
            PeerRequest::GetBlobs { .. } => {
                let _ = io.reply(&PeerReply::Ok).await;
                let _ = io.send_raw(&blob(3_000_000)).await;
            }
            PeerRequest::Attach { .. } => {
                let _ = io.reply(&PeerReply::Ok).await;
                let _ = io.join_proc(echo_program()).await;
            }
            PeerRequest::Tunnel { .. } => {
                let _ = io.reply(&PeerReply::Ok).await;
                let _ = io.join_tunnel(echo_program()).await;
            }
            PeerRequest::Watch => {
                let _ = io.reply(&PeerReply::Ok).await;
                let l = Live { metrics: Default::default(), offer: Default::default(), jobs: vec![] };
                while io.send_live(&l).await.is_ok() {
                    sleep(Duration::from_millis(100)).await;
                }
            }
            _ => {}
        }
    }
    fn known(&self, peer: &PeerId) -> bool {
        self.known.lock().unwrap().as_ref().is_none_or(|k| k.contains(peer))
    }
    fn person(&self) -> (String, String) {
        ("Tahir\u{202e}\n".into(), "PC-1".into())
    }
}

fn key(n: u8) -> SigningKey {
    SigningKey::from_bytes(&[n; 32])
}
fn id(n: u8) -> PeerId {
    PeerId(hex::encode(key(n).verifying_key().as_bytes()))
}
async fn net(n: u8, h: Arc<Host>) -> Arc<Net> {
    let cfg = NetConfig { key: key(n), relay: Relay::Off, bind: Some(LOCAL.parse().unwrap()), discover_local: false };
    Net::start(cfg, h).await.unwrap()
}
/// Two PCs that know each other; only the first has an address of the second.
async fn two(a: u8, b: u8) -> (Arc<Net>, Arc<Net>, Arc<Host>) {
    let h = Host::only(&[id(a)]);
    let (x, y) = (net(a, Host::only(&[id(b)])).await, net(b, h.clone()).await);
    x.remember(&y.me(), y.my_addr()).unwrap();
    (x, y, h)
}
fn job() -> JobId {
    JobId("ab".repeat(16))
}
fn status() -> PeerRequest {
    PeerRequest::JobStatus { job: job() }
}
/// The stored form is: 32 bytes id, then the addresses.
fn ips(addr: &[u8]) -> Vec<SocketAddr> {
    postcard::from_bytes::<([u8; 32], Vec<SocketAddr>, Vec<String>)>(addr).unwrap().1
}

/// A client that does not follow our rules.
struct Raw {
    ep: Endpoint,
    conn: Connection,
}
async fn raw(n: u8, to: &Net, alpn: &[u8]) -> Raw {
    let b = Endpoint::builder(presets::Minimal).secret_key(SecretKey::from_bytes(&[n; 32]));
    let ep = b.clear_ip_transports().bind_addr(LOCAL.parse::<SocketAddr>().unwrap()).unwrap().bind().await.unwrap();
    let mut k = [0; 32];
    hex::decode_to_slice(&to.me().0, &mut k).unwrap();
    let addr = ips(&to.my_addr()).into_iter().fold(EndpointAddr::new(EndpointId::from_bytes(&k).unwrap()), |a, i| a.with_ip_addr(i));
    let conn = ep.connect(addr, alpn).await.unwrap();
    Raw { ep, conn }
}
async fn put<T: serde::Serialize>(s: &mut SendStream, v: &T) {
    let b = postcard::to_stdvec(v).unwrap();
    s.write_all(&(b.len() as u32).to_le_bytes()).await.unwrap();
    s.write_all(&b).await.unwrap();
}
async fn get<T: serde::de::DeserializeOwned>(r: &mut RecvStream) -> Option<T> {
    let mut l = [0; 4];
    r.read_exact(&mut l).await.ok()?;
    let mut b = vec![0; u32::from_le_bytes(l) as usize];
    r.read_exact(&mut b).await.ok()?;
    postcard::from_bytes(&b).ok()
}

#[tokio::test(flavor = "multi_thread")]
async fn request_and_reply() {
    let (a, b, h) = two(1, 2).await;
    assert!(!a.connected(&b.me()) && a.link(&b.me()).is_none());
    assert!(matches!(a.call(&b.me(), status()).await, Ok(PeerReply::Status(JobState::Running))));
    assert_eq!(a.call(&b.me(), PeerRequest::Stop { job: job() }).await.unwrap_err(), PsError::NotFound("job".into()));
    assert_eq!(h.callers.lock().unwrap()[0], a.me(), "the caller is the proven key");
    let (on, delay) = (a.connected(&b.me()), a.link(&b.me()).map(|l| l.delay_ms));
    // The real delay: on a very busy PC it was up to 200 ms, also to itself.
    assert!(on && delay.is_some_and(|d| d < 5_000), "connected {on}, delay {delay:?} ms");
    // The other direction uses the same connection, without any stored address.
    assert!(b.call(&a.me(), status()).await.is_ok());
    // Answer that never comes: an error, not a hang.
    assert!(matches!(a.call(&b.me(), PeerRequest::Leave { group: GroupId("x".into()) }).await, Err(PsError::NotReachable(_))));
    // Blobs, also a wrong one.
    let want = || PeerRequest::GetBlobs { job: job(), hashes: vec![] };
    let data = blob(3_000_000);
    let (_, mut io) = a.open(&b.me(), want()).await.unwrap();
    assert!(io.recv_blob(blake3::hash(&data).as_bytes(), 3_000_000).await.unwrap() == data);
    let (_, mut io) = a.open(&b.me(), want()).await.unwrap();
    assert!(matches!(io.recv_raw(2_999_999).await, Err(PsError::BadInput(_))), "larger than allowed");
    let (_, mut io) = a.open(&b.me(), PeerRequest::PutBlobs { job: job(), hashes: vec![[1; 32]] }).await.unwrap();
    io.send_raw(b"other data").await.unwrap();
    assert!(matches!(io.recv_reply(Duration::from_secs(5)).await, Err(PsError::BadInput(_))));
    // Clean close is seen at once.
    b.close().await;
    timeout(Duration::from_secs(2), async {
        while a.connected(&b.me()) {
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    a.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn many_requests_at_once() {
    let (a, b, h) = two(3, 4).await;
    let t = Instant::now();
    // Also the first connection is made by all of them together.
    let all: Vec<_> = (0..100u8)
        .map(|i| {
            let (a, to) = (a.clone(), b.me());
            let req = PeerRequest::Missing { job: job(), hashes: vec![[i; 32]] };
            tokio::spawn(async move { matches!(a.call(&to, req).await, Ok(PeerReply::Missing(v)) if v == [[i; 32]]) })
        })
        .collect();
    for x in all {
        assert!(x.await.unwrap());
    }
    println!("SPEED 100 requests at once, with connecting: {:?}", t.elapsed());
    let t = Instant::now();
    for _ in 0..200 {
        a.call(&b.me(), status()).await.unwrap();
    }
    println!("SPEED one request after the other: {:?} each", t.elapsed() / 200);
    assert_eq!(h.handled.load(Ordering::SeqCst), 300);
}

#[tokio::test(flavor = "multi_thread")]
async fn strangers_are_refused() {
    let (_a, b, h) = two(5, 6).await;
    let stranger = net(7, Host::only(&[])).await;
    stranger.remember(&b.me(), b.my_addr()).unwrap();
    assert!(matches!(stranger.call(&b.me(), status()).await, Err(PsError::NotAllowed(_))));
    // No invite is open: pairing is closed too.
    let r = raw(8, &b, ALPN_PAIR).await;
    timeout(Duration::from_secs(5), r.conn.closed()).await.unwrap();
    assert_eq!(h.handled.load(Ordering::SeqCst), 0);
    r.ep.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_removed_pc_loses_its_connection() {
    let (a, b, h) = two(9, 10).await;
    a.call(&b.me(), status()).await.unwrap();
    *h.known.lock().unwrap() = Some(HashSet::new());
    // The next request of an open connection is refused, without waiting for the 30 s check.
    assert!(matches!(a.call(&b.me(), status()).await, Err(PsError::NotAllowed(_))));
    assert!(!b.connected(&a.me()));
    // And an open stream ends with `disconnect`.
    *h.known.lock().unwrap() = None;
    let (_, io) = a.open(&b.me(), PeerRequest::Attach { job: job(), from: 0 }).await.unwrap();
    let f = io.frames();
    b.disconnect(&a.me());
    assert!(matches!(timeout(Duration::from_secs(2), f.end).await.unwrap().unwrap(), Err(PsError::NotAllowed(_))));
}

#[tokio::test(flavor = "multi_thread")]
async fn hostile_frames() {
    let (a, b, h) = two(11, 12).await;
    drop(a);
    let r = raw(11, &b, ALPN).await;
    async fn reply(recv: &mut RecvStream) -> PsError {
        match get::<PeerReply>(recv).await {
            Some(PeerReply::Err(e)) => e,
            x => panic!("{x:?}"),
        }
    }
    // Too large: refused from the length alone.
    for len in [(1u32 << 20) + 1, u32::MAX] {
        let (mut s, mut v) = r.conn.open_bi().await.unwrap();
        s.write_all(&len.to_le_bytes()).await.unwrap();
        assert_eq!(reply(&mut v).await, PsError::BadInput("the message is too large".into()));
    }
    // Garbage, an empty frame, a request with bytes after its end, a text that claims to be huge.
    let mut long = postcard::to_stdvec(&PeerRequest::Watch).unwrap();
    long.push(0);
    let huge = vec![4, 0xff, 0xff, 0xff, 0xff, 0x0f];
    for body in [vec![0xff; 100], vec![], long, huge] {
        let (mut s, mut v) = r.conn.open_bi().await.unwrap();
        s.write_all(&(body.len() as u32).to_le_bytes()).await.unwrap();
        s.write_all(&body).await.unwrap();
        assert_eq!(reply(&mut v).await, PsError::BadInput("the message cannot be read".into()));
    }
    // Cut off in the body and in the length.
    for part in [&[100u8, 0, 0, 0, 1, 2, 3][..], &[1, 0][..]] {
        let (mut s, mut v) = r.conn.open_bi().await.unwrap();
        s.write_all(part).await.unwrap();
        s.finish().unwrap();
        assert_eq!(reply(&mut v).await, PsError::BadInput("the message is not complete".into()));
    }
    // One byte every 300 ms: stopped by the time limit, while honest requests still work.
    let (mut s, mut v) = r.conn.open_bi().await.unwrap();
    s.write_all(&1000u32.to_le_bytes()).await.unwrap();
    let drip = tokio::spawn(async move {
        while s.write_all(&[0]).await.is_ok() {
            sleep(Duration::from_millis(300)).await;
        }
    });
    let (mut s2, mut v2) = r.conn.open_bi().await.unwrap();
    put(&mut s2, &status()).await;
    assert!(matches!(get(&mut v2).await, Some(PeerReply::Status(_))));
    let t = Instant::now();
    assert!(matches!(reply(&mut v).await, PsError::NotReachable(_)));
    assert!(t.elapsed() < Duration::from_secs(13), "{:?}", t.elapsed());
    timeout(Duration::from_secs(2), drip).await.unwrap().unwrap();
    // Only the honest request reached the program.
    assert_eq!(h.handled.load(Ordering::SeqCst), 1);
    r.ep.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn frames_end_and_cut() {
    let (a, b, _) = two(13, 14).await;
    let attach = || PeerRequest::Attach { job: job(), from: 0 };
    let (_, io) = a.open(&b.me(), attach()).await.unwrap();
    let mut f = io.frames();
    // More than one frame may hold: arrives in pieces, in order.
    let big = blob(3_000_000);
    let (tx, copy) = (f.tx.clone(), big.clone());
    tokio::spawn(async move { tx.send(StreamFrame::In(copy)).await.unwrap() });
    let mut back = vec![];
    while back.len() < big.len() {
        match f.rx.recv().await.unwrap() {
            StreamFrame::Out(b) => back.extend(b),
            x => panic!("{x:?}"),
        }
    }
    assert!(back == big);
    f.tx.send(StreamFrame::InEnd).await.unwrap();
    assert!(matches!(f.rx.recv().await, Some(StreamFrame::Exit(7))));
    assert!(f.rx.recv().await.is_none());
    assert_eq!(f.end.await.unwrap(), Ok(()));
    // The other side goes away in the middle: a clear reason.
    let (_, io) = a.open(&b.me(), attach()).await.unwrap();
    let mut f = io.frames();
    b.close().await;
    assert!(timeout(Duration::from_secs(3), f.rx.recv()).await.unwrap().is_none());
    assert!(matches!(f.end.await.unwrap(), Err(PsError::NotReachable(_))));
}

#[tokio::test(flavor = "multi_thread")]
async fn tunnel_echo() {
    let (a, b, _) = two(15, 16).await;
    // A free port of its own: with a fixed one, another copy of this test takes it
    // as soon as this tunnel is closed, and answers in its place.
    let free = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap().local_addr().unwrap().port();
    let t = a.tunnel(&b.me(), &job(), free).await.unwrap();
    let port = t.local_port;
    let one = move |i: u8| async move {
        let mut s = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let data = vec![i; 200_000];
        let (mut r, mut w) = s.split();
        let mut back = vec![0; data.len()];
        let (x, y) = tokio::join!(w.write_all(&data), r.read_exact(&mut back));
        x.unwrap();
        y.unwrap();
        assert!(back == data);
        // Our end of the input reaches the program, its end comes back.
        w.shutdown().await.unwrap();
        assert_eq!(r.read(&mut [0; 8]).await.unwrap(), 0);
    };
    let all: Vec<_> = (0..20).map(|i| tokio::spawn(one(i))).collect();
    for x in all {
        x.await.unwrap();
    }
    let mut s = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    s.set_nodelay(true).unwrap();
    let mut b1 = [0];
    s.write_all(b"x").await.unwrap();
    s.read_exact(&mut b1).await.unwrap();
    let time = Instant::now();
    for _ in 0..200 {
        s.write_all(b"x").await.unwrap();
        s.read_exact(&mut b1).await.unwrap();
    }
    println!("SPEED tunnel, one byte there and back: {:?}", time.elapsed() / 200);
    drop(t);
    assert!(matches!(timeout(Duration::from_secs(2), s.read(&mut b1)).await.unwrap(), Ok(0) | Err(_)), "closed with the tunnel");
    sleep(Duration::from_millis(100)).await;
    // Some PCs give no answer at all for a closed port.
    let again = timeout(Duration::from_secs(3), tokio::net::TcpStream::connect(("127.0.0.1", port))).await;
    if let Ok(Ok(mut s)) = again {
        let sent = s.write_all(b"x").await;
        let echo = timeout(Duration::from_secs(2), s.read(&mut b1)).await;
        sleep(Duration::from_secs(1)).await;
        let later = timeout(Duration::from_secs(3), tokio::net::TcpStream::connect(("127.0.0.1", port))).await;
        panic!("port {port} still open: sent {sent:?}, answer {echo:?}, a second later {later:?}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn finds_a_pc_again_after_its_restart() {
    let (a, b, h) = two(17, 18).await;
    let mut live = a.watch(&b.me()).await.unwrap();
    live.recv().await.unwrap();
    let old = b.my_addr();
    b.close().await;
    assert!(a.call(&id(18), status()).await.is_err());
    // It comes back on another port. Only it knows the address of the other side.
    let b2 = net(18, h).await;
    assert_ne!(b2.my_addr(), old);
    while live.try_recv().is_ok() {}
    b2.remember(&a.me(), a.my_addr()).unwrap();
    let t = Instant::now();
    b2.call(&a.me(), status()).await.unwrap();
    timeout(Duration::from_secs(5), live.recv()).await.unwrap().unwrap();
    println!("SPEED live numbers again after the restart: {:?}", t.elapsed());
    // The new address is learned from the connection (after a second).
    sleep(Duration::from_millis(1500)).await;
    assert_eq!(ips(&a.addr_of(&id(18)).unwrap())[0], ips(&b2.my_addr())[0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn relay_setting_while_running() {
    let (a, b, _) = two(19, 20).await;
    a.call(&b.me(), status()).await.unwrap();
    let addr = a.my_addr();
    assert!(a.set_relay(Relay::Custom("http://x.example".into())).await.is_err());
    assert!(a.connected(&b.me()), "a wrong setting changes nothing");
    // Nothing listens there: direct connections must work all the same.
    a.set_relay(Relay::Custom("https://127.0.0.1:9".into())).await.unwrap();
    a.call(&b.me(), status()).await.unwrap();
    a.set_relay(Relay::Off).await.unwrap();
    a.call(&b.me(), status()).await.unwrap();
    assert_eq!(a.my_addr(), addr, "same port, no relay");
}

// ---- pairing ----
fn group() -> InviteKind {
    InviteKind::Group { name: "Secret group name".into(), personal: false }
}
async fn event(r: &mut mpsc::Receiver<PairEvent>) -> PairEvent {
    timeout(Duration::from_secs(10), r.recv()).await.expect("no event").unwrap()
}
fn wrong_of(code: &str) -> String {
    format!("{:06}", (code.parse::<u32>().unwrap() + 1) % 1_000_000)
}

#[tokio::test(flavor = "multi_thread")]
async fn pairing_with_code_and_link() {
    let (owner, new) = (net(30, Host::only(&[])).await, net(31, Host::only(&[])).await);
    for by_link in [false, true] {
        let (mut eo, mut en) = (owner.pair_events(), new.pair_events());
        let what = if by_link { InviteKind::Pass { sharer_name: "S".into() } } else { group() };
        let i = owner.invite(what).await.unwrap();
        assert!(i.code.len() == 6 && i.link.starts_with("corevoy://join/") && i.for_pass == by_link);
        new.test_seen_on_lan(&owner.my_addr(), true).unwrap();
        let t = Instant::now();
        let pair = new.join(if by_link { &i.link } else { &i.code }).await.unwrap();
        println!("SPEED pairing until the words, by link {by_link}: {:?}", t.elapsed());
        let PairEvent::Compare { id: a, peer, person, pc_name, words } = event(&mut en).await else { panic!() };
        assert!(a == pair && peer == owner.me() && person.is_empty() && pc_name.is_empty());
        let PairEvent::Request { id: b, peer, person, pc_name, words: w2, .. } = event(&mut eo).await else { panic!() };
        assert_eq!((peer, words, person.as_str(), pc_name.as_str()), (new.me(), w2, "Tahir", "PC-1"));
        // Nothing arrives before the approval, and the joiner cannot approve itself.
        sleep(Duration::from_millis(300)).await;
        assert!(en.try_recv().is_err());
        let yes = PairAnswer::Approve { roster: None, pass: None, sharer_addr: Some(vec![1, 2, 3]) };
        assert!(matches!(new.answer(&pair, yes.clone()).await, Err(PsError::NotAllowed(_))));
        // A used invite is worth nothing, already before the answer.
        let third = net(32, Host::only(&[])).await;
        third.test_seen_on_lan(&owner.my_addr(), true).unwrap();
        for x in [&i.code, &i.link] {
            assert!(matches!(third.join(x).await, Err(PsError::Expired(_))));
        }
        owner.answer(&b, yes.clone()).await.unwrap();
        assert!(matches!(event(&mut en).await, PairEvent::Approved { sharer_addr: Some(x), .. } if x == [1, 2, 3]));
        assert!(matches!(owner.answer(&b, yes).await, Err(PsError::NotFound(_))));
        assert!(matches!(new.join(&i.link).await, Err(PsError::Expired(_))));
        // Both know how to reach the other now.
        assert!(owner.addr_of(&new.me()).is_some() && new.addr_of(&owner.me()).is_some());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn five_wrong_codes_close_the_invite() {
    let (owner, new) = (net(33, Host::only(&[])).await, net(34, Host::only(&[])).await);
    let mut eo = owner.pair_events();
    let i = owner.invite(group()).await.unwrap();
    new.test_seen_on_lan(&owner.my_addr(), true).unwrap();
    for left in (0..5).rev() {
        assert_eq!(new.join(&wrong_of(&i.code)).await.unwrap_err(), PsError::WrongCode { tries_left: left });
    }
    assert!(matches!(event(&mut eo).await, PairEvent::InviteClosed { .. }));
    // The right one is too late now.
    assert!(matches!(new.join(&i.link).await, Err(PsError::Expired(_))));
    assert!(eo.try_recv().is_err());
}

/// The reason must come with the end of the stream, never after a normal end: the other side
/// would take that for a wrong message.
#[tokio::test(flavor = "multi_thread")]
async fn a_busy_owner_says_so_every_time() {
    let owner = net(70, Host::only(&[])).await;
    let i = owner.invite(group()).await.unwrap();
    let first = raw(71, &owner, ALPN_PAIR).await;
    let (mut s, mut v) = first.conn.open_bi().await.unwrap();
    put(&mut s, &PairMsg::Start { spake: vec![0x41; 33], link: false }).await;
    assert!(matches!(get(&mut v).await, Some(PairMsg::Reply { .. })));
    let began = Instant::now();
    for n in 0..100 {
        let r = raw(72, &owner, ALPN_PAIR).await;
        let (mut s, mut v) = r.conn.open_bi().await.unwrap();
        put(&mut s, &PairMsg::Start { spake: vec![0x41; 33], link: false }).await;
        let end = v.read_exact(&mut [0; 4]).await.unwrap_err();
        r.ep.close().await;
        if began.elapsed() > Duration::from_secs(8) {
            break; // The first one is sent away after 10 s; then the place is free.
        }
        let ok = matches!(&end, ReadExactError::ReadError(ReadError::ConnectionLost(ConnectionError::ApplicationClosed(c))) if c.error_code == 4u8.into());
        assert!(ok, "try {n}: {end:?}");
    }
    drop((i, first));
}

/// An owner of another version, or a late packet: the stream ends first, the reason comes later.
#[tokio::test(flavor = "multi_thread")]
async fn a_late_reason_is_still_told() {
    let secret = SecretKey::from_bytes(&[73; 32]);
    let b = Endpoint::builder(presets::Minimal).secret_key(secret).alpns(vec![ALPN_PAIR.to_vec()]);
    let ep = b.clear_ip_transports().bind_addr(LOCAL.parse::<SocketAddr>().unwrap()).unwrap().bind().await.unwrap();
    let port = ep.bound_sockets()[0];
    let owner = tokio::spawn(async move {
        for code in [4u8, 3] {
            let conn = ep.accept().await.unwrap().await.unwrap();
            let (mut s, mut v) = conn.accept_bi().await.unwrap();
            assert!(matches!(get(&mut v).await, Some(PairMsg::Start { .. })));
            s.finish().unwrap();
            sleep(Duration::from_millis(300)).await;
            conn.close(code.into(), b"");
        }
        ep
    });
    let new = net(74, Host::only(&[])).await;
    let addr = postcard::to_stdvec(&(*key(73).verifying_key().as_bytes(), vec![port], Vec::<String>::new())).unwrap();
    new.test_seen_on_lan(&addr, true).unwrap();
    let busy = new.join("123456").await;
    assert!(matches!(busy, Err(PsError::NoRoom(_))), "{busy:?}");
    let none = new.join("123456").await;
    assert!(matches!(none, Err(PsError::Expired(_))), "{none:?}");
    owner.await.unwrap().close().await;
}

/// The owner's program ends while the new PC waits for the approval.
#[tokio::test(flavor = "multi_thread")]
async fn an_owner_that_stops_is_a_cut() {
    let (owner, new) = (net(75, Host::only(&[])).await, net(76, Host::only(&[])).await);
    let mut en = new.pair_events();
    let i = owner.invite(group()).await.unwrap();
    new.join(&i.link).await.unwrap();
    assert!(matches!(event(&mut en).await, PairEvent::Compare { .. }));
    owner.close().await;
    let e = event(&mut en).await;
    let right = match &e {
        PairEvent::Failed { reason, .. } => reason.contains("cut"),
        PairEvent::Refused { .. } => true,
        _ => false,
    };
    assert!(right, "{e:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn stopping_half_way_costs_a_try_and_garbage_looks_like_wrong() {
    let owner = net(35, Host::only(&[])).await;
    let mut eo = owner.pair_events();
    let i = owner.invite(group()).await.unwrap();
    // Garbage instead of a key: the same steps and the same answer as for a wrong code.
    let r = raw(36, &owner, ALPN_PAIR).await;
    let (mut s, mut v) = r.conn.open_bi().await.unwrap();
    put(&mut s, &PairMsg::Start { spake: vec![0x41, 9, 9], link: false }).await;
    assert!(matches!(get(&mut v).await, Some(PairMsg::Reply { .. })));
    // One pairing at a time: a second one is sent away and costs nothing.
    let other = net(37, Host::only(&[])).await;
    let busy = other.join(&i.link).await;
    assert!(matches!(busy, Err(PsError::NoRoom(_))), "{busy:?}");
    put(&mut s, &PairMsg::Confirm { confirm: [0; 32], person: "x".into(), pc_name: "y".into() }).await;
    assert!(matches!(get(&mut v).await, Some(PairMsg::Wrong { tries_left: 4 })));
    r.conn.close(0u8.into(), b"");
    r.ep.close().await;
    // Take the answer, check the guess offline, go away without a word.
    for n in 0..4u8 {
        let r = raw(40 + n, &owner, ALPN_PAIR).await;
        let (mut s, mut v) = r.conn.open_bi().await.unwrap();
        put(&mut s, &PairMsg::Start { spake: vec![0x41; 33], link: false }).await;
        assert!(matches!(get(&mut v).await, Some(PairMsg::Reply { .. })));
        r.conn.close(0u8.into(), b"");
        r.ep.close().await;
        sleep(Duration::from_millis(100)).await;
    }
    assert!(matches!(event(&mut eo).await, PairEvent::InviteClosed { .. }));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_link_works_after_the_code_ended() {
    let (owner, new) = (net(52, Host::only(&[])).await, net(53, Host::only(&[])).await);
    let mut en = new.pair_events();
    owner.test_link_life(Duration::from_millis(300), Duration::from_secs(60));
    let i = owner.invite(group()).await.unwrap();
    assert!(!i.everywhere, "no relay, so the link has no address for other networks");
    sleep(Duration::from_millis(500)).await;
    new.test_seen_on_lan(&owner.my_addr(), true).unwrap();
    assert!(new.join(&i.code).await.is_err(), "the code has ended");
    new.join(&i.link).await.unwrap();
    assert!(matches!(event(&mut en).await, PairEvent::Compare { .. }));
}

#[tokio::test(flavor = "multi_thread")]
async fn expired_cancelled_and_refused() {
    let (owner, new) = (net(50, Host::only(&[])).await, net(51, Host::only(&[])).await);
    let (mut eo, mut en) = (owner.pair_events(), new.pair_events());
    owner.test_invite_life(Duration::from_millis(300));
    let i = owner.invite(group()).await.unwrap();
    assert!(matches!(event(&mut eo).await, PairEvent::InviteClosed { .. }));
    assert!(matches!(new.join(&i.link).await, Err(PsError::Expired(_))));
    // The time also ends while the owner thinks about it.
    // Longer than pairing takes on a busy PC (up to 2 s), or the invite is really over before.
    owner.test_invite_life(Duration::from_secs(8));
    let (i, t) = (owner.invite(group()).await.unwrap(), Instant::now());
    let joined = new.join(&i.link).await;
    assert!(joined.is_ok(), "{joined:?} after {:?}", t.elapsed());
    assert!(matches!(event(&mut en).await, PairEvent::Compare { .. }));
    assert!(matches!(event(&mut en).await, PairEvent::Refused { .. }));
    let PairEvent::Request { id, .. } = event(&mut eo).await else { panic!() };
    assert!(matches!(event(&mut eo).await, PairEvent::Failed { .. }));
    assert!(matches!(owner.answer(&id, PairAnswer::Refuse).await, Err(PsError::NotFound(_))));
    owner.test_invite_life(Duration::from_secs(600));
    // Cancelled.
    let i = owner.invite(group()).await.unwrap();
    owner.cancel_invite();
    assert!(matches!(event(&mut eo).await, PairEvent::InviteClosed { .. }));
    assert!(matches!(new.join(&i.link).await, Err(PsError::Expired(_))));
    // The owner says no.
    let i = owner.invite(group()).await.unwrap();
    new.join(&i.link).await.unwrap();
    let PairEvent::Request { id, .. } = event(&mut eo).await else { panic!() };
    owner.answer(&id, PairAnswer::Refuse).await.unwrap();
    assert!(matches!(event(&mut en).await, PairEvent::Compare { .. }));
    assert!(matches!(event(&mut en).await, PairEvent::Refused { .. }));
    // The joiner stops waiting.
    let i = owner.invite(group()).await.unwrap();
    let pair = new.join(&i.link).await.unwrap();
    assert!(matches!(event(&mut eo).await, PairEvent::Request { .. }));
    new.answer(&pair, PairAnswer::Refuse).await.unwrap();
    assert!(matches!(event(&mut eo).await, PairEvent::Failed { .. }));
    assert!(matches!(owner.join(&i.link).await, Err(PsError::BadInput(_))), "own invite");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_man_in_the_middle_gets_other_words() {
    let (owner, victim) = (net(52, Host::only(&[])).await, net(53, Host::only(&[])).await);
    // He knows the invite of the owner, and the victim got his link instead of it.
    let (to_owner, to_victim) = (net(54, Host::only(&[])).await, net(55, Host::only(&[])).await);
    let (mut eo, mut ev) = (owner.pair_events(), victim.pair_events());
    let real = owner.invite(group()).await.unwrap();
    let false_one = to_victim.invite(group()).await.unwrap();
    to_owner.join(&real.link).await.unwrap();
    victim.join(&false_one.link).await.unwrap();
    let PairEvent::Request { words: at_owner, .. } = event(&mut eo).await else { panic!() };
    let PairEvent::Compare { words: at_victim, .. } = event(&mut ev).await else { panic!() };
    assert_ne!(at_owner, at_victim);
}

// ---- two processes ----
/// Not a test by itself: `other_process` starts this program again with the variable set.
#[tokio::test(flavor = "multi_thread")]
async fn child_program() {
    let Ok(n) = std::env::var("PS_NET_TEST_CHILD") else { return };
    let net = net(n.parse().unwrap(), Arc::new(Host::default())).await;
    println!("\nADDR {}", hex::encode(net.my_addr()));
    // Ends by itself if the parent dies.
    sleep(Duration::from_secs(120)).await;
}
struct Kill(Child);
impl Drop for Kill {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
fn child(n: u8) -> (Kill, Vec<u8>) {
    let mut c = Command::new(std::env::current_exe().unwrap())
        .args(["child_program", "--exact", "--nocapture"])
        .env("PS_NET_TEST_CHILD", n.to_string())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let out = BufReader::new(c.stdout.take().unwrap());
    let kill = Kill(c);
    let line = out.lines().map(|l| l.unwrap()).find(|l| l.starts_with("ADDR ")).unwrap();
    (kill, hex::decode(&line[5..]).unwrap())
}

#[tokio::test(flavor = "multi_thread")]
async fn other_process() {
    let a = net(60, Host::only(&[id(61)])).await;
    let to = id(61);
    let (one, addr) = child(61);
    a.remember(&to, addr.clone()).unwrap();
    assert!(matches!(a.call(&to, status()).await, Ok(PeerReply::Status(_))));

    let data = blob(200_000_000);
    let hash = *blake3::hash(&data).as_bytes();
    let (_, mut io) = a.open(&to, PeerRequest::PutBlobs { job: job(), hashes: vec![hash] }).await.unwrap();
    let t = Instant::now();
    io.send_raw(&data).await.unwrap();
    io.recv_reply(Duration::from_secs(60)).await.unwrap();
    let s = t.elapsed().as_secs_f64();
    println!("SPEED 200 MB to the other process, hash checked: {s:.2} s = {:.0} MB/s", data.len() as f64 / 1e6 / s);
    println!("SPEED delay: {:?} ms", a.link(&to));

    // It is killed without a goodbye and starts again on another port.
    let mut live = a.watch(&to).await.unwrap();
    live.recv().await.unwrap();
    drop(one);
    let t = Instant::now();
    let (_two, new) = child(61);
    assert_ne!(new, addr);
    a.remember(&to, new).unwrap();
    while live.try_recv().is_ok() {}
    timeout(Duration::from_secs(45), live.recv()).await.expect("not connected again").unwrap();
    println!("SPEED killed, started again, live numbers after {:?}", t.elapsed());
}
