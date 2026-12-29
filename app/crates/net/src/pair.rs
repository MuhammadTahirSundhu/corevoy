//! Pairing: SPAKE2 on a 6-digit code (same network) or on the 128-bit secret of a link.
//!
//! Joiner                                   Inviter
//!   Start { spake, link }          ->        counts the try first
//!                                  <-        Reply { spake, confirm }
//!   checks confirm: only now it knows that the other side has the code, and only then it sends
//!   Confirm { confirm, names }     ->        checks confirm: the invite is used up now
//!                                  <-        Wait, and later Approved or Refused
//!
//! Both endpoint keys, both roles, both messages and the kind of secret go into the key. A
//! man in the middle that knows the code gets two different keys, so the words differ. The time
//! limit of 10 s per step leaves no time to search for a key with the same words (33 bits).
use crate::{
    addr::{make_link, parse_entered, Addr, Entered},
    discover, lock,
    net::{Inner, DIAL_TIME},
    short, to_endpoint, to_peer,
    wire::{cut, code, conn_err, read_frame, slow, write_frame},
    Net,
};
use iroh::endpoint::{Connection, ConnectionError, RecvStream, SendStream, VarInt};
use ps_core::{
    api::InviteView,
    peer::{PairMsg, ALPN_PAIR, MAX_FRAME},
    trust::Signed,
    types::{PeerId, PsError, Result},
    words::three_words,
};
use rand::{rngs::OsRng, Rng, RngCore};
use spake2::{Ed25519Group, Identity, Password, Spake2};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::{
    sync::{mpsc, oneshot, Semaphore},
    time::timeout,
};
use tokio_util::sync::CancellationToken;

const LIFE: Duration = Duration::from_secs(600);
/// The link holds 128 random bits: it may live until a friend somewhere else has read the message.
const LINK_LIFE: Duration = Duration::from_secs(3600);
/// A PC that just turned on "Over the internet" needs a moment until a link can say where it is.
const RELAY_TIME: Duration = Duration::from_secs(6);
const TRIES: u8 = 5;
/// Every step before the approval.
const STEP: Duration = Duration::from_secs(10);
/// How long to wait for the reason after a stream ended.
const REASON_TIME: Duration = Duration::from_secs(2);
/// A message before the approval is small.
const SMALL: usize = 4096;
/// How long to look for a PC with an open invite in the same network.
const LOOK: Duration = Duration::from_secs(8);
/// A code is shown to at most this many PCs, so false ones cannot collect many guesses.
const MAX_CANDIDATES: usize = 8;

/// What an invite is for. Stays on this PC; the other side learns it only from the answer.
#[derive(Clone, Debug, PartialEq)]
pub enum InviteKind {
    Group { name: String, personal: bool },
    Pass { sharer_name: String },
}
#[derive(Clone, Debug)]
pub enum PairAnswer {
    /// `sharer_addr` for a pass: the address of the sharer (`Net::addr_of`).
    Approve { roster: Option<Signed>, pass: Option<Signed>, sharer_addr: Option<Vec<u8>> },
    Refuse,
}
#[derive(Clone, Debug)]
pub enum PairEvent {
    /// Inviter: somebody proved the code. The invite with this `code` is used up. Compare the words, then `answer`.
    Request { id: String, code: String, kind: InviteKind, peer: PeerId, person: String, pc_name: String, words: [String; 3] },
    /// Joiner: show the words and wait. The names are empty: nothing is told before approval.
    Compare { id: String, peer: PeerId, person: String, pc_name: String, words: [String; 3] },
    /// Joiner: check the signatures, then use them.
    Approved { id: String, peer: PeerId, roster: Option<Signed>, pass: Option<Signed>, sharer_addr: Option<Vec<u8>> },
    /// Joiner: the owner said no, or the invite ended.
    Refused { id: String, reason: String },
    /// Both sides: the connection was cut or the time is over.
    Failed { id: String, reason: String },
    /// The open invite ended without a pairing.
    InviteClosed { code: String, reason: String },
}

