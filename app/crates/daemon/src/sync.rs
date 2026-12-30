//! Talks to all known PCs: `Hello` every 30 s and after every change, and `Watch` while somebody
//! needs to know what a PC offers.
use crate::{
    app::App,
    clock::{differ, MAX_DIFF},
    state::*,
};
use ps_core::{audit::Kind, peer::*, trust::*, types::*};
use std::{
    collections::{BTreeSet, HashMap},
    sync::Arc,
    time::Duration,
};
use tokio::time::{sleep, timeout};
use tokio_util::sync::CancellationToken;

const EVERY: Duration = Duration::from_secs(30);

/// Takes signed news from another PC. All of it is checked by its signature, not by who sent it.
pub async fn take_trust(app: &Arc<App>, rosters: Vec<Signed>, passes: Vec<Signed>, cancels: Vec<Signed>) -> Result<()> {
    if rosters.len() > 500 || passes.len() > 2000 || cancels.len() > 2000 {
        return Err(PsError::BadInput("Too much group data".into()));
    }
    let new = app
        .hub
        .read(move |s| {
            let now = s.now();
            let mine = |s: &State| s.trust.groups().filter(|r| r.active(&s.me).is_some()).map(|r| (r.group.clone(), r.name.clone())).collect::<Vec<_>>();
            let before = mine(s);
            let mut new = false;
            for r in &rosters {
                new |= s.trust.put_roster(r, now).unwrap_or(false);
            }
            for p in &passes {
                new |= s.trust.put_pass(p, now).unwrap_or(false);
            }
            for c in &cancels {
                new |= s.trust.put_cancel(c, now).unwrap_or(false);
            }
            if new {
                s.add_again();
                s.dirty = true;
                s.save_trust()?;
                let after = mine(s);
                for (_, name) in before.iter().filter(|g| !after.iter().any(|a| a.0 == g.0)) {
                    s.notice(&format!("You were removed from the group {name}"), false);
                    s.log_app(Kind::Access, "This PC was removed from the group", name, true)?;
                }
                for (_, name) in after.iter().filter(|g| !before.iter().any(|b| b.0 == g.0)) {
                    s.notice(&format!("You are back in the group {name}"), true);
                    s.log_app(Kind::Access, "This PC is back in the group", name, true)?;
                }
            }
            Ok(new)
        })
        .await?;
    if new {
        app.changed().await?;
    }
    Ok(())
}

pub async fn take_facts(app: &Arc<App>, from: &PeerId, facts: PcFacts, person: String, pc_name: String, version: String) -> Result<()> {
    let addr = app.net()?.addr_of(from);
    let link = app.net()?.link(from);
    let p = from.clone();
    app.hub
        .read(move |s| {
            let now = s.now();
            let peer = s.peers.entry(p.clone()).or_default();
            let mut rec = PeerRec { facts: clean_facts(facts), person: clean_name(&person, 40), pc_name: clean_name(&pc_name, 40), ..peer.rec.clone() };
            if let Some(a) = addr {
                rec.addr = a;
            }
            let changed = rec.facts != peer.rec.facts || rec.person != peer.rec.person || rec.pc_name != peer.rec.pc_name || rec.addr != peer.rec.addr;
            // The time alone is not worth a write to the disk every 30 s.
            let save = changed || rec.last_seen.is_none_or(|t| t + 600 < now);
            if save {
                rec.last_seen = Some(now);
            }
            peer.rec = rec;
            peer.version = clean_name(&version, 40);
            let moved = peer.take_link(link);
            s.dirty |= changed || moved || !peer.online;
            (peer.online, peer.lost_since) = (true, None);
            if save {
                s.save_peer(&p)?;
            }
            Ok(())
        })
        .await
}
fn clean_facts(mut f: PcFacts) -> PcFacts {
    f.cpu_name = clean_name(&f.cpu_name, 80);
    for t in [&mut f.gpu_name, &mut f.disk_kind, &mut f.net_kind] {
        *t = t.as_ref().map(|t| clean_name(t, 80));
    }
    f
}

