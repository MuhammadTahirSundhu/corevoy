//! Finding PCs in the same network with mDNS. Announced: the public key, addresses, and one
//! character that says if an invite is open. No names of people, PCs or groups.
//! What is heard here is only a hint: the connection proves who the other PC is.
use crate::{lock, net::Inner, to_peer};
use futures::stream::BoxStream;
use iroh::{
    address_lookup::{AddressLookup, EndpointData, Error, Item},
    Endpoint, EndpointId,
};
use ps_core::types::PeerId;
use std::{
    collections::HashMap,
    future::pending,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    sync::{Arc, Mutex, Weak},
    time::Duration,
};
use swarm_discovery::{Discoverer, DropGuard, IpClass, Peer};
use tokio::sync::{mpsc, Notify};
use tokio_util::sync::CancellationToken;

const SERVICE: &str = "corevoy";
/// A false crowd in the network must not fill the memory. Known PCs do not count: they always have
/// a place, and the groups and passes limit how many there are.
const MAX_SEEN: usize = 256;
const MAX_ADDRS: usize = 16;
/// The name of the one character. Versions before had it from iroh, so it stays.
const FLAG: &str = "user-data";
const MAX_CARDS: usize = 16;
/// How soon a new network (other Wi-Fi, cable, VPN) is noticed.
const CHECK_CARDS: Duration = Duration::from_secs(5);

#[derive(PartialEq)]
struct Seen {
    addrs: Vec<SocketAddr>,
    invite: bool,
    known: bool,
}
#[derive(Default)]
pub(crate) struct Lan {
    seen: Mutex<HashMap<PeerId, Seen>>,
    pub changed: Notify,
}
impl Lan {
    /// True if this is new or has changed.
    pub fn put(&self, peer: PeerId, mut addrs: Vec<SocketAddr>, invite: bool, known: bool) -> bool {
        addrs.truncate(MAX_ADDRS);
        addrs.sort();
        let mut m = lock(&self.seen);
        if !known && !m.contains_key(&peer) && m.values().filter(|s| !s.known).count() >= MAX_SEEN {
            return false;
        }
        let seen = Seen { addrs, invite, known };
        if m.get(&peer) == Some(&seen) {
            return false;
        }
        m.insert(peer, seen);
        drop(m);
        self.changed.notify_waiters();
        true
    }
    fn remove(&self, peer: &PeerId) {
        lock(&self.seen).remove(peer);
    }
    pub fn clear(&self) {
        lock(&self.seen).clear();
    }
    pub fn addrs(&self, peer: &PeerId) -> Vec<SocketAddr> {
        lock(&self.seen).get(peer).map(|x| x.addrs.clone()).unwrap_or_default()
    }
    pub fn inviting(&self) -> Vec<(PeerId, Vec<SocketAddr>)> {
        lock(&self.seen).iter().filter(|(_, v)| v.invite).map(|(k, v)| (k.clone(), v.addrs.clone())).collect()
    }
}

/// What this PC says about itself. Kept here, because the search starts again when the network changes.
#[derive(Debug, Default)]
struct Mine {
    now: Mutex<(Vec<SocketAddr>, Option<String>)>,
    changed: Notify,
}
/// Only announces. Finding goes through `Lan`.
#[derive(Debug)]
struct Announce(Arc<Mine>);
impl AddressLookup for Announce {
    fn publish(&self, data: &EndpointData) {
        *lock(&self.0.now) = (data.ip_addrs().copied().collect(), data.user_data().map(|d| d.to_string()));
        self.0.changed.notify_one();
    }
    fn resolve(&self, _: EndpointId) -> Option<BoxStream<'static, Result<Item, Error>>> {
        None
    }
}

pub(crate) fn set_invite_flag(ep: &Endpoint, open: bool) {
    // Always set: the old value stays when there is none.
    if let Ok(d) = if open { "1" } else { "0" }.parse() {
        ep.set_user_data_for_address_lookup(Some(d));
    }
}