struct Invite {
    n: u64,
    kind: InviteKind,
    digits: String,
    secret: [u8; 16],
    /// The code ends earlier than the link.
    code_until: Instant,
    until: Instant,
    tries: u8,
    /// One pairing at a time.
    busy: bool,
    /// The code was right once; it is worth nothing now.
    used: bool,
    token: CancellationToken,
}
type Asked = (PairAnswer, oneshot::Sender<Result<()>>);

pub(crate) struct Pairing {
    invite: Mutex<Option<Invite>>,
    waiting: Mutex<HashMap<String, (bool, mpsc::Sender<Asked>)>>,
    listeners: Mutex<Vec<mpsc::Sender<PairEvent>>>,
    joining: tokio::sync::Mutex<()>,
    count: Mutex<u64>,
    /** Of the code, of the link. */
    life: Mutex<(Duration, Duration)>,
    places: Semaphore,
}
impl Default for Pairing {
    fn default() -> Self {
        Self {
            invite: Default::default(),
            waiting: Default::default(),
            listeners: Default::default(),
            joining: Default::default(),
            count: Default::default(),
            life: Mutex::new((LIFE, LINK_LIFE)),
            places: Semaphore::new(4),
        }
    }
}
impl Pairing {
    pub fn is_open(&self) -> bool {
        lock(&self.invite).as_ref().is_some_and(|i| !i.used && i.tries > 0 && Instant::now() < i.until)
    }
    /// The code still works: other PCs in this network may ask.
    pub fn has_code(&self) -> bool {
        self.is_open() && lock(&self.invite).as_ref().is_some_and(|i| Instant::now() < i.code_until)
    }
    fn tell(&self, e: PairEvent) {
        lock(&self.listeners).retain(|l| !matches!(l.try_send(e.clone()), Err(mpsc::error::TrySendError::Closed(_))));
    }
}

/// The place of the one running try. Given back when the try ends without the right code.
struct Turn {
    inner: Arc<Inner>,
    n: u64,
    code: String,
    password: Vec<u8>,
    kind: InviteKind,
    until: Instant,
    tries_left: u8,
    token: CancellationToken,
    right: bool,
}
enum NoTurn {
    Closed,
    Busy,
}
impl Turn {
    fn take(inner: &Arc<Inner>, link: bool) -> std::result::Result<Self, NoTurn> {
        let mut g = lock(&inner.pairing.invite);
        let i = g.as_mut().filter(|i| !i.used && i.tries > 0 && Instant::now() < if link { i.until } else { i.code_until }).ok_or(NoTurn::Closed)?;
        if i.busy {
            return Err(NoTurn::Busy);
        }
        i.busy = true;
        // Before anything is answered: stopping half way costs a try too.
        i.tries -= 1;
        let password = if link { i.secret.to_vec() } else { i.digits.clone().into_bytes() };
        Ok(Self { inner: inner.clone(), n: i.n, code: i.digits.clone(), password, kind: i.kind.clone(), until: i.until, tries_left: i.tries, token: i.token.clone(), right: false })
    }
    /// False if the invite ended in the meantime.
    fn use_up(&mut self) -> bool {
        let mut g = lock(&self.inner.pairing.invite);
        let ok = match g.as_mut() {
            Some(i) if i.n == self.n && Instant::now() < i.until => {
                i.used = true;
                true
            }
            _ => false,
        };
        drop(g);
        self.right = ok;
        self.inner.show_invite();
        ok
    }
}
impl Drop for Turn {
    fn drop(&mut self) {
        let over = {
            let mut g = lock(&self.inner.pairing.invite);
            match g.as_mut() {
                Some(i) if i.n == self.n => {
                    i.busy = false;
                    self.right || i.tries == 0
                }
                _ => false,
            }
        };
        if over {
            self.inner.end_invite(Some(self.n), (!self.right).then_some("too many wrong tries"));
        }
    }
}