type News = (Vec<Signed>, Vec<Signed>, Vec<Signed>);
/// Only what concerns `to`: groups he is in, and passes of those groups, for him, or on his PC.
fn news_for(s: &State, to: &PeerId) -> News {
    let list = s.trust.pass_list();
    let his = |p: &Pass| p.guest == *to || p.sharer == *to || s.trust.roster(&p.group).is_some_and(|r| r.active(to).is_some());
    let ids: Vec<&PassId> = list.iter().filter(|(p, _)| his(p)).map(|(p, _)| &p.id).collect();
    let passes = s.trust.passes().into_iter().filter(|x| open::<Pass>(D_PASS, x).is_ok_and(|p| ids.contains(&&p.id))).collect();
    let cancels = s.trust.cancels().into_iter().filter(|x| open::<Cancel>(D_CANCEL, x).is_ok_and(|c| ids.contains(&&c.pass))).collect();
    (s.trust.rosters_for(to), passes, cancels)
}
pub fn hello_reply(s: &State, to: &PeerId) -> PeerReply {
    let (rosters, passes, cancels) = news_for(s, to);
    let (person, pc_name) = (s.meta.person.clone(), s.meta.pc_name.clone());
    PeerReply::Hello { rosters, passes, cancels, facts: s.facts.clone(), person, pc_name, version: VERSION.into() }
}
pub fn hello_request(s: &State, to: &PeerId) -> PeerRequest {
    let (rosters, passes, cancels) = news_for(s, to);
    let (person, pc_name) = (s.meta.person.clone(), s.meta.pc_name.clone());
    PeerRequest::Hello { rosters, passes, cancels, facts: s.facts.clone(), person, pc_name, version: VERSION.into() }
}

/// One pair of tasks per PC that may give me power or is in a group with me.
pub async fn run(app: Arc<App>) -> Result<()> {
    let mut rev = app.sync_rev.subscribe();
    let mut links: HashMap<PeerId, CancellationToken> = HashMap::new();
    loop {
        let want = app.hub.read(|s| Ok(s.sharers())).await?;
        links.retain(|p, stop| {
            let keep = want.contains(p);
            if !keep {
                stop.cancel();
            }
            keep
        });
        for p in want {
            if links.contains_key(&p) {
                continue;
            }
            let stop = app.quit.child_token();
            links.insert(p.clone(), stop.clone());
            for watch in [false, true] {
                let (app2, p, stop) = (app.clone(), p.clone(), stop.clone());
                app.spawn("link", async move {
                    tokio::select! {
                        r = async { if watch { watch_link(&app2, &p).await } else { hello_link(&app2, &p).await } } => r,
                        _ = stop.cancelled() => {
                            app2.hub.with(move |s| {
                                if !s.known_peers().contains(&p) {
                                    if let Some(x) = s.peers.get_mut(&p) {
                                        (x.online, x.metrics, x.offer) = (false, None, Offer::default());
                                    }
                                }
                                Ok(())
                            }).await
                        }
                    }
                });
            }
        }
        rev.changed().await.map_err(|_| PsError::Internal("closing".into()))?;
    }
}

