//! Everything this PC knows. Lives in the one owner thread (see `hub`); no I/O here except
//! the database and small local files.
pub use crate::records::*;
use crate::store::Store;
use ps_core::{
    api::*,
    audit::{self, Entry, Kind},
    peer::*,
    policy::{fits, AutoLimit, Reservations, Waiting},
    trust::*,
    types::*,
};
use serde::{de::DeserializeOwned, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    path::PathBuf,
    sync::Arc,
};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const DAY: u64 = 86_400;
/// So long a removed PC still gets the signed list that says so, and results may be fetched.
pub const KEEP_AFTER_REMOVAL: u64 = 7 * DAY;
/// A space that nobody used for so long is deleted.
const UNUSED_SPACE: u64 = 30 * DAY;
pub const TAIL: usize = 64 * 1024;
const KEEP_JOBS: usize = 100;

pub struct State {
    pub store: Store,
    pub dirty: bool,
    pub data: PathBuf,
    pub key: ed25519_dalek::SigningKey,
    pub me: PeerId,
    pub clock: crate::clock::Clock,
    pub meta: Meta,
    pub facts: PcFacts,
    pub trust: TrustBook,
    pub intents: Vec<Intent>,
    pub peers: BTreeMap<PeerId, Peer>,
    pub projects: BTreeMap<ProjectId, Project>,
    pub jobs: BTreeMap<JobId, Job>,
    pub shared: BTreeMap<JobId, Shared>,
    /// Programs that the space is starting at this moment: it cannot say yet how they are.
    pub starting: std::collections::HashSet<JobId>,
    pub spaces: BTreeMap<PeerId, SpaceRec>,
    pub conflicts: BTreeMap<String, Conflict>,
    pub reviews: BTreeMap<JobId, Vec<Review>>,
    pub invite: Option<(InviteView, InviteFor)>,
    pub pairs: BTreeMap<String, PairRec>,
    pub setup: SetupView,
    pub spaces_ready: bool,
    pub book: Reservations,
    /// Who said that jobs wait for this PC.
    pub waits: BTreeMap<PeerId, Wait>,
    pub auto: AutoLimit,
    /// The most all others together may use now, and why no new job may start.
    pub limit: Power,
    pub why_not: Option<String>,
    pub metrics: PcMetrics,
    pub hot: bool,
    pub restart_planned: bool,
    pub log_bad: bool,
    pub claude: ClaudeView,
    pub agents: Vec<AgentView>,
    pub clients: HashMap<u64, Client>,
    /// Watch streams of other PCs that are open now.
    pub watchers: u32,
    /// Somebody asked for the state recently: keep offers fresh until then.
    pub interest_until: Time,
    /// Somebody fetches finished results: our Ubuntu stays open for it, even when lending is off.
    pub results_until: Time,
    /// Direct use of this PC and by this PC: open, or just ended.
    pub direct: BTreeMap<JobId, crate::direct::Session>,
    last: (u64, String),
}