struct Keys {
    joiner: [u8; 32],
    inviter: [u8; 32],
    words: [u8; 32],
}
/// `a` is always the joiner. The length before each part keeps the parts apart.
fn keys(shared: &[u8], link: bool, a: &PeerId, b: &PeerId, msg_a: &[u8], msg_b: &[u8]) -> Keys {
    let mut h = blake3::Hasher::new_derive_key("corevoy pairing 1: key");
    for part in [shared, &[u8::from(link)], a.0.as_bytes(), b.0.as_bytes(), msg_a, msg_b] {
        h.update(&(part.len() as u64).to_le_bytes()).update(part);
    }
    let k = *h.finalize().as_bytes();
    Keys {
        joiner: blake3::derive_key("corevoy pairing 1: joiner has the code", &k),
        inviter: blake3::derive_key("corevoy pairing 1: inviter has the code", &k),
        words: blake3::derive_key("corevoy pairing 1: words", &k),
    }
}
/// `blake3::Hash` compares in constant time.
fn same(a: &[u8; 32], b: &[u8; 32]) -> bool {
    blake3::Hash::from_bytes(*a) == blake3::Hash::from_bytes(*b)
}
fn names(joiner: &PeerId, inviter: &PeerId) -> (Identity, Identity) {
    (Identity::new(format!("corevoy joiner {}", joiner.0).as_bytes()), Identity::new(format!("corevoy inviter {}", inviter.0).as_bytes()))
}
fn random<const N: usize>() -> [u8; N] {
    let mut b = [0u8; N];
    OsRng.fill_bytes(&mut b);
    b
}
/// Text of another PC for the window: one line, no control or direction characters.
fn clean(s: &str, max: usize) -> String {
    let bad = |c: char| c.is_control() || matches!(c, '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}');
    s.chars().filter(|c| !bad(*c)).take(max).collect::<String>().trim().to_string()
}
fn close(c: &Connection, why: u32) {
    c.close(VarInt::from_u32(why), b"");
}
fn unexpected() -> PsError {
    PsError::BadInput("the other PC sent an unexpected message".into())
}

impl Inner {
    /// `n`: only this invite. Also ends a pairing that still waits for the approval.
    fn end_invite(&self, n: Option<u64>, why: Option<&str>) {
        let old = {
            let mut g = lock(&self.pairing.invite);
            match g.as_ref() {
                Some(i) if n.is_none_or(|n| n == i.n) => g.take(),
                _ => None,
            }
        };
        let Some(old) = old else { return };
        old.token.cancel();
        self.show_invite();
        if let (false, Some(w)) = (old.used, why) {
            self.pairing.tell(PairEvent::InviteClosed { code: old.digits.clone(), reason: w.into() });
        }
    }
    /// Tells the local network if an invite is open.
    fn show_invite(&self) {
        if let Ok(ep) = self.ep() {
            discover::set_invite_flag(&ep, self.pairing.has_code());
        }
    }
    fn wait_for_answer(&self, id: &str, inviter: bool) -> mpsc::Receiver<Asked> {
        let (tx, rx) = mpsc::channel(1);
        let mut w = lock(&self.pairing.waiting);
        w.retain(|_, (_, t)| !t.is_closed());
        w.insert(id.into(), (inviter, tx));
        rx
    }
}

