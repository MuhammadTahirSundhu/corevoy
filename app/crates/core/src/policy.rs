//! Fair division, automatic limit, choosing the best PC, reservations. Pure: all inputs are given.
use crate::{peer::Offer, trust::Pass, types::*};
use std::collections::BTreeMap;

/// What a sharer may lend right now.
/// `metrics.cpu_pct` and `ram_used_mib` are for the whole PC and include the `_shared_` parts.
#[derive(Clone, Debug)]
pub struct HostNow { pub facts: PcFacts, pub metrics: PcMetrics, pub local_hour: u8, pub cpu_hot: bool }

/// A reservation that is not started ends after this time.
pub const RESERVE_SECS: u64 = 60;
const CALM_SECS: f64 = 10.0;
/// Part of the highest limit that comes back per second once the owner is calm.
const GROW_PER_SEC: f64 = 0.05;
/// The owner's processor use is averaged over about this time, up and down. Every PC in use has
/// short peaks all the time; without this the limit would never come back.
const PEAK_SECS: (f64, f64) = (2.0, 5.0);
/// RAM moves a little all the time. Only a fall by more than this part of the limit ends the calm time.
const RAM_NOISE: f64 = 0.05;
const MB: u64 = 1_000_000;
const MIB: u64 = 1 << 20;

fn pct(v: f32) -> f32 { if v.is_finite() { v.clamp(0.0, 100.0) } else { 100.0 } }
/// The owner's own processor use in percent: everything except shared jobs.
pub fn owner_cpu_pct(m: &PcMetrics) -> f32 {
    let shared = if m.cpu_shared_pct.is_finite() { m.cpu_shared_pct.max(0.0) } else { 0.0 };
    (pct(m.cpu_pct) - shared).max(0.0)
}

/// What all shared jobs together may use now, and why no new job may start (if so).
///
/// Running jobs keep the RAM, graphics memory and disk that are reserved for them: that cannot be
/// taken back. Processor time can: with a reason given, it falls to one thread (battery, heat) or
/// stays at what the running jobs reserved (hours, pause, disk), never above the normal limit.
pub fn lendable(p: &SharePolicy, now: &HostNow, reserved: &Power) -> (Power, Option<String>) {
    let (f, m) = (&now.facts, &now.metrics);
    let keep = |threads: u32| Power { threads: threads.min(reserved.threads), ..*reserved };
    let one = |why: &str| (keep(1), Some(why.to_string()));
    if f.threads == 0 || f.ram_mib == 0 { return one("The app is still reading the numbers of this PC"); }

    let threads = match p.mode {
        ShareMode::Fixed => p.max.threads.min(f.threads),
        ShareMode::Automatic => {
            let free = f64::from(f.threads) * (1.0 - f64::from(owner_cpu_pct(m)) / 100.0);
            // One thread always stays with the owner.
            p.max.threads.min((free.floor() as u32).saturating_sub(1))
        }
    };
    // The owner keeps the reserve, or what he uses now and a little room, whichever is more.
    let owner_ram = m.ram_used_mib.saturating_sub(m.ram_shared_mib);
    let room = (f.ram_mib / 20).clamp(256, 1024);
    let ram = p.max.ram_mib.min(f.ram_mib.saturating_sub(p.reserve_ram_mib.max(owner_ram.saturating_add(room))));
    let vram = if p.gpu_pct == 0 { 0 } else {
        let owner = m.vram_used_mib.unwrap_or(0).saturating_sub(reserved.vram_mib);
        p.max.vram_mib.min(f.vram_mib.unwrap_or(0).saturating_sub(owner))
    };
    let disk_room = m.disk_free_mb.saturating_sub(p.min_disk_free_mb).saturating_mul(MB) / MIB;
    let power = Power {
        threads, ram_mib: ram.max(reserved.ram_mib), vram_mib: vram.max(reserved.vram_mib),
        disk_mib: p.max.disk_mib.min(disk_room.saturating_add(reserved.disk_mib)).max(reserved.disk_mib),
    };

    let as_now = |why: &str| (keep(power.threads.max(1)), Some(why.to_string()));
    if !p.enabled { return as_now("Sharing is off"); }
    if now.cpu_hot { return one("The processor is too hot"); }
    if p.only_plugged_in && m.on_battery { return one("This PC runs on battery"); }
    if !p.hours.is_empty() && !p.hours.get(usize::from(now.local_hour)).copied().unwrap_or(false) { return as_now("Outside the allowed hours"); }
    if m.disk_free_mb < p.min_disk_free_mb { return as_now("Not enough free disk space"); }
    if power.threads == 0 {
        return if p.max.threads == 0 { one("The owner lends no processor threads") } else { one("The owner is using this PC") };
    }
    if ram == 0 { return as_now("No free RAM on this PC now"); }
    (power, None)
}

