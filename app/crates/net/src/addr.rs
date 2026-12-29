//! Addresses of PCs: their stored form, what may be dialed, and the text in an invite link.
use iroh::{EndpointAddr, EndpointId, RelayUrl, TransportAddr};
use ps_core::{
    api::Relay,
    types::{PsError, Result},
};
use serde::{Deserialize, Serialize};
use std::net::{IpAddr, SocketAddr};

const MAX_IPS: usize = 16;
const MAX_RELAYS: usize = 4;
const MAX_BYTES: usize = 2048;
const LINK: &str = "corevoy://join/";

/// Our own form, so a new iroh version cannot change what is stored.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct Addr {
    pub id: [u8; 32],
    pub ips: Vec<SocketAddr>,
    pub relays: Vec<String>,
}

fn usable(a: &SocketAddr) -> bool {
    a.port() != 0 && !a.ip().is_unspecified() && !a.ip().is_multicast() && a.ip() != IpAddr::from([255, 255, 255, 255])
}
/// New ones first, no doubles, not more than `max`.
fn front<T: PartialEq>(old: &mut Vec<T>, new: impl IntoIterator<Item = T>, max: usize) {
    let mut v: Vec<T> = vec![];
    for x in new.into_iter().chain(old.drain(..)) {
        if v.len() < max && !v.contains(&x) {
            v.push(x);
        }
    }
    *old = v;
}

impl Addr {
    pub fn of(a: &EndpointAddr) -> Self {
        Self {
            id: *a.id.as_bytes(),
            ips: a.ip_addrs().filter(|x| usable(x)).take(MAX_IPS).copied().collect(),
            relays: a.relay_urls().take(MAX_RELAYS).map(|u| u.to_string()).collect(),
        }
    }
    pub fn encode(&self) -> Vec<u8> {
        postcard::to_stdvec(self).unwrap_or_default()
    }
    /// From a file, a link or another PC: checked and shortened.
    pub fn decode(b: &[u8]) -> Result<Self> {
        let bad = || PsError::BadInput("the address of the PC cannot be read".into());
        if b.len() > MAX_BYTES {
            return Err(bad());
        }
        let (mut a, rest) = postcard::take_from_bytes::<Self>(b).map_err(|_| bad())?;
        if !rest.is_empty() || EndpointId::from_bytes(&a.id).is_err() {
            return Err(bad());
        }
        a.ips.retain(usable);
        a.ips.truncate(MAX_IPS);
        a.relays.truncate(MAX_RELAYS);
        Ok(a)
    }
    pub fn add(&mut self, ips: impl IntoIterator<Item = SocketAddr>, relays: impl IntoIterator<Item = String>) {
        front(&mut self.ips, ips.into_iter().filter(usable), MAX_IPS);
        front(&mut self.relays, relays, MAX_RELAYS);
    }
    /// What may be contacted. Relay addresses come from other PCs, so only relays of our own
    /// setting pass: none at all when the relay is off.
    pub fn dial(&self, id: EndpointId, own: &[RelayUrl], all_relays: bool) -> EndpointAddr {
        let theirs = |u: &RelayUrl| self.relays.iter().any(|r| r.parse::<RelayUrl>().is_ok_and(|r| r == *u));
        let all = all_relays || !own.iter().any(theirs);
        let relays = own.iter().filter(|u| all || theirs(u)).cloned().map(TransportAddr::Relay);
        EndpointAddr::from_parts(id, self.ips.iter().copied().map(TransportAddr::Ip).chain(relays))
    }
}

/// The relays that the setting allows.
pub(crate) fn relays(r: &Relay) -> Result<Vec<RelayUrl>> {
    match r {
        Relay::Off => Ok(vec![]),
        Relay::Public => Ok(iroh::defaults::prod::default_relay_map().urls()),
        Relay::Custom(u) => {
            let bad = || PsError::BadInput("the relay address must look like https://relay.example.com".into());
            let u: RelayUrl = u.trim().parse().map_err(|_| bad())?;
            if u.scheme() != "https" || u.host_str().is_none() || !u.username().is_empty() || u.password().is_some() {
                return Err(bad());
            }
            Ok(vec![u])
        }
    }
}

pub(crate) enum Entered {
    Digits(String),
    Link { addr: Addr, secret: [u8; 16] },
}
#[derive(Serialize, Deserialize)]
struct LinkBody {
    v: u8,
    addr: Addr,
    secret: [u8; 16],
}