pub fn unix_now() -> Time {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}
pub fn new_id() -> String {
    hex::encode(rand::random::<[u8; 16]>())
}
/// Ids become folder names, so only our own form is taken.
pub fn good_id(s: &str) -> bool {
    s.len() == 32 && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
/// Names come from other PCs too: no control characters, no text direction tricks, short.
pub fn clean_name(s: &str, max: usize) -> String {
    let ok = |c: &char| !c.is_control() && !matches!(*c as u32, 0x200B..=0x200F | 0x2028..=0x202E | 0x2060..=0x206F | 0xFEFF);
    s.chars().filter(ok).take(max).collect::<String>().trim().to_string()
}
pub fn sub(a: &Power, b: &Power) -> Power {
    Power {
        threads: a.threads.saturating_sub(b.threads),
        ram_mib: a.ram_mib.saturating_sub(b.ram_mib),
        vram_mib: a.vram_mib.saturating_sub(b.vram_mib),
        disk_mib: a.disk_mib.saturating_sub(b.disk_mib),
    }
}
pub fn plus(a: &Power, b: &Power) -> Power {
    Power {
        threads: a.threads.saturating_add(b.threads),
        ram_mib: a.ram_mib.saturating_add(b.ram_mib),
        vram_mib: a.vram_mib.saturating_add(b.vram_mib),
        disk_mib: a.disk_mib.saturating_add(b.disk_mib),
    }
}
/// Somebody who did not say again that jobs wait is forgotten after this time.
const WAIT_SECS: u64 = 15;
/// The answer of a PC that does not lend at all.
pub const NOT_LENDING: &str = "This PC is not sharing";
/// Room is not kept longer than this for somebody who could take it and does not.
const TAKE_SECS: u64 = 20;
/// What another PC said about its waiting jobs. All times are steady times.
pub struct Wait {
    what: Waiting,
    seen: Time,
    /// Since when its next job has room here, and what it used then.
    could: Option<(Time, Power)>,
}
impl Wait {
    fn new(what: Waiting, now: Time) -> Wait {
        Wait { what, seen: now, could: None }
    }
    fn alive(&self, now: Time) -> bool {
        self.seen + WAIT_SECS >= now
    }
    /// Does it keep others waiting? Not when it leaves its own place empty.
    fn counts(&self, now: Time) -> bool {
        self.alive(now) && self.could.is_none_or(|(t, _)| t + TAKE_SECS >= now)
    }
    fn has_room(&mut self, room: bool, used: Power, now: Time) {
        self.could = room.then(|| self.could.filter(|(_, u)| *u == used).unwrap_or((now, used)));
    }
}
/// Spaces have no graphics card yet (`[gpu] enabled=false` in the settings of the distribution), so
/// no graphics memory is lent and no job may ask for it. The numbers about the card stay visible.
/// When spaces get the card, change only this.
const GPU_IN_SPACES: bool = false;
pub const NO_GPU: &str = "Graphics cards of other PCs cannot be used yet";
/// The part of this graphics memory that can be lent.
pub fn lendable_vram(mib: u64) -> u64 {
    if GPU_IN_SPACES {
        mib
    } else {
        0
    }
}
pub fn least(a: &Power, b: &Power) -> Power {
    Power {
        threads: a.threads.min(b.threads),
        ram_mib: a.ram_mib.min(b.ram_mib),
        vram_mib: a.vram_mib.min(b.vram_mib),
        disk_mib: a.disk_mib.min(b.disk_mib),
    }
}

fn load<K: Ord, T: DeserializeOwned>(s: &Store, kind: &str, key: impl Fn(String) -> K) -> Result<BTreeMap<K, T>> {
    Ok(s.all::<T>(kind)?.into_iter().map(|(k, v)| (key(k), v)).collect())
}

impl State {
    pub fn load(store: Store, data: PathBuf, key: ed25519_dalek::SigningKey, facts: PcFacts, offset: i64) -> Result<Self> {
        let me = peer_id(&key);
        let clock = crate::clock::Clock::new(offset);
        let now = clock.wall();
        let mut meta: Meta = match store.get("meta", "main")? {
            Some(m) => m,
            None => {
                let name = |n: Option<String>, d: &str| clean_name(&n.unwrap_or_else(|| d.into()), 40);
                Meta { person: name(ps_core::pc::user_name(), "Me"), pc_name: name(ps_core::pc::pc_name(), "My PC"), first_run: now, ..Default::default() }
            }
        };
        meta.clock_max = meta.clock_max.max(now);
        meta.policy.max.vram_mib = lendable_vram(meta.policy.max.vram_mib);
        let trust: TrustBook = store.get("trust", "book")?.unwrap_or_default();
        let peers = load(&store, "peer", PeerId)?.into_iter().map(|(k, rec)| (k, Peer { rec, ..Default::default() })).collect();
        let last = match (store.audit_last()?, &meta.audit_base) {
            (Some(e), _) => (e.seq, e.hash),
            (None, Some((s, h))) => (*s, h.clone()),
            (None, None) => (0, String::new()),
        };
        let mut s = Self {
            dirty: true,
            data,
            key,
            me,
            clock,
            facts,
            trust,
            intents: store.get("trust", "intents")?.unwrap_or_default(),
            peers,
            projects: load(&store, "project", ProjectId)?,
            jobs: load(&store, "job", JobId)?,
            shared: load(&store, "shared", JobId)?,
            starting: Default::default(),
            spaces: load(&store, "space", PeerId)?,
            conflicts: load(&store, "conflict", |s| s)?,
            reviews: load(&store, "review", JobId)?,
            invite: None,
            pairs: BTreeMap::new(),
            direct: BTreeMap::new(),
            setup: SetupView::Unknown,
            spaces_ready: false,
            book: Reservations::new(),
            auto: AutoLimit::new(),
            limit: Power::default(),
            why_not: Some("Getting ready".into()),
            metrics: PcMetrics::default(),
            hot: false,
            restart_planned: false,
            log_bad: false,
            claude: ClaudeView::default(),
            agents: vec![],
            clients: HashMap::new(),
            watchers: 0,
            interest_until: 0,
            results_until: 0,
            waits: Default::default(),
            last,
            meta,
            store,
        };
        s.save_meta()?;
        s.after_restart()?;
        Ok(s)
    }

    /// Nothing that was promised or finished before a crash may get lost or stay booked.
    fn after_restart(&mut self) -> Result<()> {
        let (now, steady) = (self.now(), self.steady());
        // Reservations without a started program end. Running ones are booked again.
        let gone: Vec<JobId> = self.shared.iter().filter(|(_, s)| !s.running).map(|(k, _)| k.clone()).collect();
        for id in gone {
            self.shared.remove(&id);
            self.store.del("shared", &id.0)?;
        }
        let all = Power { threads: u32::MAX, ram_mib: u64::MAX, vram_mib: u64::MAX, disk_mib: u64::MAX };
        for (id, s) in self.shared.iter().filter(|(_, s)| !s.state.ended()) {
            self.book.reserve(id, &s.user, s.giver.as_ref(), &s.spec.need, &all, None, steady)?;
            self.book.confirm(id, steady)?;
        }
        let ids: Vec<JobId> = self.jobs.keys().cloned().collect();
        for id in ids {
            let Some(j) = self.jobs.get_mut(&id) else { continue };
            if j.is_parent() || j.phase == Phase::Ended {
                continue;
            }
            // The program that waited for it is gone.
            j.stop |= j.with_client;
            match j.phase {
                Phase::Placing => {
                    j.phase = Phase::Waiting;
                    j.state = JobState::Waiting { reason: "The app was restarted".into() };
                }
                Phase::Running | Phase::Returning => j.live.reconnecting = true,
                _ => {}
            }
            if j.stop && j.phase == Phase::Waiting {
                j.phase = Phase::Ended;
                j.ended = Some(now);
                j.state = JobState::Stopped { message: "Stopped before it started".into() };
            }
            self.save_job(&id)?;
        }
        Ok(())
    }

    /// The last thing before the program ends.
    pub fn close(&mut self) {
        let _ = self.save_meta();
    }
    pub fn now(&self) -> Time {
        self.clock.wall()
    }
    /// For everything that lasts a while in this run: not moved by changes of the clock.
    pub fn steady(&self) -> Time {
        self.clock.steady()
    }
    /// For checks of permissions and passes.
    pub fn access_now(&self) -> Time {
        self.clock.access()
    }
    /// Notices a changed clock. True: all PCs should hear from us now.
    pub fn check_clock(&mut self) -> Result<bool> {
        let Some(by) = self.clock.check().filter(|by| by.abs() > 60) else { return Ok(false) };
        let what = format!("The clock of this PC was moved {} by {}", if by > 0 { "forward" } else { "back" }, crate::clock::length(by));
        tracing::warn!("{what}");
        self.log_app(Kind::Problem, "Clock changed", &what, true)?;
        self.notice(&what, true);
        // Every comparison with other PCs is old now.
        self.peers.values_mut().for_each(|p| p.clock_diff = None);
        self.meta.clock_max = self.meta.clock_max.max(self.now());
        self.dirty = true;
        self.renew()?;
        Ok(true)
    }

    // ---- saving
    pub fn save_meta(&self) -> Result<()> {
        self.store.put("meta", "main", &self.meta)
    }
    pub fn save_trust(&self) -> Result<()> {
        self.store.unit(|s| {
            s.put("trust", "book", &self.trust)?;
            s.put("trust", "intents", &self.intents)
        })
    }
    pub fn save_job(&self, id: &JobId) -> Result<()> {
        self.jobs.get(id).map_or(Ok(()), |j| self.store.put("job", &id.0, j))
    }
    pub fn save_shared(&self, id: &JobId) -> Result<()> {
        self.shared.get(id).map_or(Ok(()), |j| self.store.put("shared", &id.0, j))
    }
    pub fn save_project(&self, id: &ProjectId) -> Result<()> {
        self.projects.get(id).map_or(Ok(()), |p| self.store.put("project", &id.0, p))
    }
    pub fn save_peer(&self, id: &PeerId) -> Result<()> {
        self.peers.get(id).map_or(Ok(()), |p| self.store.put("peer", &id.0, &p.rec))
    }
    pub fn save_space(&self, id: &PeerId) -> Result<()> {
        match self.spaces.get(id) {
            Some(r) => self.store.put("space", &id.0, r),
            None => self.store.del("space", &id.0),
        }
    }

    // ---- names
    pub fn passes(&self) -> Vec<Pass> {
        self.trust.pass_list().into_iter().map(|(p, _)| p.clone()).collect()
    }
    fn member(&self, peer: &PeerId) -> Option<&Member> {
        self.trust.groups().find_map(|r| r.members.iter().find(|m| m.peer == *peer))
    }
    pub fn person_of(&self, peer: &PeerId) -> String {
        if *peer == self.me {
            return self.meta.person.clone();
        }
        if let Some(m) = self.member(peer) {
            return clean_name(&m.person, 40);
        }
        if let Some((p, _)) = self.trust.pass_list().into_iter().find(|(p, _)| p.guest == *peer) {
            return clean_name(&p.guest_name, 40);
        }
        match self.peers.get(peer) {
            Some(p) if !p.rec.person.is_empty() => p.rec.person.clone(),
            _ => "Unknown person".into(),
        }
    }
    pub fn pc_name(&self, peer: &PeerId) -> String {
        if *peer == self.me {
            return self.meta.pc_name.clone();
        }
        if let Some(p) = self.peers.get(peer).filter(|p| !p.rec.pc_name.is_empty()) {
            return p.rec.pc_name.clone();
        }
        if let Some(m) = self.member(peer) {
            return clean_name(&m.pc_name, 40);
        }
        format!("PC {}", peer.0.get(..6).unwrap_or("?"))
    }

    // ---- who may do what
    /// The only entry check. Every request of another PC passes here, also on open streams.
    pub fn gate(&self, caller: &PeerId, need: Need) -> Result<Access> {
        let a = self.trust.access(&self.me, caller, self.access_now())?;
        let off = |why: &str| Err(PsError::NotReady(why.into()));
        if need == Need::Info {
            return Ok(a);
        }
        if !self.meta.lend {
            return off(NOT_LENDING);
        }
        if self.meta.paused && (need == Need::NewWork || !self.meta.pause_finish) {
            return off("Sharing is paused");
        }
        if need == Need::NewWork {
            if let Some(why) = &self.why_not {
                return off(why);
            }
        }
        Ok(a)
    }
    /// True if the caller was put out of every group, not only waiting for a fresh permission.
    pub fn is_out(&self, peer: &PeerId) -> bool {
        !self.is_member(peer) && self.trust.access(&self.me, peer, self.access_now()).is_err()
    }
    /// Is there something to wipe or delete in the spaces? Then they are opened even if sharing is off.
    pub fn space_work(&self) -> bool {
        self.spaces.iter().any(|(p, r)| (r.removed.is_some() && !r.secrets_wiped) || self.forget_due(p).is_some())
    }
    /// Why the space of this person must be deleted now, if it must. Who was removed, or whose pass
    /// was cancelled, loses it at once. Time alone (which a wrong clock can fake) deletes later.
    pub fn forget_due(&self, peer: &PeerId) -> Option<&'static str> {
        let (r, now) = (self.spaces.get(peer)?, self.now());
        let busy = self.shared.values().any(|s| s.user == *peer && !s.state.ended());
        let sure = self.clock.may_delete();
        match r.removed.filter(|_| self.is_out(peer)) {
            Some(at) if self.pass_ran_out(peer) => (sure && now >= at + DAY).then_some("The guest pass ended a day ago"),
            Some(_) => Some("This PC has no access any more"),
            None => (sure && !busy && now >= r.last_use + UNUSED_SPACE).then_some("Not used for 30 days"),
        }
    }
    /// The pass ended by its date; nobody took it back.
    fn pass_ran_out(&self, peer: &PeerId) -> bool {
        self.trust.pass_list().iter().any(|(p, off)| p.guest == *peer && p.sharer == self.me && !off)
    }
    pub fn is_member(&self, peer: &PeerId) -> bool {
        self.trust.groups().any(|r| r.active(peer).is_some())
    }
    /// A PC of the same person.
    pub fn my_own(&self, peer: &PeerId) -> bool {
        self.trust.groups().any(|r| r.personal && r.active(peer).is_some())
    }
    /// Files and AI sign-ins may go there.
    pub fn agreed(&self, peer: &PeerId) -> bool {
        self.my_own(peer) || self.meta.agreed.contains(peer)
    }
    /// All PCs this one may talk to.
    pub fn known_peers(&self) -> Vec<PeerId> {
        let now = self.access_now();
        let mut v = vec![];
        for r in self.trust.groups().filter(|r| r.active(&self.me).is_some()) {
            v.extend(r.members.iter().filter(|m| m.removed.is_none()).map(|m| m.peer.clone()));
        }
        for p in self.trust.pass_list().into_iter().filter(|(p, off)| p.expires > now && !off).map(|(p, _)| p) {
            if p.guest == self.me {
                v.push(p.sharer.clone());
            } else if p.sharer == self.me {
                v.push(p.guest.clone());
            }
        }
        v.sort();
        v.dedup();
        v.retain(|p| *p != self.me);
        v
    }
    /// PCs that may call this one: all known ones, and for 7 days also where one of the two was
    /// removed. Those get no access, only the signed list that says so, or that they are back.
    pub fn callers(&self) -> Vec<PeerId> {
        let now = self.now();
        let lately = |m: &Member| m.removed.is_none_or(|t| t + KEEP_AFTER_REMOVAL > now);
        let mut v = self.known_peers();
        for r in self.trust.groups().filter(|r| r.members.iter().any(|m| m.peer == self.me && lately(m))) {
            v.extend(r.members.iter().filter(|m| m.peer != self.me && lately(m)).map(|m| m.peer.clone()));
        }
        v.sort();
        v.dedup();
        v
    }
    /// Was in a group with me and was removed from it not long ago.
    pub fn removed_lately(&self, peer: &PeerId) -> bool {
        !self.is_member(peer) && self.callers().contains(peer) && !self.known_peers().contains(peer)
    }
    /// PCs that may give me power.
    pub fn sharers(&self) -> Vec<PeerId> {
        let now = self.access_now();
        let mine: Vec<PeerId> = self.passes().into_iter().filter(|p| p.guest == self.me && p.expires > now).map(|p| p.sharer).collect();
        self.known_peers().into_iter().filter(|p| self.is_member(p) || mine.contains(p)).collect()
    }

    // ---- lending
    pub fn offer_for(&self, user: &PeerId) -> Offer {
        let gate = self.gate(user, Need::NewWork);
        let no = |why: String| Offer { sharing: false, why_not: Some(why), ..Default::default() };
        let access = match gate {
            Ok(a) => a,
            Err(PsError::NotReady(w) | PsError::NotAllowed(w)) => return no(w),
            Err(e) => return no(e.to_string()),
        };
        if !self.spaces_ready {
            return no("This PC is getting ready".into());
        }
        let mut limit = self.limit;
        let mut free = self.room_for(user, &access);
        if let Access::Guest { pass, .. } = &access {
            limit = least(&limit, &pass.limit);
            free = least(&free, &sub(&pass.limit, &self.book.used_by_guest(&pass.giver, user)));
        }
        (limit.vram_mib, free.vram_mib) = (lendable_vram(limit.vram_mib), lendable_vram(free.vram_mib));
        let why_not = self.restart_planned.then(|| format!("{} wants to restart this PC soon", ps_core::pc::SYSTEM));
        Offer { sharing: true, why_not, limit, free, internet: self.internet_for(user) }
    }
    /// In whose part the jobs of `user` count.
    fn part_of(user: &PeerId, access: &Access) -> PeerId {
        match access {
            Access::Guest { pass, .. } => pass.giver.clone(),
            Access::Member { .. } => user.clone(),
        }
    }
    /// Who waits for this PC now and may use it.
    fn waiting(&self) -> Vec<Waiting> {
        let now = self.steady();
        let may = |p: &PeerId, w: &Wait| match self.gate(p, Need::NewWork) {
            Ok(Access::Member { .. }) => true,
            // Not for a guest whose pass has nothing left: nobody else can give that back.
            Ok(Access::Guest { pass, .. }) => fits(&w.what.next, &sub(&pass.limit, &self.book.used_by_guest(&pass.giver, p))),
            Err(_) => false,
        };
        self.waits.iter().filter(|(p, w)| w.counts(now) && may(p, w)).map(|(_, w)| w.what.clone()).collect()
    }
    /// What `user` may start here now, fairly divided between all who use this PC or wait for it.
    pub fn room_for(&self, user: &PeerId, access: &Access) -> Power {
        self.book.room(&Self::part_of(user, access), &self.meta.policy, &self.limit, &self.waiting())
    }
    /// Another PC says what waits there. The answer: why it still waits, if others are the reason.
    pub fn note_waiting(&mut self, user: &PeerId, access: &Access, next: Option<Power>, threads: u32) -> Option<String> {
        let now = self.steady();
        self.waits.retain(|_, w| w.alive(now));
        let Some(next) = next else {
            self.waits.remove(user);
            return None;
        };
        let me = Self::part_of(user, access);
        let old = self.waits.remove(user);
        let since = old.as_ref().map_or(now, |w| w.what.since);
        let mut wait = Wait::new(Waiting { user: user.clone(), part_of: me.clone(), next, threads, since }, now);
        wait.could = old.and_then(|w| w.could);
        self.waits.insert(user.clone(), wait);
        let offer = self.offer_for(user);
        let (room, used) = (offer.why_not.is_none() && fits(&next, &offer.free), self.book.used_by(&me));
        if let Some(w) = self.waits.get_mut(user) {
            w.has_room(room, used, now);
        }
        let waiting = self.waiting();
        let before = self.book.before(&me, &self.meta.policy, &self.limit, &waiting);
        match before.as_slice() {
            [] if self.book.used() == self.book.used_by(&me) => None,
            [] => Some("others use it now, you get the next free place".into()),
            [one] => Some(format!("{} has the next free place, then you", self.person_of(&one.user))),
            more => Some(format!("{} people are before you", more.len())),
        }
    }
    pub fn internet_for(&self, user: &PeerId) -> bool {
        self.meta.policy.internet && !self.meta.policy.no_internet.contains(user)
    }
    /// Jobs here as `viewer` may see them: work of others has no name.
    pub fn shared_view(&self, viewer: &PeerId) -> Vec<SharedJob> {
        self.shared
            .values()
            .filter(|s| !s.state.ended())
            .map(|s| {
                let own = s.user == *viewer;
                let mut person = self.person_of(&s.user);
                if let Some(g) = &s.giver {
                    person = format!("{person} (pass from {})", self.person_of(g));
                }
                SharedJob {
                    id: if own || *viewer == self.me { s.spec.id.clone() } else { hidden_id(&s.spec.id) },
                    user: s.user.clone(),
                    person,
                    name: if own { s.spec.name.clone() } else { String::new() },
                    kind: s.spec.kind,
                    power: s.spec.need,
                    state: s.state.clone(),
                    started: s.started,
                    ram_used_mib: s.ram_mib.filter(|_| own),
                    cpu_secs: own.then_some(s.cpu_secs),
                }
            })
            .collect()
    }
    /// Two jobs of one project at the same time get two folders, and a folder with results that
    /// were not fetched yet is never written over.
    pub fn free_slot(&self, user: &PeerId, project: &ProjectId) -> ProjectId {
        let taken = |slot: &ProjectId| self.shared.values().any(|s| s.user == *user && !s.released && s.slot.as_ref() == Some(slot));
        (0u32..).map(|n| slot_id(project, n)).find(|s| !taken(s)).unwrap_or_else(|| project.clone())
    }
    /// Checks everyone who has a space or a running job. Called after every change of trust or
    /// sharing, and every 30 s.
    pub fn enforce(&mut self) -> Result<Vec<Action>> {
        let now = self.now();
        let mut out = vec![];
        // Who left and comes back is asked about again.
        let known = self.sharers();
        if self.meta.agreed.iter().any(|p| !known.contains(p)) {
            self.meta.agreed.retain(|p| known.contains(p));
            self.save_meta()?;
        }
        self.direct_enforce()?;
        let mut stopped = vec![];
        for (id, s) in self.shared.iter().filter(|(_, s)| !s.state.ended()) {
            let why = match self.gate(&s.user, Need::Power) {
                Ok(_) => continue,
                Err(PsError::NotReady(w)) => w,
                Err(_) if self.is_out(&s.user) => "Access to this PC was removed".into(),
                Err(_) => "The permission ran out. A group owner must be online once a day".into(),
            };
            stopped.push((id.clone(), why));
        }
        for (id, why) in stopped {
            if let Some(user) = self.end_shared(&id, JobState::Stopped { message: why })? {
                out.push(Action::StopJob { user, job: id });
            }
        }
        let people: Vec<PeerId> = self.spaces.keys().cloned().collect();
        for p in people {
            let (is_out, ran_out, due) = (self.is_out(&p), self.pass_ran_out(&p), self.forget_due(&p).is_some());
            let Some(r) = self.spaces.get_mut(&p) else { continue };
            match (is_out, r.removed) {
                (true, None) => {
                    (r.removed, r.secrets_wiped) = (Some(now), false);
                    let who = r.person.clone();
                    out.push(Action::Disconnect(p.clone()));
                    out.push(if ran_out { Action::WipeSecrets(p.clone()) } else { Action::Forget(p.clone()) });
                    self.save_space(&p)?;
                    let what = if ran_out { "Sign-ins are wiped now, the private space after a day" } else { "The private space is deleted now" };
                    self.log(Kind::Access, &who, Some(&p), "Access ended", what, true, None)?;
                }
                _ if due => out.push(Action::Forget(p.clone())),
                (true, Some(_)) if !r.secrets_wiped => out.push(Action::WipeSecrets(p.clone())),
                (false, Some(_)) => {
                    r.removed = None;
                    self.save_space(&p)?;
                }
                _ => {}
            }
        }
        Ok(out)
    }
    /// Counts one ended job of this PC there (`gave` = false), or of that PC here.
    pub fn count_use(&mut self, peer: &PeerId, gave: bool, state: &JobState, secs: f32) -> Result<()> {
        if *peer == self.me {
            return Ok(());
        }
        let (day, name) = (self.now() / DAY, self.pc_name(peer));
        let uses = &mut self.meta.uses;
        uses.retain(|u| u.day + 14 > day);
        let i = uses.iter().position(|u| u.day == day && u.gave == gave && u.peer == *peer).unwrap_or_else(|| {
            uses.push(Use { day, peer: peer.clone(), gave, name: String::new(), done: 0, failed: 0, secs: 0.0 });
            uses.len() - 1
        });
        let u = &mut uses[i];
        u.name = name;
        u.secs += secs;
        match state {
            JobState::Done { exit_code: 0 } => u.done += 1,
            // Somebody pressed Stop: neither good nor bad.
            JobState::Stopped { .. } => {}
            _ => u.failed += 1,
        }
        self.save_meta()
    }
    /// Ends a job of someone else in the books: the power is free again. Returns its user if it
    /// was still open.
    pub fn end_shared(&mut self, id: &JobId, state: JobState) -> Result<Option<PeerId>> {
        self.book.release(id);
        let now = self.now();
        let Some(s) = self.shared.get_mut(id) else { return Ok(None) };
        if s.state.ended() {
            return Ok(None);
        }
        self.dirty = true;
        let user = s.user.clone();
        if !s.running {
            self.shared.remove(id);
            self.store.del("shared", &id.0)?;
            return Ok(Some(user));
        }
        let (what, ok, detail) = match &state {
            JobState::Done { exit_code } => ("Job finished", *exit_code == 0, format!("Exit code {exit_code}")),
            JobState::Failed { exit_code: Some(c), .. } => ("Job finished", false, format!("Exit code {c}")),
            JobState::Failed { .. } => ("Job failed", false, String::new()),
            JobState::Stopped { message } => ("Job stopped", true, message.clone()),
            _ => ("Job ended", true, String::new()),
        };
        let secs = s.cpu_secs;
        s.state = state.clone();
        s.ended = Some(now);
        s.ram_mib = None;
        self.save_shared(id)?;
        self.count_use(&user, true, &state, secs)?;
        if let Some(r) = self.spaces.get_mut(&user) {
            r.last_use = now;
            self.save_space(&user)?;
        }
        let who = self.person_of(&user);
        self.log(Kind::Job, &who, Some(&user), what, &detail, ok, Some(id))?;
        Ok(Some(user))
    }

    // ---- log
    /// Never put secrets, file contents, output or what was said to an AI in here. Commands of jobs do not
    /// belong here either. The one exception is direct use: there the owner wants to see every command.
    #[allow(clippy::too_many_arguments)]
    pub fn log(&mut self, kind: Kind, who: &str, who_peer: Option<&PeerId>, what: &str, detail: &str, ok: bool, job: Option<&JobId>) -> Result<()> {
        let ram = (self.metrics.ram_used_mib * 100).checked_div(self.facts.ram_mib).unwrap_or(0).min(100) as u8;
        let e = Entry {
            seq: self.last.0 + 1,
            at: self.now(),
            kind,
            who: who.into(),
            who_peer: who_peer.cloned(),
            pc: self.me.clone(),
            what: what.into(),
            detail: clean_name(detail, 300),
            ok,
            job: job.cloned(),
            cpu_pct: self.metrics.cpu_pct.clamp(0.0, 100.0) as u8,
            ram_pct: ram,
            app_version: VERSION.into(),
            prev: String::new(),
            hash: String::new(),
        };
        let e = audit::seal(&self.last.1, e);
        self.store.audit_add(&e)?;
        self.last = (e.seq, e.hash);
        Ok(())
    }
    pub fn log_me(&mut self, kind: Kind, what: &str, detail: &str, ok: bool, job: Option<&JobId>) -> Result<()> {
        let (who, me) = (self.meta.person.clone(), self.me.clone());
        self.log(kind, &who, Some(&me), what, detail, ok, job)
    }
    pub fn log_app(&mut self, kind: Kind, what: &str, detail: &str, ok: bool) -> Result<()> {
        self.log(kind, "App", None, what, detail, ok, None)
    }
    pub fn check_log(&mut self) -> Result<AuditCheck> {
        let mut prev = self.meta.audit_base.clone().unwrap_or((0, String::new()));
        let (mut n, mut bad) = (0u64, None);
        self.store.audit_walk(|e| {
            let good = e.seq == prev.0 + 1 && e.prev == prev.1 && audit::check(std::iter::once(e)).ok;
            n += 1;
            if !good {
                bad = Some(e.seq);
            }
            prev = (e.seq, e.hash.clone());
            good
        })?;
        // The end of the log cut off is a change too.
        if bad.is_none() && prev != self.last {
            bad = Some(prev.0 + 1);
        }
        self.log_bad = bad.is_some();
        Ok(AuditCheck { ok: bad.is_none(), entries: n, first_bad: bad })
    }
    /// Old entries go; the last one removed is kept as the sealed start.
    pub fn prune_log(&mut self) -> Result<()> {
        let days = u64::from(self.meta.settings.audit_days.clamp(1, 3650));
        let Some(e) = self.store.audit_old(self.now().saturating_sub(days * DAY))? else { return Ok(()) };
        self.meta.audit_base = Some((e.seq, e.hash.clone()));
        self.store.unit(|s| {
            s.put("meta", "main", &self.meta)?;
            s.audit_cut(e.seq)
        })
    }
    /// Jobs whose old file versions must not go because of their size: work that is still open or
    /// waits for a review, and the last job of every project that changed files. If a bad PC
    /// deleted or changed a big project, all of it can still be brought back.
    pub fn keep_versions(&self) -> BTreeSet<JobId> {
        let mut last: BTreeMap<&ProjectId, (Time, &JobId)> = BTreeMap::new();
        let mut keep: BTreeSet<JobId> = self.reviews.keys().cloned().collect();
        keep.extend(self.conflicts.values().map(|c| c.job.clone()));
        for (id, j) in &self.jobs {
            if j.phase != Phase::Ended || j.lost {
                keep.insert(id.clone());
            }
            // The parts of one render count as one job.
            let whole = j.parent.as_ref().unwrap_or(id);
            if let Some(p) = j.spec.project.as_ref().filter(|_| j.changed > 0) {
                let x = (j.ended.unwrap_or(Time::MAX), whole);
                let old = last.entry(p).or_insert(x);
                *old = x.max(*old);
            }
        }
        let last: BTreeSet<&JobId> = last.into_values().map(|x| x.1).collect();
        keep.extend(self.jobs.iter().filter(|(id, j)| last.contains(j.parent.as_ref().unwrap_or(id))).map(|(id, _)| id.clone()));
        keep
    }
    /// These files were answered: they wait no longer. One save and one line in the log.
    pub fn reviewed(&mut self, job: &JobId, done: Vec<(JobId, String)>, accept: bool) -> Result<()> {
        let mut by_job: BTreeMap<JobId, HashSet<String>> = BTreeMap::new();
        let n = done.len();
        for (id, path) in done {
            by_job.entry(id).or_default().insert(path);
        }
        let left: Vec<(JobId, Vec<Review>)> = by_job
            .iter()
            .map(|(id, paths)| (id.clone(), self.reviews.get(id).into_iter().flatten().filter(|r| !paths.contains(&r.path)).cloned().collect()))
            .collect();
        self.store.unit(|s| {
            for (id, left) in &left {
                if left.is_empty() { s.del("review", &id.0)? } else { s.put("review", &id.0, left)? }
                let answered = |c: &FileChange| c.needs_review && by_job.get(id).is_some_and(|p| p.contains(&c.path));
                let mut changes: Vec<FileChange> = s.get("changes", &id.0)?.unwrap_or_default();
                // What was left out did not change anything.
                changes.retain(|c| accept || !answered(c));
                for c in &mut changes {
                    c.needs_review = c.needs_review && !answered(c);
                }
                s.put("changes", &id.0, &changes)?;
            }
            Ok(())
        })?;
        for (id, left) in left {
            if left.is_empty() { self.reviews.remove(&id) } else { self.reviews.insert(id, left) };
        }
        let what = if accept { "Reviewed files taken" } else { "Reviewed files left out" };
        self.log_me(Kind::File, what, &format!("{n} files"), true, Some(job))
    }
    pub fn prune_jobs(&mut self) -> Result<()> {
        let now = self.now();
        let mut done: Vec<(Time, JobId)> =
            self.jobs.iter().filter(|(_, j)| j.phase == Phase::Ended && !j.lost).map(|(k, j)| (j.ended.unwrap_or(0), k.clone())).collect();
        done.sort_by(|a, b| b.cmp(a));
        let keep = self.keep_versions();
        for (_, id) in done.into_iter().skip(KEEP_JOBS).filter(|(at, id)| at + DAY < now && !keep.contains(id)) {
            self.jobs.remove(&id);
            self.reviews.remove(&id);
            self.store.unit(|s| {
                s.del("job", &id.0)?;
                s.del("changes", &id.0)?;
                s.del("review", &id.0)?;
                s.del_blob(&base_key(&id))
            })?;
            crate::output::delete(&self.data, &id);
        }
        // Results nobody fetched are kept for 7 days.
        let keep = |s: &Shared| if s.released { 3600 } else { KEEP_AFTER_REMOVAL };
        let old: Vec<JobId> =
            self.shared.iter().filter(|(_, s)| s.state.ended() && s.ended.unwrap_or(0) + keep(s) < now).map(|(k, _)| k.clone()).collect();
        for id in old {
            self.shared.remove(&id);
            self.store.del("shared", &id.0)?;
        }
        Ok(())
    }

    // ---- clients of the pipe
    pub fn listening(&self) -> bool {
        self.clients.values().any(|c| c.subscribed)
    }
    pub fn send_all(&self, event: &str, data: &impl Serialize) {
        if !self.listening() {
            return;
        }
        if let Ok(s) = serde_json::to_string(&serde_json::json!({ "event": event, "data": data })) {
            let s: Arc<str> = s.into();
            self.clients.values().filter(|c| c.subscribed).for_each(|c| c.push(s.clone()));
        }
    }
    pub fn notice(&self, text: &str, good: bool) {
        self.send_all("notice", &Notice { text: text.into(), good, at: self.now() });
    }
    /// Adds text of a job. False: a window is slow, please wait before sending more.
    pub fn output(&mut self, id: &JobId, text: String, err: bool) -> bool {
        if text.is_empty() {
            return true;
        }
        if let Some(j) = self.jobs.get_mut(id) {
            j.live.tail.push_str(&text);
            if j.live.tail.len() > 2 * TAIL {
                j.live.tail = last_text(&j.live.tail, TAIL).to_string();
            }
        }
        self.direct_output(id, &text);
        self.send_all("output", &OutputEvent { job: id.clone(), data: text, err });
        !self.clients.values().any(|c| c.subscribed && c.slow())
    }
    pub fn drop_slow(&self) {
        self.clients.values().filter(|c| c.subscribed && c.slow()).for_each(|c| c.kill.cancel());
    }
    pub fn output_text(&self, id: &JobId) -> Result<String> {
        if let Some(t) = self.direct_text(id) {
            return Ok(t);
        }
        let j = self.jobs.get(id).ok_or_else(|| PsError::NotFound("This job does not exist".into()))?;
        if !j.live.tail.is_empty() {
            return Ok(last_text(&j.live.tail, TAIL).to_string());
        }
        Ok(crate::output::tail(&self.data, id, TAIL))
    }
}

