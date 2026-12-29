//! Who may do what. Everything here is signed data; checking is pure.
//! Agent CORE implements the functions; the data shapes are the contract.
use crate::types::*;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

pub const LEASE_SECS: u64 = 24 * 3600;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum Role { Owner, Member }
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Member { pub peer: PeerId, pub person: String, pub pc_name: String, pub role: Role, pub joined: Time, pub removed: Option<Time> }

/// The whole group, signed by one of its owners. Highest `version` wins; on a tie the
/// smaller blake3 hash of the signed bytes wins. An owner change must be signed by a key
/// that was an owner in the PREVIOUS version, or by the recovery key.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Roster {
    pub group: GroupId, pub name: String, pub version: u64, pub members: Vec<Member>,
    /// Public key made from the printed recovery code. It can only add an owner.
    pub recovery_key: PeerId,
    /// Now + 24 h at signing. Owners re-sign while online. After this, sharers refuse
    /// non-owner members until a fresh roster arrives.
    pub valid_until: Time,
    /// "My PCs": joining needs no words check by a second person and no amounts.
    pub personal: bool,
}
/// Permission handed on by a member to a guest. One step: guests are not in the roster,
/// so a pass signed by a guest is always refused. Counts against the giver's part.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Pass { pub id: PassId, pub group: GroupId, pub giver: PeerId, pub guest: PeerId, pub guest_name: String, pub sharer: PeerId, pub limit: Power, pub not_before: Time, pub expires: Time }
/// `bytes` = postcard of T. The signature covers DOMAIN || bytes, DOMAIN per type
/// ("ps/roster/1", "ps/pass/1", "ps/cancel/1"), so one kind can never be used as another.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Signed { pub signer: PeerId, pub bytes: Vec<u8>, pub sig: Vec<u8> }

/// The answer of the sharer's only entry check. Every peer request goes through it.
#[derive(Clone, Debug, PartialEq)]
pub enum Access { Member { group: GroupId, role: Role, person: String }, Guest { pass: Pass, giver_person: String } }

// ---------------------------------------------------------------------------------------------
use ed25519_dalek::{Signer, SigningKey, VerifyingKey};
use serde::de::DeserializeOwned;
use std::collections::{BTreeMap, BTreeSet};

pub const D_ROSTER: &str = "ps/roster/1";
pub const D_PASS: &str = "ps/pass/1";
pub const D_CANCEL: &str = "ps/cancel/1";
/// Largest signed message we read.
pub const MAX_SIGNED: usize = 256 * 1024;
const MAX_MEMBERS: usize = 500;
const MAX_GROUPS: usize = 200;
const MAX_PASSES: usize = 2000;
const MAX_PASSES_PER_GIVER: usize = 100;
const MAX_LOOSE_CANCELS: usize = 500;
/// Old rosters kept so that a PC that was away can follow the changes of owners one by one.
const MAX_CHAIN: usize = 32;
/// Clocks of two PCs may differ by this much.
const SKEW_SECS: u64 = 600;
const MAX_PASS_SECS: u64 = 366 * 24 * 3600;
/// One roster may not jump ahead further than this, so nobody can use up the numbers.
const MAX_VERSION_JUMP: u64 = 1_000_000;

/// Signed by the giver, the sharer or an owner of the group.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Cancel { pub pass: PassId, pub at: Time }

fn bad(s: &str) -> PsError { PsError::BadInput(s.into()) }
fn no(s: &str) -> PsError { PsError::NotAllowed(s.into()) }

pub fn peer_id(k: &SigningKey) -> PeerId { PeerId(hex::encode(k.verifying_key().to_bytes())) }
/// The key inside a `PeerId`; refuses anything but 64 lower-case hex digits of a usable key.
pub fn verifying_key(p: &PeerId) -> Result<VerifyingKey> {
    let mut b = [0u8; 32];
    if p.0.len() != 64 || p.0.bytes().any(|c| c.is_ascii_uppercase()) || hex::decode_to_slice(&p.0, &mut b).is_err() { return Err(bad("This is not the key of a PC")); }
    let k = VerifyingKey::from_bytes(&b).map_err(|_| bad("This is not the key of a PC"))?;
    if k.is_weak() { return Err(bad("This is not the key of a PC")); }
    Ok(k)
}
fn covered(domain: &str, bytes: &[u8]) -> Vec<u8> { [domain.as_bytes(), bytes].concat() }