/// The automatic limit over time. A busy moment takes power back at once and gives it back right
/// after; when the owner stays busy it comes back slowly. Call `step` about once a second.
#[derive(Clone, Debug, Default)]
pub struct AutoLimit { cur: Option<[f64; 3]>, calm: f64, owner_pct: Option<f64>, seen: Option<(Power, ShareMode, u8, u64)>, was_off: bool }
impl AutoLimit {
    pub fn new() -> Self { Self::default() }
    pub fn step(&mut self, p: &SharePolicy, now: &HostNow, reserved: &Power, dt: f32) -> (Power, Option<String>) {
        let (goal, mut why) = lendable(p, now, reserved);
        // The owner changed the limit or turned sharing on: follow at once.
        let seen = Some((p.max, p.mode, p.gpu_pct, p.reserve_ram_mib));
        let turned_on = std::mem::replace(&mut self.was_off, !p.enabled) && p.enabled;
        if self.seen != seen || turned_on { self.cur = None; self.seen = seen; }
        if p.mode == ShareMode::Fixed || !p.enabled { self.cur = None; return (goal, why); }

        let dt = if dt.is_finite() { f64::from(dt.clamp(0.0, 5.0)) } else { 0.0 };
        let owner = f64::from(owner_cpu_pct(&now.metrics));
        let old = self.owner_pct.unwrap_or(owner);
        let pct = old + (owner - old) * (1.0 - (-dt / if owner > old { PEAK_SECS.0 } else { PEAK_SECS.1 }).exp());
        self.owner_pct = Some(pct);
        // What the limit would be without the short peaks.
        let mut even = now.clone();
        even.metrics.cpu_pct = pct as f32;
        even.metrics.cpu_shared_pct = 0.0;
        let even = lendable(p, &even, reserved).0;

        let want = [f64::from(even.threads), even.ram_mib as f64, even.vram_mib as f64];
        let max = [f64::from(p.max.threads), p.max.ram_mib as f64, p.max.vram_mib as f64];
        let mut cur = self.cur.unwrap_or(want);
        let mut shrunk = false;
        for i in 0..3 {
            if want[i] < cur[i] { shrunk |= if i == 0 { want[i] < cur[i].floor() } else { cur[i] - want[i] > max[i] * RAM_NOISE }; cur[i] = want[i]; }
        }
        if shrunk { self.calm = 0.0; } else {
            let before = self.calm;
            self.calm = (self.calm + dt).min(1e6);
            let grow = (self.calm - before.max(CALM_SECS)).max(0.0) * GROW_PER_SEC;
            for i in 0..3 { cur[i] = (cur[i] + grow * max[i]).min(want[i]); }
        }
        self.cur = Some(cur);
        // The small addition hides rounding, for example 2.9999999 threads.
        let whole = |v: f64| (v + 1e-6).floor();
        let mut out = Power { threads: (whole(cur[0]) as u32).min(goal.threads), ram_mib: (whole(cur[1]) as u64).min(goal.ram_mib).max(reserved.ram_mib), vram_mib: (whole(cur[2]) as u64).min(goal.vram_mib).max(reserved.vram_mib), disk_mib: goal.disk_mib };
        if out.threads == 0 {
            // Running jobs never stand still completely.
            out.threads = reserved.threads.min(1);
            why.get_or_insert_with(|| "The owner was using this PC a moment ago".into());
        }
        (out, why)
    }
}