/// Inviter side of one connection.
pub(crate) async fn serve(inner: Arc<Inner>, conn: Connection, from: PeerId) {
    let Ok(_place) = inner.pairing.places.try_acquire() else { return close(&conn, code::BUSY) };
    if !inner.pairing.is_open() {
        return close(&conn, code::NO_INVITE);
    }
    let Ok(Ok((mut send, mut recv))) = timeout(STEP, conn.accept_bi()).await else { return close(&conn, code::DONE) };
    // The streams must live until the connection is closed. A dropped stream ends normally, and
    // the joiner could see that end before the reason in the close.
    match exchange(&inner, &conn, &from, &mut send, &mut recv).await {
        Ok(()) => close(&conn, code::DONE),
        Err(NoTurn::Closed) => close(&conn, code::NO_INVITE),
        Err(NoTurn::Busy) => close(&conn, code::BUSY),
    }
}
async fn exchange(inner: &Arc<Inner>, conn: &Connection, from: &PeerId, send: &mut SendStream, recv: &mut RecvStream) -> std::result::Result<(), NoTurn> {
    let done = |_| {};
    let Ok(Some(PairMsg::Start { spake, link })) = read_frame(recv, SMALL, Some(STEP)).await else { return Ok(()) };
    let mut turn = Turn::take(inner, link)?;
    let (a, b) = names(from, &inner.me);
    let (state, mine) = Spake2::<Ed25519Group>::start_b(&Password::new(&turn.password), &a, &b);
    // A broken message goes the same way as a wrong code.
    let shared = state.finish(&spake).unwrap_or_else(|_| random::<32>().to_vec());
    let k = keys(&shared, link, from, &inner.me, &spake, &mine);
    if write_frame(send, &PairMsg::Reply { spake: mine, confirm: k.inviter }).await.is_err() {
        return Ok(());
    }
    let Ok(Some(PairMsg::Confirm { confirm, person, pc_name })) = read_frame(recv, SMALL, Some(STEP)).await else { return Ok(()) };
    if !same(&confirm, &k.joiner) {
        tracing::info!(peer = short(from), tries_left = turn.tries_left, "a wrong pairing code");
        let left = turn.tries_left;
        drop(turn);
        last_word(conn, send, &PairMsg::Wrong { tries_left: left }).await.unwrap_or_else(done);
        return Ok(());
    }
    if !turn.use_up() {
        return Err(NoTurn::Closed);
    }
    let id = hex::encode(random::<16>());
    let mut answer = inner.wait_for_answer(&id, true);
    if write_frame(send, &PairMsg::Wait).await.is_err() {
        return Ok(());
    }
    inner.pairing.tell(PairEvent::Request { id: id.clone(), code: turn.code.clone(), kind: turn.kind.clone(), peer: from.clone(), person: clean(&person, 64), pc_name: clean(&pc_name, 64), words: three_words(&k.words) });
    let failed = |reason: &str| inner.pairing.tell(PairEvent::Failed { id: id.clone(), reason: reason.into() });
    let refuse = |reason: &str| PairMsg::Refused { reason: reason.into() };
    let left = turn.until.saturating_duration_since(Instant::now());
    tokio::select! {
        a = answer.recv() => match a {
            Some((PairAnswer::Approve { roster, pass, sharer_addr }, back)) => {
                inner.note_paths(conn, from);
                let r = last_word(conn, send, &PairMsg::Approved { roster, pass, sharer_addr }).await;
                let _ = back.send(r);
            }
            Some((PairAnswer::Refuse, back)) => {
                let _ = back.send(Ok(()));
                last_word(conn, send, &refuse("the owner said no")).await.unwrap_or_else(done);
            }
            None => {}
        },
        _ = conn.closed() => failed("the other PC went away"),
        _ = turn.token.cancelled() => {
            failed("the invite was closed");
            last_word(conn, send, &refuse("the invite was closed")).await.unwrap_or_else(done);
        }
        _ = tokio::time::sleep(left) => {
            failed("the invite expired");
            last_word(conn, send, &refuse("the invite expired")).await.unwrap_or_else(done);
        }
    }
    Ok(())
}
/// Sends the last message and waits until the joiner has it.
async fn last_word(conn: &Connection, send: &mut SendStream, m: &PairMsg) -> Result<()> {
    write_frame(send, m).await?;
    let _ = send.finish();
    // The joiner closes the connection after it has read the message.
    let r = match timeout(STEP, conn.closed()).await {
        Ok(ConnectionError::ApplicationClosed(c)) if c.error_code == VarInt::from_u32(code::DONE) => Ok(()),
        _ => Err(PsError::NotReachable("the other PC did not get the answer".into())),
    };
    close(conn, code::DONE);
    r
}