/// The addresses of the network cards to speak on. Windows sends multicast to one card only if it
/// may choose, and that can be the virtual card of WSL, where no other PC is.
async fn cards() -> Vec<Ipv4Addr> {
    let all = tokio::task::spawn_blocking(netdev::get_interfaces).await.unwrap_or_default();
    pick(all.iter().filter(|c| c.is_up() && c.is_oper_up() && !c.is_loopback()).map(|c| (c.friendly_name.as_deref().unwrap_or(&c.name), c.ipv4_addrs())))
}
fn pick<'a>(cards: impl Iterator<Item = (&'a str, Vec<Ipv4Addr>)>) -> Vec<Ipv4Addr> {
    let mut v: Vec<_> = cards.filter(|(name, _)| !name.contains("WSL")).flat_map(|(_, a)| a).filter(|a| !a.is_loopback() && !a.is_link_local() && !a.is_unspecified()).collect();
    v.sort();
    v.dedup();
    v.truncate(MAX_CARDS);
    v
}

/// One running search, on the cards that were there when it started.
struct Search {
    cards: Vec<Ipv4Addr>,
    mdns: DropGuard,
    /// Ends when the search has died, for example after a message that is too long for it.
    heard: mpsc::Receiver<(String, Peer)>,
}
impl Search {
    fn open(me: &EndpointId, cards: Vec<Ipv4Addr>, every: Duration, mine: Option<&Mine>) -> Option<Self> {
        let (tx, heard) = mpsc::channel(64);
        let name = data_encoding::BASE32_NOPAD.encode(me.as_bytes()).to_ascii_lowercase();
        // Without a card the system chooses, as the last hope.
        let class = if cards.is_empty() { IpClass::Auto } else { IpClass::V4Only };
        let mdns = Discoverer::new_interactive(SERVICE.into(), name)
            .with_cadence(every)
            .with_ip_class(class)
            .with_multicast_interfaces_v4(cards.clone())
            // Full: the same PC is heard again some seconds later.
            .with_callback(move |id, peer| drop(tx.try_send((id.to_string(), peer.clone()))))
            .spawn(&tokio::runtime::Handle::current())
            .ok()?;
        let s = Self { cards, mdns, heard };
        if let Some(m) = mine {
            s.say(m);
        }
        Some(s)
    }
    fn say(&self, mine: &Mine) {
        let (addrs, flag) = lock(&mine.now).clone();
        self.mdns.remove_all();
        let mut ports: HashMap<u16, Vec<IpAddr>> = HashMap::new();
        for a in addrs {
            ports.entry(a.port()).or_default().push(a.ip());
        }
        for (port, ips) in ports {
            self.mdns.add(port, ips);
        }
        let _ = self.mdns.set_txt_attribute(FLAG.into(), flag);
    }
}