/// Weight of every user, 1..=10, 5 when the owner set nothing.
pub fn fair_weights(p: &SharePolicy, users: &[PeerId]) -> Vec<(PeerId, u8)> {
    users.iter().map(|u| (u.clone(), p.weights.iter().find(|(w, _)| w == u).map_or(5, |(_, w)| (*w).clamp(1, 10)))).collect()
}
/// Divides `total` by weight. Nobody gets more than he wants; what is left over goes to the
/// others, so nothing stays idle while someone wants it.
pub fn fair_parts(total: u32, wants: &[(PeerId, u32, u8)]) -> Vec<(PeerId, u32)> {
    let mut got = vec![0u32; wants.len()];
    let weight = |i: usize| u64::from(wants[i].2.clamp(1, 10));
    let mut left = u64::from(total).min(wants.iter().map(|w| u64::from(w.1)).sum());
    // One unit at a time to whoever has the least for his weight.
    while left > 0 {
        let next = (0..wants.len()).filter(|&i| got[i] < wants[i].1).min_by(|&a, &b| {
            ((u64::from(got[a]) + 1) * weight(b)).cmp(&((u64::from(got[b]) + 1) * weight(a))).then_with(|| wants[a].0.cmp(&wants[b].0))
        });
        let Some(i) = next else { break };
        got[i] += 1;
        left -= 1;
    }
    wants.iter().zip(got).map(|(w, g)| (w.0.clone(), g)).collect()
}

/// Does `need` fit into `room`, in every kind of power?
pub fn fits(need: &Power, room: &Power) -> bool {
    need.threads <= room.threads && need.ram_mib <= room.ram_mib && need.vram_mib <= room.vram_mib && need.disk_mib <= room.disk_mib
}
/// The PC with the most relative room left after the job; its scarcest kind of power counts.
/// A PC that already has the project copy gets a small bonus.
pub fn best_pc(need: &Power, pcs: &[(PeerId, Offer)], has_copy: &[PeerId]) -> Option<PeerId> {
    let left = |need: u64, free: u64, limit: u64| if need == 0 { 1.0 } else { (free - need) as f64 / limit.max(free).max(1) as f64 };
    pcs.iter()
        .filter(|(_, o)| o.sharing && o.why_not.is_none() && fits(need, &o.free))
        .map(|(id, o)| {
            let room = left(need.threads.into(), o.free.threads.into(), o.limit.threads.into())
                .min(left(need.ram_mib, o.free.ram_mib, o.limit.ram_mib))
                .min(left(need.vram_mib, o.free.vram_mib, o.limit.vram_mib));
            (room + if has_copy.contains(id) { 0.1 } else { 0.0 }, o.free.threads, id)
        })
        .max_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)).then(b.2.cmp(a.2)))
        .map(|(_, _, id)| id.clone())
}