async fn hello_link(app: &Arc<App>, peer: &PeerId) -> Result<()> {
    let mut rev = app.sync_rev.subscribe();
    let mut failed = 0u32;
    let mut no_time = 0u32;
    loop {
        rev.mark_unchanged();
        let mut compared = true;
        let p = peer.clone();
        let req = app.hub.read(move |s| Ok(hello_request(s, &p))).await?;
        let asked = std::time::Instant::now();
        let r = timeout(Duration::from_secs(20), app.net()?.call(peer, req)).await;
        match r.unwrap_or_else(|_| Err(PsError::NotReachable("no answer".into()))) {
            Ok(PeerReply::Hello { rosters, passes, cancels, facts, person, pc_name, version }) => {
                failed = 0;
                if let Err(e) = take_trust(app, rosters, passes, cancels).await {
                    tracing::info!("news from a PC: {e}");
                }
                // The news may be that this PC was removed. Then this link ends.
                let p = peer.clone();
                if !app.hub.read(move |s| Ok(s.known_peers().contains(&p))).await? {
                    return Ok(());
                }
                take_facts(app, peer, facts, person, pc_name, version).await?;
                refused(app, peer, None).await?;
                compared = compare_clock(app, peer).await?;
                ask_addrs(app, peer).await?;
            }
            Ok(_) => tracing::info!("a PC gave a wrong answer"),
            Err(PsError::NotReachable(e)) => {
                failed += 1;
                if failed == 1 {
                    tracing::info!("a PC cannot be reached ({} s): {e}", asked.elapsed().as_secs());
                }
                if failed >= 2 && !app.net()?.connected(peer) {
                    offline(app, peer).await?;
                }
            }
            // It is there, but does not let me in (removed, pass cancelled, permission too old).
            Err(e) => {
                failed = 0;
                refused(app, peer, Some(e.to_string())).await?;
                compared = compare_clock(app, peer).await?;
            }
        }
        let p = peer.clone();
        let busy = app.hub.read(move |s| Ok(s.jobs.values().any(|j| j.live.busy && j.sharer.as_ref() == Some(&p)))).await?;
        no_time = if compared { 0 } else { no_time + 1 };
        let soon = (failed > 0 && (busy || failed < 3)) || (1..3).contains(&no_time);
        let pause = if soon { Duration::from_secs(5) } else { EVERY };
        // Not all PCs in the same second.
        let pause = pause + Duration::from_millis(rand::random::<u64>() % 2000);
        let _ = timeout(pause, rev.changed()).await;
        sleep(Duration::from_millis(100)).await;
    }
}
/// Permissions have times in them. If two PCs do not agree what time it is, they refuse each other
/// for reasons nobody would understand, so this is said clearly. False: no answer.
async fn compare_clock(app: &Arc<App>, peer: &PeerId) -> Result<bool> {
    let start = std::time::Instant::now();
    let r = timeout(Duration::from_secs(10), app.net()?.call(peer, PeerRequest::Time)).await;
    // No answer says nothing about the clock.
    let Ok(Ok(PeerReply::Time { now: theirs })) = r else { return Ok(false) };
    let half = (start.elapsed().as_secs() / 2) as i64;
    let p = peer.clone();
    app.hub.read(move |s| s.note_clock(&p, i64::try_from(theirs).unwrap_or(i64::MAX / 2) + half)).await?;
    Ok(true)
}
/// For a PC that says Hello. Never more than one comparison per PC at a time.
pub async fn compare_soon(app: &Arc<App>, peer: &PeerId) -> Result<()> {
    let p = peer.clone();
    let first = app.hub.read(move |s| Ok(s.peers.get_mut(&p).is_some_and(|x| !std::mem::replace(&mut x.comparing, true)))).await?;
    if first {
        let (app2, p) = (app.clone(), peer.clone());
        app.spawn("clock", async move {
            let r = compare_clock(&app2, &p).await;
            app2.hub
                .read(move |s| {
                    if let Some(x) = s.peers.get_mut(&p) {
                        x.comparing = false;
                    }
                    Ok(())
                })
                .await?;
            r.map(|_| ())
        });
    }
    Ok(())
}
/// Two members may know each other only from the list of the group. Who is connected to both
/// tells them where the other one is. The id is checked at every connection, so a wrong address
/// can only fail.
async fn ask_addrs(app: &Arc<App>, peer: &PeerId) -> Result<()> {
    let me = peer.clone();
    let lost: Vec<PeerId> = app.hub.read(move |s| Ok(s.sharers().into_iter().filter(|p| *p != me && !s.peers.get(p).is_some_and(|x| x.online)).collect())).await?;
    if lost.is_empty() {
        return Ok(());
    }
    let Ok(Ok(PeerReply::Addrs(list))) = timeout(Duration::from_secs(10), app.net()?.call(peer, PeerRequest::Addrs)).await else { return Ok(()) };
    let mut new = false;
    for (p, a) in list.into_iter().take(crate::sharer::MAX_ADDRS) {
        if a.len() > 4096 || !lost.contains(&p) || app.net()?.addr_of(&p).as_ref() == Some(&a) || app.net()?.remember(&p, a.clone()).is_err() {
            continue;
        }
        new |= app
            .hub
            .read(move |s| {
                let x = s.peers.entry(p.clone()).or_default();
                if x.rec.addr == a {
                    return Ok(false);
                }
                x.rec.addr = a;
                s.save_peer(&p).map(|()| true)
            })
            .await?;
    }
    if new {
        app.sync_rev.send_modify(|v| *v += 1);
    }
    Ok(())
}
async fn refused(app: &Arc<App>, peer: &PeerId, why: Option<String>) -> Result<()> {
    let p = peer.clone();
    app.hub
        .read(move |s| {
            let x = s.peers.entry(p).or_default();
            if x.refused != why {
                if let Some(w) = &why {
                    x.offer = Offer { why_not: Some(w.clone()), ..Default::default() };
                }
                x.refused = why;
                s.dirty = true;
            }
            Ok(())
        })
        .await
}
pub async fn offline(app: &Arc<App>, peer: &PeerId) -> Result<()> {
    let p = peer.clone();
    let why = Some(app.net()?.why_off(peer));
    app.hub
        .read(move |s| {
            let (now, steady) = (s.now(), s.steady());
            let x = s.peers.entry(p.clone()).or_default();
            s.dirty |= x.why_off != why;
            x.why_off = why;
            if x.online {
                (x.online, x.lost_since, x.metrics, x.offer, x.rec.last_seen) = (false, Some(steady), None, Offer::default(), Some(now));
                x.jobs.clear();
                // It may have started again and forgotten that jobs wait for it.
                (x.told, x.turn) = (None, None);
                s.dirty = true;
                s.save_peer(&p)?;
            }
            Ok(())
        })
        .await
}