/// Signs `DOMAIN || postcard(v)`. The same value always gives the same bytes and signature.
///
/// # Panics
/// Never for our own types: postcard into a growing buffer fails only for types without a known
/// length, and none of the signed types has one.
#[allow(clippy::expect_used)]
pub fn sign<T: Serialize>(k: &SigningKey, domain: &str, v: &T) -> Signed {
    let bytes = postcard::to_stdvec(v).expect("signed types always encode");
    let sig = k.sign(&covered(domain, &bytes)).to_bytes().to_vec();
    Signed { signer: peer_id(k), bytes, sig }
}
/// Checks the signature for this domain, then reads the value. All bytes must be used.
pub fn open<T: DeserializeOwned>(domain: &str, s: &Signed) -> Result<T> {
    if s.bytes.len() > MAX_SIGNED { return Err(bad("The signed message is too big")); }
    let sig = ed25519_dalek::Signature::from_slice(&s.sig).map_err(|_| no("The signature is not valid"))?;
    verifying_key(&s.signer)?.verify_strict(&covered(domain, &s.bytes), &sig).map_err(|_| no("The signature is not valid"))?;
    let (v, rest) = postcard::take_from_bytes(&s.bytes).map_err(|_| bad("The signed message cannot be read"))?;
    if !rest.is_empty() { return Err(bad("The signed message has extra bytes")); }
    Ok(v)
}

