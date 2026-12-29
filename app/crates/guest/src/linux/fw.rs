//! The network walls. Two layers that do not depend on each other:
//! 1. an nftables table of our own, matched only on our user numbers;
//! 2. address rules of systemd on our slice (BPF on our control groups), which stay when
//!    something else in the shared network namespace flushes nftables.
//!
//! All WSL distributions share one network namespace, so nothing here may match anyone else.
use super::{space::{UID0, UID_END}, sys::*};
use ps_core::types::*;
use std::{collections::BTreeSet, net::IpAddr, path::Path};

const DENY4: &[&str] = &["0.0.0.0/8", "10.0.0.0/8", "100.64.0.0/10", "127.0.0.0/8", "169.254.0.0/16", "172.16.0.0/12", "192.0.0.0/24", "192.168.0.0/16", "198.18.0.0/15", "224.0.0.0/3"];
/// Also addresses that only wrap an IPv4 address (mapped, NAT64, 6to4).
const DENY6: &[&str] = &["::/96", "::ffff:0:0/96", "64:ff9b::/96", "64:ff9b:1::/48", "100::/64", "2002::/16", "fc00::/7", "fe80::/10", "fec0::/10", "ff00::/8"];

#[derive(Default)]
pub struct Firewall { applied: Option<(String, String)>, deny: Option<BTreeSet<String>> }

fn resolvers() -> Vec<IpAddr> {
    // With systemd-resolved the first file names only the resolver of the PC itself; Podman then
    // gives the ones behind it to the container.
    let mut v = vec![];
    for f in ["/etc/resolv.conf", "/run/systemd/resolve/resolv.conf"] {
        for ip in std::fs::read_to_string(f).unwrap_or_default().lines().filter_map(|l| l.strip_prefix("nameserver ")?.trim().parse().ok()) {
            if !v.contains(&ip) && v.len() < 8 { v.push(ip); }
        }
    }
    v
}
/// Networks this PC is directly part of, with public addresses too: they are "home" as well.
async fn own_networks() -> Result<BTreeSet<String>> {
    let v: serde_json::Value = serde_json::from_str(&run("/usr/sbin/ip", &["-j", "addr"], None, 10).await?).map_err(int)?;
    let mut out = BTreeSet::new();
    for a in v.as_array().into_iter().flatten().flat_map(|i| i["addr_info"].as_array().into_iter().flatten()) {
        if let (Some(ip), Some(n)) = (a["local"].as_str().and_then(|s| s.parse::<IpAddr>().ok()), a["prefixlen"].as_u64()) { out.insert(net(ip, n as u8)); }
    }
    Ok(out)
}
/// The network of an address in the form nftables gives back.
fn net(ip: IpAddr, bits: u8) -> String {
    match ip {
        IpAddr::V4(a) => { let b = bits.clamp(1, 32); format!("{}/{b}", std::net::Ipv4Addr::from(u32::from(a) & (u32::MAX << (32 - b)))) }
        IpAddr::V6(a) => { let b = bits.clamp(1, 128); format!("{}/{b}", std::net::Ipv6Addr::from(u128::from(a) & (u128::MAX << (128 - b)))) }
    }
}
fn elements(v: &[String]) -> String { if v.is_empty() { String::new() } else { format!("elements = {{ {} }};", v.join(", ")) } }