pub(crate) fn make_link(addr: &Addr, secret: &[u8; 16]) -> String {
    let b = postcard::to_stdvec(&LinkBody { v: 1, addr: addr.clone(), secret: *secret }).unwrap_or_default();
    format!("{LINK}{}", data_encoding::BASE64URL_NOPAD.encode(&b))
}
pub(crate) fn parse_entered(text: &str) -> Result<Entered> {
    let bad = || PsError::BadInput("this is neither a 6-digit code nor an invite link".into());
    let t = text.trim();
    if t.len() > 2 * MAX_BYTES {
        return Err(bad());
    }
    if let Some(rest) = t.strip_prefix(LINK) {
        let b = data_encoding::BASE64URL_NOPAD.decode(rest.trim_end_matches('/').as_bytes()).map_err(|_| bad())?;
        if b.first().is_some_and(|v| *v > 1) {
            return Err(PsError::BadInput("this link was made by a newer version, update first".into()));
        }
        let (l, rest) = postcard::take_from_bytes::<LinkBody>(&b).map_err(|_| bad())?;
        if l.v != 1 || !rest.is_empty() {
            return Err(bad());
        }
        return Ok(Entered::Link { addr: Addr::decode(&l.addr.encode())?, secret: l.secret });
    }
    let d: String = t.chars().filter(|c| !c.is_whitespace() && *c != '-').collect();
    if d.len() == 6 && d.bytes().all(|c| c.is_ascii_digit()) {
        Ok(Entered::Digits(d))
    } else {
        Err(bad())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    fn id() -> EndpointId {
        iroh::SecretKey::from_bytes(&[7; 32]).public()
    }
    fn a(s: &str) -> SocketAddr {
        s.parse().unwrap()
    }

    #[test]
    fn link_round_trip_and_garbage() {
        let addr = Addr { id: *id().as_bytes(), ips: vec![a("192.168.1.2:5"), a("[fe80::1]:6"), a("100.64.1.2:7")], relays: vec![] };
        let l = make_link(&addr, &[9; 16]);
        let Ok(Entered::Link { addr: b, secret }) = parse_entered(&format!(" {l}\n")) else { panic!() };
        assert_eq!((b, secret), (addr, [9; 16]));
        let cut = &l[..l.len() - 4];
        for t in ["", "12345", "1234567", "12345a", LINK, "corevoy://join/AAAA", "https://x.y", "corevoy://join/%%%", cut] {
            assert!(parse_entered(t).is_err(), "{t}");
        }
        assert!(matches!(parse_entered("123 456"), Ok(Entered::Digits(d)) if d == "123456"));
        assert!(matches!(parse_entered("001-002"), Ok(Entered::Digits(d)) if d == "001002"));
    }
    #[test]
    fn relay_addresses_of_others_are_never_used() {
        let x = Addr { id: *id().as_bytes(), ips: vec![a("10.0.0.1:5")], relays: vec!["https://evil.example/".into()] };
        assert_eq!(x.dial(id(), &relays(&Relay::Off).unwrap(), true).relay_urls().count(), 0);
        let own = relays(&Relay::Custom("https://relay.example".into())).unwrap();
        let d = x.dial(id(), &own, false);
        assert_eq!(d.relay_urls().cloned().collect::<Vec<_>>(), own);
        for bad in ["http://relay.example", "https://u:p@relay.example", "nonsense", ""] {
            assert!(relays(&Relay::Custom(bad.into())).is_err(), "{bad}");
        }
    }
    #[test]
    fn stored_addresses_are_checked() {
        let many = (1..100).map(|p| SocketAddr::from(([10, 0, 0, 1], p))).collect();
        let x = Addr { id: *id().as_bytes(), ips: many, relays: vec![] };
        assert_eq!(Addr::decode(&x.encode()).unwrap().ips.len(), MAX_IPS);
        let y = Addr { id: x.id, ips: vec![a("0.0.0.0:5"), a("224.0.0.1:5"), a("1.2.3.4:0"), a("100.100.1.1:9")], relays: vec![] };
        assert_eq!(Addr::decode(&y.encode()).unwrap().ips, vec![a("100.100.1.1:9")]);
        assert!(Addr::decode(&vec![0; 5000]).is_err());
        assert!(Addr::decode(b"x").is_err());
        let mut z = Addr { id: x.id, ..Default::default() };
        z.add([a("10.0.0.1:1")], []);
        z.add([a("10.0.0.2:1"), a("10.0.0.1:1")], []);
        assert_eq!(z.ips, vec![a("10.0.0.2:1"), a("10.0.0.1:1")]);
    }
}