fn good_id(s: &str) -> bool { !s.is_empty() && s.len() <= 64 && s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_') }
fn good_name(s: &str) -> bool { s.len() <= 256 && !s.chars().any(char::is_control) }

impl Roster {
    /// The member if he is in the group now.
    pub fn active(&self, p: &PeerId) -> Option<&Member> { self.members.iter().find(|m| m.peer == *p && m.removed.is_none()) }
    pub fn is_owner(&self, p: &PeerId) -> bool { self.active(p).is_some_and(|m| m.role == Role::Owner) }
    fn owners(&self) -> BTreeSet<PeerId> { self.members.iter().filter(|m| m.removed.is_none() && m.role == Role::Owner).map(|m| m.peer.clone()).collect() }
    fn check(&self, now: Time) -> Result<()> {
        let soon = now.saturating_add(SKEW_SECS);
        if !good_id(&self.group.0) || !good_name(&self.name) { return Err(bad("The group has a bad name")); }
        if self.members.is_empty() || self.members.len() > MAX_MEMBERS { return Err(bad("The group has too many or no members")); }
        if self.valid_until > soon.saturating_add(LEASE_SECS) { return Err(bad("The permission of the group is too long")); }
        verifying_key(&self.recovery_key)?;
        let mut seen = BTreeSet::new();
        for m in &self.members {
            verifying_key(&m.peer)?;
            if !seen.insert(&m.peer) { return Err(bad("The group has the same PC twice")); }
            if !good_name(&m.person) || !good_name(&m.pc_name) { return Err(bad("A member has a bad name")); }
            if m.joined > soon || m.removed.is_some_and(|t| t > soon) { return Err(bad("A member has a time in the future")); }
        }
        if self.owners().is_empty() { return Err(bad("The group has no owner")); }
        Ok(())
    }
}

#[derive(Clone, Debug)]
struct Held {
    signed: Signed,
    /// As signed.
    raw: Roster,
    /// With all removals we know of: this one decides.
    now: Roster,
    /// Owners of the version before: only they may sign this version.
    before: BTreeSet<PeerId>,
    /// Removals seen in any valid roster. A member counts only if he joined after his removal, so
    /// a removal survives when two owners change the group at the same moment.
    removed: BTreeMap<PeerId, Time>,
    chain: Vec<Signed>,
}
impl Held {
    fn refresh(&mut self) {
        self.now = self.raw.clone();
        for m in &mut self.now.members {
            if let (None, Some(t)) = (m.removed, self.removed.get(&m.peer)) { if m.joined <= *t { m.removed = Some(*t); } }
        }
    }
    /// Remembers the removals in `r`; true if one of them ends a membership of today.
    fn learn(&mut self, r: &Roster) -> bool {
        let mut new = false;
        for m in &r.members {
            let Some(t) = m.removed else { continue };
            if self.removed.get(&m.peer).is_some_and(|old| *old >= t) { continue; }
            let counts = self.now.active(&m.peer).is_some_and(|a| a.joined <= t);
            // The list stays small even if many PCs come and go.
            if counts || self.removed.contains_key(&m.peer) || self.removed.len() < 4 * MAX_MEMBERS { self.removed.insert(m.peer.clone(), t); }
            new |= counts;
        }
        self.refresh();
        new
    }
    fn all(&self) -> impl Iterator<Item = Signed> + '_ { self.chain.iter().filter(|c| c.bytes != self.signed.bytes).chain([&self.signed]).cloned() }
}
fn hash(s: &Signed) -> [u8; 32] { *blake3::hash(&s.bytes).as_bytes() }

/// May the recovery key turn `old` into `new`? Only one new owner, nothing else.
fn only_adds_owner(old: &Roster, new: &Roster) -> bool {
    if old.group != new.group || old.name != new.name || old.recovery_key != new.recovery_key || old.personal != new.personal { return false; }
    let mut added = 0;
    for m in &new.members {
        match old.members.iter().find(|o| o.peer == m.peer) {
            Some(o) if o == m => {}
            Some(o) if o.removed.is_none() && o.role == Role::Member && *m == (Member { role: Role::Owner, ..o.clone() }) => added += 1,
            None if m.role == Role::Owner && m.removed.is_none() => added += 1,
            _ => return false,
        }
    }
    added == 1 && old.members.iter().all(|o| new.members.iter().any(|m| m.peer == o.peer))
}

#[derive(Clone, Debug)]
struct HeldPass { signed: Signed, pass: Pass }
#[derive(Clone, Debug)]
struct HeldCancel { signed: Signed, cancel: Cancel, /** Signed by someone who may cancel this pass. */ counts: bool }

/// Holds the newest valid roster per group, passes and cancels. Serializable for the database.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(try_from = "Stored", into = "Stored")]
pub struct TrustBook { groups: BTreeMap<GroupId, Held>, passes: BTreeMap<PassId, HeldPass>, cancels: BTreeMap<(PassId, PeerId), HeldCancel> }

#[derive(Serialize, Deserialize)]
struct Stored { groups: Vec<StoredGroup>, passes: Vec<Signed>, cancels: Vec<(Signed, bool)> }
#[derive(Serialize, Deserialize)]
struct StoredGroup { newest: Signed, before: Vec<PeerId>, removed: Vec<(PeerId, Time)>, chain: Vec<Signed> }
impl From<TrustBook> for Stored {
    fn from(b: TrustBook) -> Self {
        Stored {
            groups: b.groups.into_values().map(|h| StoredGroup { newest: h.signed, before: h.before.into_iter().collect(), removed: h.removed.into_iter().collect(), chain: h.chain }).collect(),
            passes: b.passes.into_values().map(|p| p.signed).collect(),
            cancels: b.cancels.into_values().map(|c| (c.signed, c.counts)).collect(),
        }
    }
}
impl TryFrom<Stored> for TrustBook {
    type Error = PsError;
    fn try_from(s: Stored) -> Result<Self> {
        let mut b = TrustBook::default();
        for g in s.groups {
            let raw: Roster = open(D_ROSTER, &g.newest)?;
            let mut h = Held { signed: g.newest, now: raw.clone(), raw, before: g.before.into_iter().collect(), removed: g.removed.into_iter().collect(), chain: g.chain };
            h.refresh();
            b.groups.insert(h.raw.group.clone(), h);
        }
        for signed in s.passes { let pass: Pass = open(D_PASS, &signed)?; b.passes.insert(pass.id.clone(), HeldPass { signed, pass }); }
        for (signed, counts) in s.cancels { let cancel: Cancel = open(D_CANCEL, &signed)?; b.cancels.insert((cancel.pass.clone(), signed.signer.clone()), HeldCancel { signed, cancel, counts }); }
        Ok(b)
    }
}

/// A change of the group by one of its owners.
#[derive(Clone, Debug, PartialEq)]
pub enum Edit {
    /// Only a new lease of 24 h.
    Renew,
    Add { peer: PeerId, person: String, pc_name: String, role: Role },
    Remove { peer: PeerId },
    Restore { peer: PeerId },
    SetOwner { peer: PeerId, owner: bool },
    Rename { name: String },
}

/// A new group with me as its only owner. Give the result to `trust_group`.
/// `recovery` = public key of the code from `new_recovery`.
pub fn new_group(k: &SigningKey, name: &str, personal: bool, person: &str, pc_name: &str, recovery: &PeerId, now: Time) -> Signed {
    let me = Member { peer: peer_id(k), person: person.into(), pc_name: pc_name.into(), role: Role::Owner, joined: now, removed: None };
    sign(k, D_ROSTER, &Roster { group: GroupId(hex::encode(rand::random::<[u8; 16]>())), name: name.into(), version: 1, members: vec![me], recovery_key: recovery.clone(), valid_until: now.saturating_add(LEASE_SECS), personal })
}

impl TrustBook {
    pub fn new() -> Self { Self::default() }

    /// Starts to trust a group: after an approved pairing, or for a group made here. If the group
    /// is known already, the normal rules of `put_roster` apply.
    pub fn trust_group(&mut self, s: &Signed, now: Time) -> Result<GroupId> {
        let raw: Roster = open(D_ROSTER, s)?;
        raw.check(now)?;
        let group = raw.group.clone();
        if self.groups.contains_key(&group) { self.put_roster(s, now)?; return Ok(group); }
        if self.groups.len() >= MAX_GROUPS { return Err(bad("Too many groups on this PC")); }
        if !raw.is_owner(&s.signer) { return Err(no("The group is not signed by one of its owners")); }
        let mut h = Held { signed: s.clone(), now: raw.clone(), before: raw.owners(), raw: raw.clone(), removed: BTreeMap::new(), chain: vec![] };
        h.learn(&raw);
        self.groups.insert(group.clone(), h);
        self.weigh_cancels();
        Ok(group)
    }

    /// Ok(true) = something changed: it is newer and was taken, or it brought a removal that was
    /// not known. Ok(false) = nothing new. A group that is not trusted yet is always refused.
    pub fn put_roster(&mut self, s: &Signed, now: Time) -> Result<bool> {
        let new: Roster = open(D_ROSTER, s)?;
        let h = self.groups.get_mut(&new.group).ok_or_else(|| no("This group is not known here"))?;
        if h.signed.bytes == s.bytes { return Ok(false); }
        new.check(now)?;
        let recovery = h.raw.recovery_key.clone();
        let by_recovery = s.signer == recovery && !h.now.is_owner(&s.signer);

        if new.version < h.raw.version || (new.version == h.raw.version && by_recovery) {
            // Too old to take, but a removal signed by someone who is an owner today still counts.
            return Ok(h.now.is_owner(&s.signer) && h.learn(&new));
        }
        if new.version == h.raw.version {
            // Two owners changed the group at the same moment.
            if !(h.before.contains(&s.signer) && h.now.is_owner(&s.signer)) { return Err(no("The group is not signed by one of its owners")); }
            let old = h.now.clone();
            let mut changed = h.learn(&new);
            if h.signed.signer == recovery || hash(s) < hash(&h.signed) {
                h.signed = s.clone();
                h.raw = new;
                h.learn(&old);
                changed = true;
            }
            self.weigh_cancels();
            return Ok(changed);
        }

        if new.version - h.raw.version > MAX_VERSION_JUMP { return Err(bad("The number of the group version is too high")); }
        if by_recovery {
            if !only_adds_owner(&h.now, &new) && !only_adds_owner(&h.raw, &new) { return Err(no("The recovery code can only add one owner")); }
        } else if !h.now.is_owner(&s.signer) {
            return Err(no("The group is not signed by one of its owners"));
        }
        // Keep the steps that a PC with an older version needs to follow the owners.
        let mut keep = |x: &Signed| if !h.chain.contains(x) { h.chain.push(x.clone()); };
        if by_recovery { keep(&h.signed); }
        if by_recovery || new.owners() != h.raw.owners() { keep(s); }
        let extra = h.chain.len().saturating_sub(MAX_CHAIN);
        h.chain.drain(..extra);

        let old = h.now.clone();
        h.before = old.owners();
        h.signed = s.clone();
        h.raw = new.clone();
        h.learn(&new);
        h.learn(&old);
        self.weigh_cancels();
        Ok(true)
    }

    /// Makes, signs and takes the next version of a group. I must be an owner. The result goes to
    /// the other PCs (`rosters()` holds it too).
    pub fn edit(&mut self, k: &SigningKey, group: &GroupId, e: &Edit, now: Time) -> Result<Signed> {
        let h = self.groups.get(group).ok_or_else(|| PsError::NotFound("This group is not known here".into()))?;
        if !h.now.is_owner(&peer_id(k)) { return Err(no("Only an owner of the group can do this")); }
        let mut r = h.now.clone();
        let find = |r: &Roster, p: &PeerId| r.members.iter().position(|m| m.peer == *p).ok_or_else(|| PsError::NotFound("This PC is not in the group".into()));
        // A later join time than any known removal, also if the clocks differ.
        let after = |p: &PeerId| h.removed.get(p).map_or(now, |t| now.max(t.saturating_add(1)));
        match e {
            Edit::Renew => {}
            Edit::Rename { name } => r.name.clone_from(name),
            Edit::Add { peer, person, pc_name, role } => {
                let m = Member { peer: peer.clone(), person: person.clone(), pc_name: pc_name.clone(), role: *role, joined: after(peer), removed: None };
                match find(&r, peer) {
                    Ok(i) if r.members[i].removed.is_none() => return Err(bad("This PC is already in the group")),
                    Ok(i) => r.members[i] = m,
                    Err(_) => r.members.push(m),
                }
            }
            Edit::Remove { peer } => {
                let i = find(&r, peer)?;
                if r.members[i].removed.is_none() { r.members[i].removed = Some(now.max(r.members[i].joined)); }
            }
            Edit::Restore { peer } => {
                let i = find(&r, peer)?;
                if r.members[i].removed.is_none() { return Err(bad("This PC is already in the group")); }
                r.members[i] = Member { removed: None, joined: after(peer), role: Role::Member, ..r.members[i].clone() };
            }
            Edit::SetOwner { peer, owner } => {
                let i = find(&r, peer)?;
                if r.members[i].removed.is_some() { return Err(bad("This PC was removed from the group")); }
                r.members[i].role = if *owner { Role::Owner } else { Role::Member };
            }
        }
        if r.owners().is_empty() { return Err(bad("The group needs at least one owner. Make someone else an owner first")); }
        self.next_version(k, r, now)
    }
    /// Uses the printed code: adds this PC (`me`) as an owner, nothing else.
    pub fn recover(&mut self, code: &str, group: &GroupId, me: &PeerId, person: &str, pc_name: &str, now: Time) -> Result<Signed> {
        let k = recovery_key(code)?;
        let h = self.groups.get(group).ok_or_else(|| PsError::NotFound("This group is not known here".into()))?;
        if h.raw.recovery_key != peer_id(&k) { return Err(no("This recovery code is for another group")); }
        let mut r = h.now.clone();
        match r.members.iter_mut().find(|m| m.peer == *me) {
            Some(m) if m.removed.is_some() => return Err(no("This PC was removed from the group. Use another PC")),
            Some(m) if m.role == Role::Owner => return Err(bad("This PC is already an owner")),
            Some(m) => m.role = Role::Owner,
            None => r.members.push(Member { peer: me.clone(), person: person.into(), pc_name: pc_name.into(), role: Role::Owner, joined: now, removed: None }),
        }
        self.next_version(&k, r, now)
    }
    fn next_version(&mut self, k: &SigningKey, mut r: Roster, now: Time) -> Result<Signed> {
        r.version = r.version.checked_add(1).ok_or_else(|| bad("The number of the group version is too high"))?;
        r.valid_until = now.saturating_add(LEASE_SECS);
        let s = sign(k, D_ROSTER, &r);
        if self.put_roster(&s, now)? { Ok(s) } else { Err(PsError::Internal("The new version of the group was not taken".into())) }
    }
    /// Leave a group: drops its roster, passes and their cancels.
    pub fn forget_group(&mut self, g: &GroupId) {
        self.groups.remove(g);
        let gone: BTreeSet<PassId> = self.passes.values().filter(|p| p.pass.group == *g).map(|p| p.pass.id.clone()).collect();
        self.passes.retain(|id, _| !gone.contains(id));
        self.cancels.retain(|(id, _), _| !gone.contains(id));
    }

    /// Ok(true) = new. The group must be known and the giver in it now.
    pub fn put_pass(&mut self, s: &Signed, now: Time) -> Result<bool> {
        let p = Self::read_pass(s, now)?;
        let r = &self.groups.get(&p.group).ok_or_else(|| no("The group of this pass is not known here"))?.now;
        if r.active(&p.giver).is_none() { return Err(no("The giver of this pass is not in the group")); }
        if r.members.iter().any(|m| m.peer == p.guest) { return Err(no("This pass is for a PC that is or was in the group")); }
        self.keep_pass(s, p, now)
    }
    /// For the guest himself: he is not in the group, so its roster is not known here. Gives no
    /// rights on this PC; it is only kept to show it and to know where to ask.
    pub fn keep_own_pass(&mut self, s: &Signed, me: &PeerId, now: Time) -> Result<bool> {
        let p = Self::read_pass(s, now)?;
        if p.guest != *me { return Err(no("This pass is for another PC")); }
        self.keep_pass(s, p, now)
    }
    fn read_pass(s: &Signed, now: Time) -> Result<Pass> {
        let p: Pass = open(D_PASS, s)?;
        if s.signer != p.giver { return Err(no("The pass is not signed by its giver")); }
        verifying_key(&p.guest)?;
        verifying_key(&p.sharer)?;
        if !good_id(&p.id.0) || !good_id(&p.group.0) || !good_name(&p.guest_name) { return Err(bad("The pass has a bad name")); }
        if p.guest == p.giver || p.guest == p.sharer { return Err(bad("A pass is for someone else's PC")); }
        if p.expires <= p.not_before || p.expires - p.not_before > MAX_PASS_SECS { return Err(bad("The pass has a bad time")); }
        if p.expires <= now { return Err(PsError::Expired("The pass has ended".into())); }
        Ok(p)
    }
    fn keep_pass(&mut self, s: &Signed, p: Pass, now: Time) -> Result<bool> {
        self.prune(now);
        if let Some(old) = self.passes.get(&p.id) {
            return if old.signed.bytes == s.bytes { Ok(false) } else { Err(bad("There is another pass with the same number")) };
        }
        if self.passes.len() >= MAX_PASSES || self.passes.values().filter(|x| x.pass.giver == p.giver).count() >= MAX_PASSES_PER_GIVER { return Err(bad("Too many passes")); }
        self.passes.insert(p.id.clone(), HeldPass { signed: s.clone(), pass: p });
        self.weigh_cancels();
        Ok(true)
    }
    /// Ok(true) = new. A cancel may come before its pass: it is kept if its signer is in one of my
    /// groups, and counts as soon as the pass shows that he may cancel it.
    pub fn put_cancel(&mut self, s: &Signed, now: Time) -> Result<bool> {
        let c: Cancel = open(D_CANCEL, s)?;
        if !good_id(&c.pass.0) || c.at > now.saturating_add(SKEW_SECS) { return Err(bad("The cancel has a bad number or time")); }
        self.prune(now);
        let key = (c.pass.clone(), s.signer.clone());
        if self.cancels.contains_key(&key) { return Ok(false); }
        let counts = match self.passes.get(&c.pass) {
            Some(p) => if self.may_cancel(&s.signer, &p.pass) { true } else { return Err(no("Only the giver, the sharer or an owner can cancel a pass")) },
            None => {
                if !self.groups.values().any(|h| h.now.active(&s.signer).is_some()) { return Err(no("The group of this pass is not known here")); }
                if self.cancels.values().filter(|c| !c.counts).count() >= MAX_LOOSE_CANCELS { return Err(bad("Too many cancels")); }
                false
            }
        };
        self.cancels.insert(key, HeldCancel { signed: s.clone(), cancel: c, counts });
        Ok(true)
    }
    fn may_cancel(&self, who: &PeerId, p: &Pass) -> bool { *who == p.giver || *who == p.sharer || self.groups.get(&p.group).is_some_and(|h| h.now.is_owner(who)) }
    /// Cancels that came too early count once we know enough; they never stop counting again.
    fn weigh_cancels(&mut self) {
        let ok: Vec<_> = self.cancels.iter().filter(|((id, who), c)| !c.counts && self.passes.get(id).is_some_and(|p| self.may_cancel(who, &p.pass))).map(|(k, _)| k.clone()).collect();
        for k in ok { if let Some(c) = self.cancels.get_mut(&k) { c.counts = true; } }
    }
    /// Forgets passes a week after their end. A cancel lives longer than any pass can.
    pub fn prune(&mut self, now: Time) {
        self.passes.retain(|_, p| p.pass.expires.saturating_add(7 * 24 * 3600) > now);
        self.cancels.retain(|(id, _), c| self.passes.contains_key(id) || c.cancel.at.saturating_add(MAX_PASS_SECS + 30 * 24 * 3600) > now);
    }

    /// THE entry check of a sharer: what may `caller` do on `me` now? The strongest valid right
    /// wins: owner, then member, then the pass that allows most.
    pub fn access(&self, me: &PeerId, caller: &PeerId, now: Time) -> Result<Access> {
        let mut why = no("This PC is not in a group with you");
        let mut best: Option<((bool, bool), Access)> = None;
        for r in self.groups.values().map(|h| &h.now) {
            let (Some(_), Some(m)) = (r.active(me), r.active(caller)) else { continue };
            let owner = m.role == Role::Owner;
            if !owner && now >= r.valid_until { why = PsError::Expired("The permission of the group is too old. An owner of the group must be online once".into()); continue; }
            let rank = (owner, r.personal);
            if best.as_ref().is_none_or(|b| rank > b.0) { best = Some((rank, Access::Member { group: r.group.clone(), role: m.role, person: m.person.clone() })); }
        }
        if let Some((_, a)) = best { return Ok(a); }

        let mut guest: Option<(&Pass, &str)> = None;
        for p in self.passes.values().map(|p| &p.pass).filter(|p| p.guest == *caller && p.sharer == *me) {
            match self.pass_ok(p, me, now) {
                Ok(giver) => {
                    let size = |p: &Pass| (p.limit.threads, p.limit.ram_mib, p.limit.vram_mib, p.limit.disk_mib, p.expires);
                    if guest.is_none_or(|(g, _)| size(p) > size(g)) { guest = Some((p, giver)); }
                }
                Err(e) => why = e,
            }
        }
        guest.map(|(p, giver)| Access::Guest { pass: p.clone(), giver_person: giver.to_string() }).ok_or(why)
    }
    /// The giver's name if the pass is good on `me` now.
    fn pass_ok<'a>(&'a self, p: &Pass, me: &PeerId, now: Time) -> Result<&'a str> {
        if self.cancelled(&p.id) { return Err(no("The pass was cancelled")); }
        if now < p.not_before { return Err(PsError::NotReady("The pass has not started yet".into())); }
        if now >= p.expires { return Err(PsError::Expired("The pass has ended".into())); }
        let r = &self.groups.get(&p.group).ok_or_else(|| no("The group of this pass is not known here"))?.now;
        if r.active(me).is_none() { return Err(no("This PC is not in the group of the pass")); }
        let giver = r.active(&p.giver).ok_or_else(|| no("The giver of this pass is not in the group"))?;
        if giver.role != Role::Owner && now >= r.valid_until { return Err(PsError::Expired("The permission of the giver is too old. An owner of the group must be online once".into())); }
        // Also a removed member: he cannot come back as a guest.
        if r.members.iter().any(|m| m.peer == p.guest) { return Err(no("This pass is for a PC that is or was in the group")); }
        Ok(&giver.person)
    }

    /// Everything another PC needs, oldest first: put them in this order. Holds the newest roster
    /// of each group and the steps where the owners changed.
    pub fn rosters(&self) -> Vec<Signed> { self.groups.values().flat_map(Held::all).collect() }
    /// As `rosters`, but only groups that `peer` is or was in: others are none of his business.
    pub fn rosters_for(&self, peer: &PeerId) -> Vec<Signed> { self.groups.values().filter(|h| h.now.members.iter().any(|m| m.peer == *peer)).flat_map(Held::all).collect() }
    pub fn passes(&self) -> Vec<Signed> { self.passes.values().map(|p| p.signed.clone()).collect() }
    pub fn cancels(&self) -> Vec<Signed> { self.cancels.values().map(|c| c.signed.clone()).collect() }
    pub fn roster(&self, g: &GroupId) -> Option<&Roster> { self.groups.get(g).map(|h| &h.now) }
    pub fn groups(&self) -> impl Iterator<Item = &Roster> { self.groups.values().map(|h| &h.now) }
    /// All known passes and whether each was cancelled.
    pub fn pass_list(&self) -> Vec<(&Pass, bool)> { self.passes.values().map(|p| (&p.pass, self.cancelled(&p.pass.id))).collect() }
    pub fn cancelled(&self, p: &PassId) -> bool { self.cancels.range((p.clone(), PeerId(String::new()))..).take_while(|((id, _), _)| id == p).any(|(_, c)| c.counts) }
}