struct Proved {
    conn: Connection,
    recv: RecvStream,
    peer: PeerId,
    words: [String; 3],
}
/// Why the PC of an invite cannot be reached. `allowed` = "Over the internet" is on here, `there` and
/// `here` = that PC, this PC can be found over the internet.
fn no_way(link: bool, allowed: bool, there: bool, here: bool) -> &'static str {
    if !link {
        "the PC of the invite does not answer. Are both PCs in the same network?"
    } else if !allowed {
        "the PC of the invite is not in this network. Turn on \"Over the internet\" here"
    } else if !there {
        "the PC of the invite is not in this network. Turn on \"Over the internet\" there and make a new link"
    } else if !here {
        "this PC has no internet, or the connection servers do not answer"
    } else {
        "the PC of the invite does not answer. Is it on, and is the invite still open there?"
    }
}
/// Joiner side, until the code is proved by both.
async fn prove(inner: &Arc<Inner>, addr: &Addr, password: &[u8], link: bool) -> Result<Proved> {
    let to = inner.dial_addr(addr, false)?;
    let no = || {
        let (allowed, there, here) = (inner.online_allowed(), !addr.relays.is_empty(), !inner.my_addr().relays.is_empty());
        PsError::NotReachable(no_way(link, allowed, there, here).into())
    };
    let conn = timeout(DIAL_TIME, inner.ep()?.connect(to, ALPN_PAIR)).await.map_err(|_| no())?.map_err(|_| no())?;
    let r = prove_on(inner, &conn, password, link).await;
    match r {
        Ok((recv, words)) => Ok(Proved { peer: to_peer(&conn.remote_id()), conn, recv, words }),
        Err(e) => {
            let e = if matches!(e, PsError::NotReachable(_)) { why_ended(&conn, e).await } else { e };
            close(&conn, code::DONE);
            Err(e)
        }
    }
}
/// A stream can end a moment before the close with the reason arrives.
async fn why_ended(conn: &Connection, e: PsError) -> PsError {
    match timeout(REASON_TIME, conn.closed()).await {
        Ok(c) => conn_err(&c),
        Err(_) => e,
    }
}
/// The next message. An end without a message is a cut, not a wrong message.
async fn next(recv: &mut RecvStream) -> Result<PairMsg> {
    read_frame(recv, SMALL, Some(STEP)).await?.ok_or_else(cut)
}
async fn prove_on(inner: &Arc<Inner>, conn: &Connection, password: &[u8], link: bool) -> Result<(RecvStream, [String; 3])> {
    let peer = to_peer(&conn.remote_id());
    let (mut send, mut recv) = timeout(STEP, conn.open_bi()).await.map_err(|_| slow())?.map_err(|e| conn_err(&e))?;
    let (a, b) = names(&inner.me, &peer);
    let (state, mine) = Spake2::<Ed25519Group>::start_a(&Password::new(password), &a, &b);
    write_frame(&mut send, &PairMsg::Start { spake: mine.clone(), link }).await?;
    let PairMsg::Reply { spake, confirm } = next(&mut recv).await? else { return Err(unexpected()) };
    let shared = state.finish(&spake).unwrap_or_else(|_| random::<32>().to_vec());
    let k = keys(&shared, link, &inner.me, &peer, &mine, &spake);
    if !same(&confirm, &k.inviter) {
        // Tells only that it was wrong: random bytes, no names.
        write_frame(&mut send, &PairMsg::Confirm { confirm: random(), person: String::new(), pc_name: String::new() }).await?;
        return match next(&mut recv).await? {
            PairMsg::Wrong { tries_left } => Err(PsError::WrongCode { tries_left: tries_left.min(TRIES) }),
            _ => Err(unexpected()),
        };
    }
    let (person, pc_name) = inner.handler.person();
    write_frame(&mut send, &PairMsg::Confirm { confirm: k.joiner, person: clean(&person, 64), pc_name: clean(&pc_name, 64) }).await?;
    match next(&mut recv).await? {
        PairMsg::Wait => Ok((recv, three_words(&k.words))),
        _ => Err(unexpected()),
    }
}
/// Joiner side, waiting for the owner.
async fn wait_for_owner(inner: Arc<Inner>, id: String, mut p: Proved, mut answer: mpsc::Receiver<Asked>) {
    let tell = |e| inner.pairing.tell(e);
    let failed = |id, reason: &str| PairEvent::Failed { id, reason: reason.into() };
    let wait = LIFE + Duration::from_secs(60);
    tokio::select! {
        m = read_frame::<PairMsg>(&mut p.recv, MAX_FRAME, Some(wait)) => {
            match m {
                Ok(Some(PairMsg::Approved { roster, pass, sharer_addr })) => {
                    inner.note_paths(&p.conn, &p.peer);
                    tell(PairEvent::Approved { id, peer: p.peer.clone(), roster, pass, sharer_addr });
                }
                Ok(Some(PairMsg::Refused { reason })) => tell(PairEvent::Refused { id, reason: clean(&reason, 200) }),
                // No refusal came before the end: the other PC stopped or went away.
                Ok(None) | Err(PsError::NotReachable(_)) => tell(failed(id, "the connection to the other PC was cut")),
                _ => tell(failed(id, "the other PC sent an unexpected message")),
            }
            close(&p.conn, code::DONE);
        }
        a = answer.recv() => {
            close(&p.conn, code::STOPPED);
            if let Some((_, back)) = a { let _ = back.send(Ok(())); }
            tell(PairEvent::Refused { id, reason: "you stopped it".into() });
        }
        _ = inner.token.cancelled() => close(&p.conn, code::STOPPED),
    }
}