/// Runs until the token ends. `quick`: only look, and look often (while somebody types a code).
pub(crate) fn start(ep: &Endpoint, inner: Weak<Inner>, token: CancellationToken, quick: bool) {
    let (me, every) = (ep.id(), if quick { Duration::from_millis(700) } else { Duration::from_secs(5) });
    let mine = (!quick).then(Arc::<Mine>::default);
    if let Some(m) = &mine {
        match ep.address_lookup() {
            Ok(l) => l.add(Announce(m.clone())),
            Err(_) => return,
        }
    }
    tokio::spawn(async move {
        let mut search: Option<Search> = None;
        let mut check = tokio::time::interval(CHECK_CARDS);
        check.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut told = false;
        loop {
            tokio::select! {
                _ = token.cancelled() => return,
                _ = check.tick() => {
                    let now = cards().await;
                    if search.as_ref().is_some_and(|s| s.cards == now) {
                        continue;
                    }
                    if search.take().is_some() && !quick {
                        // Another network: what was heard in the old one is not true any more.
                        let Some(inner) = inner.upgrade() else { return };
                        inner.lan.clear();
                    }
                    search = Search::open(&me, now, every, mine.as_deref());
                    if search.is_none() && !told {
                        told = true;
                        tracing::warn!("finding PCs in the local network is not possible now");
                    }
                }
                _ = async { match &mine { Some(m) => m.changed.notified().await, None => pending().await } } => {
                    if let (Some(s), Some(m)) = (&search, &mine) {
                        s.say(m);
                    }
                }
                e = async { match &mut search { Some(s) => s.heard.recv().await, None => pending().await } } => {
                    let Some((id, peer)) = e else {
                        search = None;
                        check.reset_after(Duration::from_secs(1));
                        continue;
                    };
                    let Some(inner) = inner.upgrade() else { return };
                    heard(&inner, &me, &id, &peer, quick);
                }
            }
        }
    });
}
fn heard(inner: &Arc<Inner>, me: &EndpointId, id: &str, seen: &Peer, quick: bool) {
    let Ok(id) = id.parse::<EndpointId>() else { return };
    if id == *me {
        return;
    }
    let peer = to_peer(&id);
    if seen.is_expiry() {
        if !quick {
            inner.lan.remove(&peer);
        }
        return;
    }
    let invite = seen.txt_attribute(FLAG) == Some(Some("1"));
    let ips: Vec<_> = seen.addrs().iter().map(|(ip, port)| SocketAddr::new(*ip, *port)).take(MAX_ADDRS).collect();
    inner.heard(&peer, &ips);
    // Heard again and again, but only news is worth a new try to connect.
    if inner.lan.put(peer.clone(), ips, invite, inner.handler.known(&peer)) {
        inner.poke(&peer);
    }
}
pub(crate) fn quick_look(inner: &Arc<Inner>, token: CancellationToken) {
    if let Some(ep) = inner.discovery_endpoint() {
        start(&ep, Arc::downgrade(inner), token, true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_crowd_never_pushes_out_known_pcs() {
        let lan = Lan::default();
        let at = |p: u16| vec![SocketAddr::from(([127, 0, 0, 1], p))];
        lan.put(PeerId("early".into()), at(1), false, true);
        for n in 0..2 * MAX_SEEN {
            lan.put(PeerId(format!("stranger {n}")), at(2), true, false);
        }
        assert_eq!(lock(&lan.seen).len(), MAX_SEEN + 1);
        // One that is seen for the first time while the list is full.
        lan.put(PeerId("late".into()), at(3), false, true);
        assert_eq!(lan.addrs(&PeerId("early".into())), at(1));
        assert_eq!(lan.addrs(&PeerId("late".into())), at(3));
    }
    #[test]
    fn speaks_on_real_cards_and_not_on_the_one_of_wsl() {
        let ip = |s: &str| vec![s.parse::<Ipv4Addr>().expect("an address")];
        let all = [("vEthernet (WSL (Hyper-V firewall))", ip("172.20.128.1")), ("Wi-Fi", ip("192.168.100.134")), ("Ethernet", ip("10.0.0.5")), ("Bluetooth", ip("169.254.3.4")), ("Loopback", ip("127.0.0.1"))];
        assert_eq!(pick(all.into_iter()), [ip("10.0.0.5")[0], ip("192.168.100.134")[0]]);
        assert!(pick([("vEthernet (WSL)", ip("172.20.128.1"))].into_iter()).is_empty());
    }
    #[test]
    fn only_news_counts() {
        let (lan, p) = (Lan::default(), PeerId("a".into()));
        let at = |p: u16| SocketAddr::from(([127, 0, 0, 1], p));
        assert!(lan.put(p.clone(), vec![at(1), at(2)], false, true));
        assert!(!lan.put(p.clone(), vec![at(2), at(1)], false, true));
        assert!(lan.put(p, vec![at(2), at(1)], true, true));
    }
}