// Recovery code: 31 random characters (155 bits) and a check character, Crockford base32.
const B32: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
const DATA: usize = 31;
/// Weighted sum over GF(32) with 31 different weights: every single wrong character and every swap
/// of two neighbours is found.
fn check_char(d: &[u8]) -> u8 {
    let mul = |mut a: u8, mut b: u8| { let mut r = 0; while b > 0 { if b & 1 == 1 { r ^= a; } a <<= 1; if a & 32 != 0 { a ^= 0b10_0101; } b >>= 1; } r };
    let mut w = 1;
    d.iter().fold(0, |sum, c| { let s = sum ^ mul(*c, w); w = mul(w, 2); s })
}
fn recovery_from(d: &[u8]) -> SigningKey { SigningKey::from_bytes(&blake3::derive_key("Corevoy 2026 recovery key v1", d)) }
/// The code to print (8 groups of 4) and its key. The code is shown once and never stored.
pub fn new_recovery() -> (String, SigningKey) {
    let mut d: Vec<u8> = rand::random::<[u8; DATA]>().iter().map(|b| b & 31).collect();
    let key = recovery_from(&d);
    d.push(check_char(&d));
    let text: Vec<String> = d.chunks(4).map(|c| c.iter().map(|b| char::from(B32[usize::from(*b)])).collect()).collect();
    (text.join("-"), key)
}
/// Reads a typed code: small letters, spaces, and O/I/L for 0/1 are fine.
pub fn recovery_key(code: &str) -> Result<SigningKey> {
    let mut d = Vec::with_capacity(DATA + 1);
    for c in code.chars().filter(|c| !c.is_whitespace() && *c != '-') {
        let c = match c.to_ascii_uppercase() { 'O' => '0', 'I' | 'L' => '1', c => c };
        let v = B32.iter().position(|b| char::from(*b) == c).ok_or_else(|| bad("The recovery code has a wrong character"))?;
        if d.len() > DATA { return Err(bad("The recovery code is too long")); }
        d.push(v as u8);
    }
    if d.len() != DATA + 1 { return Err(bad("The recovery code is too short")); }
    if check_char(&d[..DATA]) != d[DATA] { return Err(bad("The recovery code has a typing mistake")); }
    Ok(recovery_from(&d[..DATA]))
}

#[cfg(test)]
#[path = "trust_tests.rs"]
mod tests;