#[derive(Clone, Debug, PartialEq)]
pub struct Reservation { pub user: PeerId, pub giver: Option<PeerId>, pub need: Power, /** None = started. */ pub until: Option<Time> }
impl Reservation {
    /// Whose part this counts in: the giver of the pass, else the user.
    pub fn counts_for(&self) -> &PeerId { self.giver.as_ref().unwrap_or(&self.user) }
}
/// What is promised. The one place that decides if a job fits; keep it behind one lock.
#[derive(Clone, Debug, Default)]
pub struct Reservations { jobs: BTreeMap<JobId, Reservation> }
fn plus(a: Power, b: &Power) -> Power {
    Power { threads: a.threads.saturating_add(b.threads), ram_mib: a.ram_mib.saturating_add(b.ram_mib), vram_mib: a.vram_mib.saturating_add(b.vram_mib), disk_mib: a.disk_mib.saturating_add(b.disk_mib) }
}
fn short(need: &Power, used: &Power, limit: &Power) -> Option<&'static str> {
    let all = plus(*used, need);
    if all.threads > limit.threads { Some("processor threads") }
    else if all.ram_mib > limit.ram_mib { Some("RAM") }
    else if all.vram_mib > limit.vram_mib { Some("graphics memory") }
    else if all.disk_mib > limit.disk_mib { Some("disk space") }
    else { None }
}
fn ended() -> PsError { PsError::Expired("The reservation has ended. Start the job again".into()) }
/// Somebody whose jobs wait for room on this PC.
#[derive(Clone, Debug, PartialEq)]
pub struct Waiting {
    pub user: PeerId,
    /// In whose part it counts: the user, or the giver of the pass.
    pub part_of: PeerId,
    /// What the next job needs.
    pub next: Power,
    /// Threads of all waiting jobs together.
    pub threads: u32,
    pub since: Time,
}
/// How much of the limit somebody has, for his weight. The scarcer of threads and RAM counts.
fn share(used: &Power, limit: &Power, weight: u8) -> f64 {
    let part = |a: f64, b: f64| if b > 0.0 { a / b } else { 0.0 };
    part(f64::from(used.threads), f64::from(limit.threads)).max(part(used.ram_mib as f64, limit.ram_mib as f64)) / f64::from(weight.clamp(1, 10))
}
impl Reservations {
    /// Who gets the next free RAM before `me`: everybody who waits and has less for his weight.
    /// With the same, who waits longer; `me` may be somebody who does not wait (yet).
    pub fn before<'a>(&self, me: &PeerId, p: &SharePolicy, limit: &Power, waiting: &'a [Waiting]) -> Vec<&'a Waiting> {
        let weight = |u: &PeerId| fair_weights(p, std::slice::from_ref(u)).first().map_or(5, |w| w.1);
        let mine = share(&self.used_by(me), limit, weight(me));
        let since = waiting.iter().filter(|w| w.part_of == *me).map(|w| w.since).min().unwrap_or(Time::MAX);
        waiting
            .iter()
            .filter(|w| w.part_of != *me && fits(&w.next, limit))
            .filter(|w| {
                let theirs = share(&self.used_by(&w.part_of), limit, weight(&w.part_of));
                theirs.total_cmp(&mine).then_with(|| (w.since, &w.part_of).cmp(&(since, me))).is_lt()
            })
            .collect()
    }
    /// What `me` may start now. Alone: all that is free. With others:
    /// - Threads: who has none here gets in at once, and everybody up to the fair part, also when
    ///   all threads are promised. The weights of the spaces then divide the processor time, and
    ///   the limit of the owner stays the top for all together.
    /// - RAM, graphics memory and disk cannot be taken back from a running job. They go in turns:
    ///   what is free is kept for the next job of those in `before`.
    pub fn room(&self, me: &PeerId, p: &SharePolicy, limit: &Power, waiting: &[Waiting]) -> Power {
        let used = self.used();
        let mut free = Power {
            threads: limit.threads.saturating_sub(used.threads),
            ram_mib: limit.ram_mib.saturating_sub(used.ram_mib),
            vram_mib: limit.vram_mib.saturating_sub(used.vram_mib),
            disk_mib: limit.disk_mib.saturating_sub(used.disk_mib),
        };
        let mine = self.used_by(me).threads;
        if mine == 0 {
            free.threads = limit.threads;
        } else {
            let mut all: Vec<PeerId> = self.jobs.values().map(|r| r.counts_for().clone()).chain(waiting.iter().map(|w| w.part_of.clone())).collect();
            all.sort();
            all.dedup();
            let wants: Vec<(PeerId, u32, u8)> = fair_weights(p, &all)
                .into_iter()
                .map(|(u, weight)| {
                    let more = waiting.iter().filter(|w| w.part_of == u).fold(0u32, |a, w| a.saturating_add(w.threads));
                    let want = if u == *me { limit.threads } else { self.used_by(&u).threads.saturating_add(more).min(limit.threads) };
                    (u, want, weight)
                })
                .collect();
            let part = fair_parts(limit.threads, &wants).into_iter().find(|(u, _)| u == me).map_or(0, |(_, n)| n);
            free.threads = free.threads.max(part.saturating_sub(mine));
        }
        for w in self.before(me, p, limit, waiting) {
            free.ram_mib = free.ram_mib.saturating_sub(w.next.ram_mib);
            free.vram_mib = free.vram_mib.saturating_sub(w.next.vram_mib);
            free.disk_mib = free.disk_mib.saturating_sub(w.next.disk_mib);
        }
        free
    }
    pub fn new() -> Self { Self::default() }
    /// Promises `need` for 60 s, or refuses. `giver` = giver of the pass if the user is a guest:
    /// the use counts in the giver's part, and `person_cap` is the giver's. The same request
    /// again only renews the time.
    #[allow(clippy::too_many_arguments)]
    pub fn reserve(&mut self, job: &JobId, user: &PeerId, giver: Option<&PeerId>, need: &Power, limit: &Power, person_cap: Option<&Power>, now: Time) -> Result<Time> {
        self.expire(now);
        if need.threads == 0 || need.ram_mib == 0 { return Err(PsError::BadInput("A job needs at least 1 thread and some RAM".into())); }
        let until = now.saturating_add(RESERVE_SECS);
        if let Some(old) = self.jobs.get_mut(job) {
            if old.user != *user || old.giver.as_ref() != giver { return Err(PsError::NotAllowed("This job belongs to someone else".into())); }
            if old.until.is_none() { return Err(PsError::BadInput("This job has already started".into())); }
            if old.need != *need { return Err(PsError::BadInput("This job was reserved with other numbers".into())); }
            old.until = Some(until);
            return Ok(until);
        }
        if let Some(what) = short(need, &self.used(), limit) { return Err(PsError::NoRoom(format!("Not enough free {what} on this PC"))); }
        if let Some(cap) = person_cap {
            if let Some(what) = short(need, &self.used_by(giver.unwrap_or(user)), cap) {
                return Err(PsError::NoRoom(format!("Not enough {what} left in the part of this person")));
            }
        }
        self.jobs.insert(job.clone(), Reservation { user: user.clone(), giver: giver.cloned(), need: *need, until: Some(until) });
        Ok(until)
    }
    /// For a guest: checks the amount in the pass as well, then the giver's part.
    pub fn reserve_guest(&mut self, job: &JobId, pass: &Pass, need: &Power, limit: &Power, giver_cap: Option<&Power>, now: Time) -> Result<Time> {
        self.expire(now);
        if !self.jobs.contains_key(job) {
            if let Some(what) = short(need, &self.used_by_guest(&pass.giver, &pass.guest), &pass.limit) {
                return Err(PsError::NoRoom(format!("Not enough {what} left in this pass")));
            }
        }
        self.reserve(job, &pass.guest, Some(&pass.giver), need, limit, giver_cap, now)
    }
    /// The job started: the reservation stays until `release`.
    pub fn confirm(&mut self, job: &JobId, now: Time) -> Result<()> {
        self.expire(now);
        self.jobs.get_mut(job).ok_or_else(ended)?.until = None;
        Ok(())
    }
    /// 60 s more, while the files are being copied. A started job stays as it is.
    pub fn touch(&mut self, job: &JobId, now: Time) -> Result<Time> {
        self.expire(now);
        let r = self.jobs.get_mut(job).ok_or_else(ended)?;
        let until = now.saturating_add(RESERVE_SECS);
        if r.until.is_some() { r.until = Some(until); }
        Ok(until)
    }
    pub fn release(&mut self, job: &JobId) -> bool { self.jobs.remove(job).is_some() }
    /// Drops reservations that were never started, and names them.
    pub fn expire(&mut self, now: Time) -> Vec<JobId> {
        let old: Vec<_> = self.jobs.iter().filter(|(_, r)| r.until.is_some_and(|u| u <= now)).map(|(j, _)| j.clone()).collect();
        for j in &old { self.jobs.remove(j); }
        old
    }
    pub fn get(&self, job: &JobId) -> Option<&Reservation> { self.jobs.get(job) }
    pub fn iter(&self) -> impl Iterator<Item = (&JobId, &Reservation)> { self.jobs.iter() }
    fn sum(&self, which: impl Fn(&Reservation) -> bool) -> Power { self.jobs.values().filter(|r| which(r)).fold(Power::default(), |a, r| plus(a, &r.need)) }
    pub fn used(&self) -> Power { self.sum(|_| true) }
    /// What counts in the part of `peer`: his own jobs and those of guests with his passes.
    pub fn used_by(&self, peer: &PeerId) -> Power { self.sum(|r| r.counts_for() == peer) }
    pub fn used_by_guest(&self, giver: &PeerId, guest: &PeerId) -> Power { self.sum(|r| r.giver.as_ref() == Some(giver) && r.user == *guest) }
}

/// Usual need of a job if the user says nothing. 1 GB of RAM here is 1024 MiB.
/// No kind asks for graphics memory: a private Ubuntu cannot use the graphics card yet.
pub fn default_need(kind: JobKind) -> Power {
    let p = |threads, ram_gb: u64| Power { threads, ram_mib: ram_gb * 1024, vram_mib: 0, disk_mib: 4096 };
    match kind {
        JobKind::Agent => p(2, 3),
        JobKind::Tests => p(4, 5),
        JobKind::Render => p(6, 8),
        JobKind::Model => p(4, 12),
        JobKind::Command => p(2, 2),
    }
}

#[cfg(test)]
#[path = "policy_tests.rs"]
mod tests;