impl Peer {
    /// True if a person would see a difference.
    fn take_link(&mut self, new: Option<ps_core::api::LinkView>) -> bool {
        let Some(new) = new else { return false };
        let other = self.link.is_none_or(|old| (old.relay, old.near) != (new.relay, new.near) || old.delay_ms.abs_diff(new.delay_ms) > 5 + old.delay_ms / 5);
        if other {
            self.link = Some(new);
        }
        other
    }
}
impl State {
    /// Is it worth a message every second to know what others offer?
    pub fn wants_offers(&self) -> bool {
        self.listening() || self.interest_until > self.steady() || self.jobs.values().any(|j| j.phase != Phase::Ended && !j.is_parent())
    }
    /// The other active members of all groups that `peer` is an active member of.
    pub fn members_with(&self, peer: &PeerId) -> BTreeSet<PeerId> {
        let groups = self.trust.groups().filter(|r| r.active(peer).is_some() && r.active(&self.me).is_some());
        groups.flat_map(|r| r.members.iter().filter(|m| m.removed.is_none() && m.peer != *peer && m.peer != self.me).map(|m| m.peer.clone())).collect()
    }
    fn note_clock(&mut self, peer: &PeerId, theirs: i64) -> Result<()> {
        let diff = Some(theirs - self.now() as i64).filter(|d| d.abs() > MAX_DIFF);
        let x = self.peers.entry(peer.clone()).or_default();
        let old = std::mem::replace(&mut x.clock_diff, diff);
        // Said once, and again only when it is a clearly different number.
        let same = match (old, diff) {
            (None, None) => true,
            (Some(a), Some(b)) => (a - b).abs() < 60,
            _ => false,
        };
        if same {
            return Ok(());
        }
        self.dirty = true;
        let name = self.pc_name(peer);
        let Some(d) = diff else { return self.log_app(Kind::Access, "Clocks agree again", &name, true) };
        let text = differ(&name, d);
        self.notice(&text, false);
        self.log_app(Kind::Problem, "Clocks differ", &text, false)
    }
    fn take_live(&mut self, peer: &PeerId, l: Live) -> bool {
        if l.jobs.len() > 1000 {
            return false;
        }
        let used: Vec<(JobId, Option<u64>, f32)> =
            l.jobs.iter().filter(|j| j.user == self.me).map(|j| (j.id.clone(), j.ram_used_mib, j.cpu_secs.unwrap_or(0.0))).collect();
        for (id, ram, cpu) in used {
            if let Some(j) = self.jobs.get_mut(&id).filter(|j| j.sharer.as_ref() == Some(peer)) {
                (j.live.ram_mib, j.cpu_secs) = (ram, cpu.max(j.cpu_secs));
            }
        }
        let waiting = self.jobs.values().any(|j| j.phase == Phase::Waiting);
        let mut jobs = l.jobs;
        for j in &mut jobs {
            (j.person, j.name) = (clean_name(&j.person, 100), clean_name(&j.name, 200));
        }
        let mut offer = l.offer;
        offer.why_not = offer.why_not.map(|w| clean_name(&w, 200));
        let x = self.peers.entry(peer.clone()).or_default();
        // The offer counts these now.
        x.placing.retain(|(id, _)| !jobs.iter().any(|j| j.id == *id));
        let better = x.offer != offer;
        self.dirty |= better || x.jobs != jobs || !x.online;
        (x.offer, x.jobs, x.metrics, x.online, x.lost_since) = (offer, jobs, Some(l.metrics), true, None);
        better && waiting
    }
}

async fn watch_link(app: &Arc<App>, peer: &PeerId) -> Result<()> {
    let mut rev = app.watch_rev.subscribe();
    loop {
        rev.mark_unchanged();
        if !app.hub.read(|s| Ok(s.wants_offers())).await? {
            let _ = timeout(Duration::from_secs(60), rev.changed()).await;
            continue;
        }
        let Ok(mut live) = app.net()?.watch(peer).await else {
            sleep(Duration::from_secs(5)).await;
            continue;
        };
        loop {
            match timeout(Duration::from_secs(10), live.recv()).await {
                Ok(Some(mut l)) => {
                    let (p, link) = (peer.clone(), app.net()?.link(peer));
                    l.metrics.delay_ms = link.map(|x| x.delay_ms);
                    let (go_on, wake) = app
                        .hub
                        .read(move |s| {
                            s.dirty |= s.peers.entry(p.clone()).or_default().take_link(link);
                            let wake = s.take_live(&p, l);
                            Ok((s.wants_offers(), wake))
                        })
                        .await?;
                    if wake {
                        app.jobs_wake.notify_one();
                    }
                    if !go_on {
                        break;
                    }
                }
                Ok(None) => {
                    sleep(Duration::from_secs(5)).await;
                    break;
                }
                Err(_) => {
                    if !app.net()?.connected(peer) {
                        offline(app, peer).await?;
                    }
                    if !app.hub.read(|s| Ok(s.wants_offers())).await? {
                        break;
                    }
                }
            }
        }
    }
}