/// Database key of the file list that was sent for a job.
pub fn base_key(job: &JobId) -> String {
    format!("base/{}", job.0)
}
/// Part `n` of a project folder on a sharer. 0 is the project itself.
pub fn slot_id(project: &ProjectId, n: u32) -> ProjectId {
    if n == 0 {
        return project.clone();
    }
    ProjectId(short_hash(&format!("slot/{n}/{}", project.0)))
}
/// Others see that there is a job, not which one.
fn hidden_id(id: &JobId) -> JobId {
    JobId(short_hash(&format!("hidden/{}", id.0)))
}
pub fn short_hash(s: &str) -> String {
    hex::encode(&blake3::hash(s.as_bytes()).as_bytes()[..16])
}
pub fn last_text(s: &str, max: usize) -> &str {
    let mut from = s.len().saturating_sub(max);
    while !s.is_char_boundary(from) {
        from += 1;
    }
    &s[from..]
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    fn state(dir: &std::path::Path, offset: i64) -> State {
        let key = ed25519_dalek::SigningKey::from_bytes(&[7; 32]);
        State::load(Store::open(&dir.join("t.db")).unwrap(), dir.into(), key, PcFacts::default(), offset).unwrap()
    }
    #[test]
    fn versions_of_the_last_job_of_a_project_are_kept() {
        let d = tempfile::tempdir().unwrap();
        let mut s = state(d.path(), 0);
        // (id, project, end, changed files, whole render)
        let all = [("old", "p", 10, 900, None), ("last", "p", 20, 900, None), ("nothing", "p", 30, 0, None), ("other", "q", 5, 1, None)];
        let render = [("whole", "r", 9, 0, None), ("part1", "r", 7, 3, Some("whole")), ("part2", "r", 8, 3, Some("whole")), ("before", "r", 6, 3, None)];
        for (id, p, end, changed, parent) in all.into_iter().chain(render) {
            let n: Job = serde_json::from_value(serde_json::json!({
                "spec": { "id": id, "name": "", "kind": "command", "need": Power::default(), "argv": ["x"], "env": [], "cwd": "", "project": p, "interactive": false, "tool": null, "ports": [] },
                "created": 1, "started": 1, "ended": end, "want": null, "sharer": null, "state": { "state": "done", "exit_code": 0 }, "phase": "Ended", "sent_mb": 0.0,
                "changed": changed, "parent": parent, "frames": null, "tries": 0, "stop": false, "outcome": null, "lost": false, "with_client": false, "cpu_secs": 0.0
            }))
            .unwrap();
            assert!(n.start_sent, "an older record does not tell, so it counts as started");
            s.jobs.insert(JobId(id.into()), n);
        }
        let ids = |v: &[&str]| v.iter().map(|x| JobId(x.to_string())).collect::<BTreeSet<_>>();
        assert_eq!(s.keep_versions(), ids(&["last", "other", "part1", "part2", "whole"]));
        // Open again, and one that waits for a review.
        s.jobs.get_mut(&JobId("nothing".into())).unwrap().lost = true;
        s.reviews.insert(JobId("old".into()), vec![]);
        assert_eq!(s.keep_versions(), ids(&["last", "nothing", "old", "other", "part1", "part2", "whole"]));
    }
    /// `more` over the usual fields.
    fn a_job(s: &mut State, id: &str, more: serde_json::Value) -> JobId {
        let mut v = serde_json::json!({
            "spec": { "id": id, "name": "", "kind": "render", "need": Power::default(), "argv": ["x"], "env": [], "cwd": "", "project": null, "interactive": false, "tool": null, "ports": [] },
            "created": 1, "started": null, "ended": null, "want": null, "sharer": null, "state": { "state": "running" }, "phase": "Running", "sent_mb": 0.0,
            "changed": 0, "parent": null, "frames": null, "tries": 0, "stop": false, "outcome": null, "lost": false, "with_client": false, "cpu_secs": 0.0
        });
        v.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        s.jobs.insert(JobId(id.into()), serde_json::from_value(v).unwrap());
        JobId(id.into())
    }
    #[test]
    fn processor_time_is_counted_once() {
        let d = tempfile::tempdir().unwrap();
        let mut s = state(d.path(), 0);
        let p = ProjectId("shop".into());
        let shop = serde_json::json!({ "id": p, "name": "shop", "path": d.path(), "tool": AiTool::Claude, "test_command": "", "copy_env": false, "has_env": false, "size_mb": 0.0, "files": 0, "copies": [], "last_run": null, "cpu_days": [] });
        s.projects.insert(p.clone(), serde_json::from_value(shop).unwrap());
        let id = a_job(&mut s, "one", serde_json::json!({ "started": 1, "cpu_secs": 50.0 }));
        s.jobs.get_mut(&id).unwrap().spec.project = Some(p.clone());
        let sum = |s: &State| s.projects[&p].cpu_days.iter().map(|d| d.1).sum::<f32>();
        s.end_job(&id, JobState::Stopped { message: "The PC went off".into() }).unwrap();
        assert_eq!(sum(&s), 50.0);
        // Its PC is back: the last numbers and the files come in.
        s.jobs.get_mut(&id).unwrap().cpu_secs = 60.0;
        s.end_job(&id, JobState::Done { exit_code: 0 }).unwrap();
        assert_eq!(sum(&s), 60.0);
    }
    #[test]
    fn who_leaves_a_free_place_empty_does_not_hold_up_others() {
        let me = PeerId("bob".into());
        let mut w = Wait::new(Waiting { user: me.clone(), part_of: me, next: Power::default(), threads: 1, since: 100 }, 100);
        let (none, some) = (Power::default(), Power { threads: 1, ..Default::default() });
        let say = |w: &mut Wait, room: bool, used: Power, now: Time| {
            w.seen = now;
            w.has_room(room, used, now);
            w.counts(now)
        };
        assert!(say(&mut w, false, none, 200), "no room yet: waits as long as needed");
        assert!(say(&mut w, true, none, 205) && say(&mut w, true, none, 225));
        assert!(!say(&mut w, true, none, 226), "had room for more than 20 s");
        assert!(say(&mut w, true, some, 230), "took a place, wants the next one");
        assert!(say(&mut w, false, some, 300) && say(&mut w, true, some, 305), "counted anew");
        assert!(!w.counts(305 + WAIT_SECS + 1), "said nothing any more");
    }
    #[test]
    fn a_render_tells_why_it_waits_and_tries_only_unstarted_parts_again() {
        let d = tempfile::tempdir().unwrap();
        let mut s = state(d.path(), 0);
        let whole = a_job(&mut s, "whole", serde_json::json!({ "frames": [1, 3] }));
        let part = |n: u32, more: serde_json::Value| {
            let mut v = serde_json::json!({ "parent": "whole", "frames": [n, n] });
            v.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
            v
        };
        a_job(&mut s, "p1", part(1, serde_json::json!({ "phase": "Ended", "started": 5, "ended": 6, "state": { "state": "done", "exit_code": 0 } })));
        a_job(&mut s, "p2", part(2, serde_json::json!({ "phase": "Waiting", "state": { "state": "waiting", "reason": "All PCs are busy" } })));
        s.render_step(&whole, false).unwrap();
        assert_eq!(s.jobs[&whole].state, JobState::Running, "no blinking between two parts");
        s.render_step(&whole, true).unwrap();
        assert_eq!(s.jobs[&whole].state, JobState::Waiting { reason: "All PCs are busy".into() });
        // One that was never asked to start, and one that may have run.
        let failed = serde_json::json!({ "state": "failed", "exit_code": null, "message": "no" });
        a_job(&mut s, "p2", part(2, serde_json::json!({ "phase": "Ended", "start_sent": false, "ended": 6, "state": failed.clone() })));
        a_job(&mut s, "p3", part(3, serde_json::json!({ "phase": "Ended", "started": 5, "ended": 6, "state": failed })));
        s.render_step(&whole, true).unwrap();
        assert!(!s.jobs.contains_key(&JobId("p2".into())) && s.jobs.contains_key(&JobId("p3".into())));
        let again: Vec<_> = s.parts(&whole).into_iter().filter(|j| j.tries == 1).collect();
        assert_eq!((again.len(), again[0].frames, again[0].start_sent), (1, Some((2, 2)), false));
    }
    #[test]
    fn plan_saved_earlier_lends_no_graphics_memory() {
        let d = tempfile::tempdir().unwrap();
        let mut s = state(d.path(), 0);
        s.meta.policy.max = Power { threads: 3, ram_mib: 3000, vram_mib: 8192, disk_mib: 5000 };
        s.save_meta().unwrap();
        drop(s);
        assert_eq!(state(d.path(), 0).meta.policy.max, Power { threads: 3, ram_mib: 3000, vram_mib: 0, disk_mib: 5000 });
    }
    #[test]
    fn log_is_checked_and_old_entries_leave_a_sealed_start() {
        let d = tempfile::tempdir().unwrap();
        let mut s = state(d.path(), 0);
        for i in 0..5 {
            s.log_me(Kind::Power, &format!("entry {i}"), "", true, None).unwrap();
        }
        assert!(matches!(s.check_log().unwrap(), AuditCheck { ok: true, entries: 5, .. }));
        drop(s);
        // 100 days later: the old ones go, the chain still holds, also after a restart.
        let mut s = state(d.path(), 100 * DAY as i64);
        s.log_me(Kind::Power, "new", "", true, None).unwrap();
        s.prune_log().unwrap();
        assert!(matches!(s.check_log().unwrap(), AuditCheck { ok: true, entries: 1, .. }));
        drop(s);
        let mut s = state(d.path(), 100 * DAY as i64);
        s.log_me(Kind::Power, "newer", "", true, None).unwrap();
        s.log_me(Kind::Power, "newest", "", true, None).unwrap();
        assert!(s.check_log().unwrap().ok);
        // One entry changed in the file by hand.
        let sql = "UPDATE audit SET body = replace(body, 'newer', 'other')";
        assert!(rusqlite::Connection::open(d.path().join("t.db")).unwrap().execute(sql, []).unwrap() > 0);
        let c = s.check_log().unwrap();
        assert!(!c.ok && s.log_bad, "{c:?}");
    }
    #[test]
    fn cut_off_end_of_the_log_is_seen() {
        let d = tempfile::tempdir().unwrap();
        let mut s = state(d.path(), 0);
        for _ in 0..3 {
            s.log_me(Kind::Power, "x", "", true, None).unwrap();
        }
        rusqlite::Connection::open(d.path().join("t.db")).unwrap().execute("DELETE FROM audit WHERE seq = 3", []).unwrap();
        assert!(!s.check_log().unwrap().ok);
    }
    #[test]
    fn strangers_get_nothing() {
        let d = tempfile::tempdir().unwrap();
        let s = state(d.path(), 0);
        for n in [Need::Info, Need::Power, Need::NewWork] {
            assert!(s.gate(&PeerId("ab".repeat(32)), n).is_err());
        }
    }
}