fn rules(deny: &BTreeSet<String>, no_net: &BTreeSet<u32>, dns: &[IpAddr]) -> String {
    let (d6, d4): (Vec<_>, Vec<_>) = deny.iter().cloned().partition(|n| n.contains(':'));
    let (n6, n4): (Vec<_>, Vec<_>) = dns.iter().partition(|i| i.is_ipv6());
    let text = |v: Vec<&IpAddr>| v.iter().map(ToString::to_string).collect::<Vec<_>>();
    let nonet: Vec<String> = no_net.iter().map(ToString::to_string).collect();
    format!("table inet corevoy {{}}
delete table inet corevoy
table inet corevoy {{
  set deny4 {{ type ipv4_addr; flags interval; auto-merge; {} }}
  set deny6 {{ type ipv6_addr; flags interval; auto-merge; {} }}
  set dns4 {{ type ipv4_addr; {} }}
  set dns6 {{ type ipv6_addr; {} }}
  set nonet {{ type uid; {} }}
  chain out {{
    type filter hook output priority -10; policy accept;
    meta skuid {UID0}-{UID_END} jump space
  }}
  chain space {{
    meta skuid @nonet reject with icmpx type admin-prohibited
    ip daddr @dns4 meta l4proto {{ tcp, udp }} th dport 53 accept
    ip6 daddr @dns6 meta l4proto {{ tcp, udp }} th dport 53 accept
    oifname \"lo\" reject with icmpx type admin-prohibited
    ip daddr @deny4 reject with icmpx type admin-prohibited
    ip6 daddr @deny6 reject with icmpx type admin-prohibited
    meta l4proto {{ tcp, udp }} th dport {{ 53, 853 }} reject with icmpx type admin-prohibited
    meta l4proto {{ tcp, udp, icmp, ipv6-icmp }} accept
    reject with icmpx type admin-prohibited
  }}
}}
", elements(&d4), elements(&d6), elements(&text(n4)), elements(&text(n6)), elements(&nonet))
}

impl Firewall {
    /// Puts the rules in place, or back in place. Fails if they are not really there.
    /// `block`: addresses of the PC; `no_net`: users without internet.
    pub async fn apply(&mut self, block: &BTreeSet<IpAddr>, no_net: &BTreeSet<u32>) -> Result<()> {
        let mut deny: BTreeSet<String> = DENY4.iter().chain(DENY6).map(ToString::to_string).collect();
        deny.extend(own_networks().await?);
        deny.extend(block.iter().map(|ip| net(*ip, if ip.is_ipv6() { 64 } else { 32 })));
        let want = rules(&deny, no_net, &resolvers());
        let have = run("/usr/sbin/nft", &["-n", "list", "table", "inet", "corevoy"], None, 10).await.ok();
        if self.applied.as_ref().is_some_and(|(w, h)| *w == want && Some(h) == have.as_ref()) && self.deny.as_ref() == Some(&deny) { return Ok(()); }
        run("/usr/sbin/nft", &["-f", "-"], Some(&want), 10).await?;
        let got = run("/usr/sbin/nft", &["-n", "list", "table", "inet", "corevoy"], None, 10).await?;
        for must in ["hook output", "jump space", "@deny4", "@deny6", "@nonet", "\"lo\""] { if !got.contains(must) { return Err(int("The network walls are not complete.")); } }
        // The second layer.
        let mut a = vec!["set-property".to_string(), "--runtime".into(), "corevoy.slice".into(), "IPAddressDeny=".into()];
        a.extend(deny.iter().map(|n| format!("IPAddressDeny={n}")));
        run("/usr/bin/systemctl", &a, None, 20).await?;
        (self.applied, self.deny) = (Some((want, got)), Some(deny));
        Ok(())
    }
}
/// Address rules for the slice of one user. Allow wins over deny in systemd, so the resolver is
/// open there; the nftables rule limits it to port 53.
pub fn slice_rules(internet: bool) -> Vec<String> {
    let mut v = vec!["IPAddressAllow=".to_string(), "IPAddressDeny=".into()];
    if internet { v.extend(resolvers().iter().map(|r| format!("IPAddressAllow={r}"))); } else { v.push("IPAddressDeny=any".into()); }
    v
}
pub fn load_block() -> BTreeSet<IpAddr> { load_json(&Path::new(RUN).join("private/block.json")).ok().flatten().unwrap_or_default() }
pub fn save_block(b: &BTreeSet<IpAddr>) -> Result<()> { save_json(&Path::new(RUN).join("private/block.json"), b) }

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    #[test]
    fn networks() {
        assert_eq!(net("172.20.129.199".parse().unwrap(), 20), "172.20.128.0/20");
        assert_eq!(net("2a02:1:2:3:4:5:6:7".parse().unwrap(), 64), "2a02:1:2:3::/64");
        assert_eq!(net("8.8.8.8".parse().unwrap(), 32), "8.8.8.8/32");
    }
}