impl Net {
    /// Opens one invite (an older one is closed): 5 tries, one use. The code works 10 minutes in
    /// the same network, the link one hour everywhere this PC can be reached. Show them, never log them.
    pub async fn invite(&self, what: InviteKind) -> Result<InviteView> {
        let inner = &self.inner;
        if inner.token.is_cancelled() {
            return Err(PsError::NotReady("the network part is closed".into()));
        }
        inner.end_invite(None, Some("a new invite was made"));
        let (life, link_life) = *lock(&inner.pairing.life);
        let wait = Instant::now();
        while inner.online_allowed() && inner.my_addr().relays.is_empty() && wait.elapsed() < RELAY_TIME {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let me = inner.my_addr();
        let (digits, secret) = (format!("{:06}", OsRng.gen_range(0..1_000_000u32)), random::<16>());
        let link = make_link(&me, &secret);
        let token = inner.token.child_token();
        let n = {
            let mut c = lock(&inner.pairing.count);
            *c += 1;
            *c
        };
        let for_pass = matches!(what, InviteKind::Pass { .. });
        *lock(&inner.pairing.invite) = Some(Invite { n, kind: what, digits: digits.clone(), secret, code_until: Instant::now() + life, until: Instant::now() + link_life, tries: TRIES, busy: false, used: false, token: token.clone() });
        inner.show_invite();
        let weak = Arc::downgrade(inner);
        tokio::spawn(async move {
            tokio::select! { _ = tokio::time::sleep(life) => {}, _ = token.cancelled() => return }
            if let Some(i) = weak.upgrade() {
                i.show_invite();
            }
            tokio::select! { _ = tokio::time::sleep(link_life - life) => {}, _ = token.cancelled() => return }
            if let Some(i) = weak.upgrade() {
                i.end_invite(Some(n), Some("the invite expired"));
            }
        });
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
        Ok(InviteView { code: digits, link, expires: (now + life).as_secs(), link_expires: (now + link_life).as_secs(), everywhere: !me.relays.is_empty(), for_pass })
    }
    /// Also ends a pairing that still waits for the approval.
    pub fn cancel_invite(&self) {
        self.inner.end_invite(None, Some("the invite was closed"));
    }
    /// Returns the id of the pairing as soon as both sides have proved the code (some seconds).
    /// `Compare` comes as an event, later `Approved`, `Refused` or `Failed`.
    pub async fn join(&self, code_or_link: &str) -> Result<String> {
        let inner = &self.inner;
        let entered = parse_entered(code_or_link)?;
        let Ok(_one) = inner.pairing.joining.try_lock() else { return Err(PsError::NotReady("another join is running".into())) };
        let proved = match entered {
            Entered::Link { addr, .. } if hex::encode(addr.id) == inner.me.0 => return Err(PsError::BadInput("this invite is from this PC".into())),
            Entered::Link { addr, secret } => prove(inner, &addr, &secret, true).await?,
            Entered::Digits(d) => self.find(&d).await?,
        };
        let id = hex::encode(random::<16>());
        let answer = inner.wait_for_answer(&id, false);
        inner.pairing.tell(PairEvent::Compare { id: id.clone(), peer: proved.peer.clone(), person: String::new(), pc_name: String::new(), words: proved.words.clone() });
        tokio::spawn(wait_for_owner(inner.clone(), id.clone(), proved, answer));
        Ok(id)
    }
    /// Asks the PCs of this network that have an open invite, one after the other.
    async fn find(&self, digits: &str) -> Result<Proved> {
        let inner = &self.inner;
        let stop = inner.token.child_token();
        let _stop = stop.clone().drop_guard();
        discover::quick_look(inner, stop);
        let end = tokio::time::Instant::now() + LOOK;
        while inner.lan.inviting().is_empty() {
            let more = inner.lan.changed.notified();
            // The second look covers a change between the first look and `notified`.
            let step = tokio::time::Instant::now() + Duration::from_secs(1);
            if tokio::time::timeout_at(end.min(step), more).await.is_err() && tokio::time::Instant::now() >= end {
                return Err(PsError::NotFound("no PC with an open invite was found in this network. Use the invite link instead".into()));
            }
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
        let mut result = PsError::NotFound("the invite is not open any more".into());
        for (peer, ips) in inner.lan.inviting().into_iter().filter(|p| p.0 != inner.me).take(MAX_CANDIDATES) {
            let Ok(id) = to_endpoint(&peer) else { continue };
            match prove(inner, &Addr { id: *id.as_bytes(), ips, relays: vec![] }, digits.as_bytes(), false).await {
                Ok(p) => return Ok(p),
                // "Wrong" is the most useful answer if there are several.
                Err(e) => if !matches!(result, PsError::WrongCode { .. }) { result = e },
            }
        }
        Err(result)
    }
    /// Events from now on. Keep the receiver and read it all the time; at most 64 wait.
    pub fn pair_events(&self) -> mpsc::Receiver<PairEvent> {
        let (tx, rx) = mpsc::channel(64);
        lock(&self.inner.pairing.listeners).push(tx);
        rx
    }
    /// Inviter: approve or refuse. `Ok` after `Approve` means that the other PC has received it.
    /// Joiner: only `Refuse`, to stop waiting.
    pub async fn answer(&self, pair: &str, reply: PairAnswer) -> Result<()> {
        let gone = || PsError::NotFound("this pairing is over".into());
        let (inviter, tx) = lock(&self.inner.pairing.waiting).get(pair).cloned().ok_or_else(gone)?;
        if !inviter && matches!(reply, PairAnswer::Approve { .. }) {
            return Err(PsError::NotAllowed("only the owner on the other PC can approve".into()));
        }
        lock(&self.inner.pairing.waiting).remove(pair);
        let (back, done) = oneshot::channel();
        tx.send((reply, back)).await.map_err(|_| gone())?;
        done.await.map_err(|_| gone())?
    }

    /// Tests only: a shorter life for the next invite. It can never be longer than 10 minutes.
    #[doc(hidden)]
    pub fn test_invite_life(&self, d: Duration) {
        *lock(&self.inner.pairing.life) = (d.min(LIFE), d.min(LIFE));
    }
    /// Tests only: a shorter life for the next code, while its link lives on.
    #[doc(hidden)]
    pub fn test_link_life(&self, code: Duration, link: Duration) {
        *lock(&self.inner.pairing.life) = (code.min(link).min(LIFE), link.min(LINK_LIFE));
    }
    /// Tests only: what mDNS would report, where multicast cannot be used.
    #[doc(hidden)]
    pub fn test_seen_on_lan(&self, addr: &[u8], invite: bool) -> Result<()> {
        let a = Addr::decode(addr)?;
        let peer = PeerId(hex::encode(a.id));
        let known = self.inner.handler.known(&peer);
        self.inner.lan.put(peer, a.ips, invite, known);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_failed_join_names_what_to_do() {
        let has = |t: &str, s: &str| assert!(t.contains(s), "{t}");
        has(no_way(false, true, true, true), "same network");
        // By link: first what can be changed here, then what is wrong there.
        has(no_way(true, false, false, false), "\"Over the internet\" here");
        has(no_way(true, true, false, false), "there and make a new link");
        has(no_way(true, true, true, false), "this PC has no internet");
        has(no_way(true, true, true, true), "Is it on");
    }
    /// The full exchange. Each side has its own view of who the two PCs are.
    fn both(pw_a: &[u8], pw_b: &[u8], (a, b_seen): (&PeerId, &PeerId), (a_seen, b): (&PeerId, &PeerId)) -> (Keys, Keys) {
        let (ja, jb) = names(a, b_seen);
        let (ia, ib) = names(a_seen, b);
        let (s1, m1) = Spake2::<Ed25519Group>::start_a(&Password::new(pw_a), &ja, &jb);
        let (s2, m2) = Spake2::<Ed25519Group>::start_b(&Password::new(pw_b), &ia, &ib);
        let (Ok(k1), Ok(k2)) = (s1.finish(&m2), s2.finish(&m1)) else { panic!() };
        (keys(&k1, false, a, b_seen, &m1, &m2), keys(&k2, false, a_seen, b, &m1, &m2))
    }
    #[test]
    fn keys_need_the_same_code_and_the_same_two_pcs() {
        let p = |c: &str| PeerId(c.repeat(32));
        let (a, b, m) = (p("0a"), p("0b"), p("0c"));
        let (x, y) = both(b"123456", b"123456", (&a, &b), (&a, &b));
        assert!(same(&x.joiner, &y.joiner) && same(&x.inviter, &y.inviter) && x.words == y.words);
        assert!(x.joiner != x.inviter && x.words != x.joiner && x.words != x.inviter);
        // Wrong code, and somebody who only passes the messages on under his own key.
        for (x, y) in [both(b"123456", b"123457", (&a, &b), (&a, &b)), both(b"123456", b"123456", (&a, &m), (&m, &b))] {
            assert!(!same(&x.joiner, &y.joiner) && !same(&x.inviter, &y.inviter) && x.words != y.words);
        }
    }
    #[test]
    fn names_of_others_are_cleaned() {
        assert_eq!(clean(" A\n\u{202e}B\u{200b}\0 ", 64), "AB");
        assert_eq!(clean(&"x".repeat(500), 64).len(), 64);
    }
}
