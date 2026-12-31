//! My side of a job: starting it, choosing the PC, waiting, and what happens at its end.
//! The work with the other PC is in `runner`.
use crate::{app::App, records::LiveJob, state::*};
use ps_core::{
    api::Frames,
    audit::Kind,
    peer::{Offer, PeerReply, PeerRequest, StreamFrame},
    policy::{best_pc, default_need, fits},
    types::*,
};
use std::{sync::Arc, time::Duration};
use tokio::time::timeout;

/// A failed part of a render is tried again this many times, if possible on another PC.
/// PCs share power, but have no room now.
pub const BUSY: &str = "All PCs are busy";
/// How long somebody at a command line waits for room before the job runs on his own PC.
pub const TRY_AGAIN: Duration = Duration::from_secs(2);
/// The same when only the owner's own work is in the way: on a small PC that is often over after
/// a moment, for example right after a job.
const OWNER_AGAIN: Duration = Duration::from_secs(6);
/// How long a "no" may be tried again; `None` = it will not change by itself.
pub fn try_again(e: &PsError) -> Option<Duration> {
    match e {
        PsError::NoRoom(m) if m.starts_with(BUSY) => Some(TRY_AGAIN),
        PsError::NotReachable(m) if m.contains(": The owner is using") || m.contains(": The owner was using") => Some(OWNER_AGAIN),
        _ => None,
    }
}
const RENDER_TRIES: u8 = 2;
/// Seconds after which a PC is told again that jobs wait for it. It forgets them after 15.
const TELL_AGAIN: u64 = 5;
const MAX_FRAMES: u32 = 100_000;
/// A job without a size is not made smaller than this.
const LEAST: Power = Power { threads: 1, ram_mib: 512, vram_mib: 0, disk_mib: 512 };

/// What the window or the command line asks for.
#[derive(Clone, Debug)]
pub struct NewJob {
    pub name: String,
    pub kind: JobKind,
    pub project: Option<ProjectId>,
    pub argv: Vec<String>,
    pub cwd: String,
    pub need: Option<Power>,
    pub sharer: Option<PeerId>,
    pub interactive: bool,
    pub tool: Option<AiTool>,
    pub ports: Vec<u16>,
    pub frames: Option<Frames>,
    /// The connection that waits for it; the job ends when it closes.
    pub client: Option<u64>,
}

fn bad<T>(m: &str) -> Result<T> {
    Err(PsError::BadInput(m.into()))
}
/// Puts the frame numbers into the command. They are single argument parts, never a shell line.
fn frame_argv(argv: &[String], first: u32, last: u32) -> Result<Vec<String>> {
    let has = |t: &str| argv.iter().any(|a| a.contains(t));
    if has("{first}") && has("{last}") {
        let put = |a: &String| a.replace("{first}", &first.to_string()).replace("{last}", &last.to_string());
        return Ok(argv.iter().map(put).collect());
    }
    if has("{frame}") {
        return Ok(argv.iter().map(|a| a.replace("{frame}", &first.to_string())).collect());
    }
    let program = argv.first().map(|a| a.rsplit(['/', '\\']).next().unwrap_or(a).trim_end_matches(".exe"));
    if program == Some("blender") && !argv.iter().any(|a| matches!(a.as_str(), "-a" | "-f" | "--render-anim" | "--render-frame")) {
        let more = ["-s", &first.to_string(), "-e", &last.to_string(), "-a"].map(String::from);
        return Ok(argv.iter().cloned().chain(more).collect());
    }
    bad("Put {first} and {last}, or {frame}, into the render command")
}
/// Ranges of about the same size, three per PC, so a fast PC does more of them.
fn split_frames(first: u32, last: u32, pcs: usize, single: bool) -> Vec<(u32, u32)> {
    let n = last - first + 1;
    let size = if single { 1 } else { n.div_ceil((pcs.max(1) * 3) as u32).max(1) };
    (0..n.div_ceil(size)).map(|i| (first + i * size, (first + i * size + size - 1).min(last))).collect()
}

fn at_most(a: &Power, b: &Power) -> Power {
    Power { threads: a.threads.min(b.threads), ram_mib: a.ram_mib.min(b.ram_mib), vram_mib: a.vram_mib.min(b.vram_mib), disk_mib: a.disk_mib.min(b.disk_mib) }
}
/// What a job may get from a PC that lends `limit`: all it asks for, or if it has no size of its
/// own (`flexible`), as much of it as is lent. Graphics memory is never reduced here.
fn share_of(need: &Power, limit: &Power, flexible: bool) -> Option<Power> {
    let n = if flexible { at_most(need, limit) } else { *need };
    let least = at_most(need, &LEAST);
    (fits(&n, limit) && n.vram_mib == need.vram_mib && fits(&least, &n)).then_some(n)
}
/// The best PC with room, and what the job gets there. PCs that lend the full size come first,
/// then the one that lends most of it.
/// Of equal ones the nearest is taken: `far` is 0 in the same network, 1 direct, 2 through a relay.
fn choose(need: &Power, flexible: bool, pcs: &[(PeerId, Offer)], copies: &[PeerId], far: impl Fn(&PeerId) -> u8) -> Option<(PeerId, Power)> {
    for d in 0..=2 {
        let full: Vec<_> = pcs.iter().filter(|(p, o)| far(p) == d && fits(need, &o.limit)).cloned().collect();
        if let Some(p) = best_pc(need, &full, copies) {
            return Some((p, *need));
        }
    }
    pcs.iter()
        .filter(|(_, o)| o.sharing && o.why_not.is_none())
        .filter_map(|(p, o)| Some((p, o, share_of(need, &o.limit, flexible)?)))
        .filter(|(_, o, n)| fits(n, &o.free))
        .max_by_key(|(p, o, n)| (n.threads, n.ram_mib, 2 - far(p), copies.contains(p), o.free.threads, std::cmp::Reverse((*p).clone())))
        .map(|(p, _, n)| (p.clone(), n))
}
fn size(p: &Power, need: &Power) -> String {
    let mut s = format!("{} threads, {} MiB RAM", p.threads, p.ram_mib);
    for (n, v, what) in [(need.vram_mib, p.vram_mib, "graphics memory"), (need.disk_mib, p.disk_mib, "disk")] {
        if n > 0 {
            s += &format!(", {v} MiB {what}");
        }
    }
    s
}

/// The job takes something along that the owner of the other PC could read.
fn private(spec: &JobSpec) -> bool {
    spec.project.is_some() || spec.tool.is_some()
}

impl State {
    pub fn new_job(&mut self, n: NewJob) -> Result<JobId> {
        if !self.meta.borrow {
            return Err(PsError::NotReady("\"Use power\" is off on this PC".into()));
        }
        if self.jobs.values().filter(|j| j.phase != Phase::Ended).count() >= 500 {
            return Err(PsError::NoRoom("Too many open jobs".into()));
        }
        if let Some(p) = &n.project {
            let p = self.projects.get(p).ok_or_else(|| PsError::NotFound("This project does not exist".into()))?;
            if !p.path.is_dir() {
                return Err(PsError::NotFound("The project folder is gone".into()));
            }
        }
        if n.sharer.as_ref().is_some_and(|s| !self.sharers().contains(s)) {
            return Err(PsError::NotFound("This PC is not in a group with you".into()));
        }
        let mut need = n.need.unwrap_or_else(|| default_need(n.kind));
        if n.need.is_none() {
            need.vram_mib = lendable_vram(need.vram_mib);
        }
        let name = match clean_name(&n.name, 100) {
            s if s.is_empty() => clean_name(n.argv.first().map_or("Job", |a| a), 100),
            s => s,
        };
        let spec = JobSpec {
            id: JobId(new_id()),
            name,
            kind: n.kind,
            need,
            argv: n.argv,
            env: vec![],
            cwd: n.cwd.replace('\\', "/").trim_matches('/').into(),
            project: n.project,
            interactive: n.interactive,
            tool: n.tool,
            ports: n.ports,
        };
        crate::sharer::check_spec(&spec)?;
        if private(&spec) {
            let to: Vec<PeerId> = self.sharers().into_iter().filter(|p| n.sharer.as_ref().is_none_or(|w| w == p)).collect();
            if !to.is_empty() && !to.iter().any(|p| self.agreed(p)) {
                return Err(PsError::NotAllowed(self.ask_first(&to[0])));
            }
        }
        let now = self.now();
        let id = spec.id.clone();
        let mut job = Job {
            spec,
            created: now,
            started: None,
            ended: None,
            want: n.sharer,
            sharer: None,
            state: JobState::Waiting { reason: "Looking for a PC".into() },
            phase: Phase::Waiting,
            sent_mb: 0.0,
            changed: 0,
            parent: None,
            frames: None,
            tries: 0,
            stop: false,
            outcome: None,
            lost: false,
            local: false,
            with_client: n.client.is_some(),
            start_sent: false,
            cpu_secs: 0.0,
            cpu_counted: 0.0,
            usual: n.need.is_none().then_some(need),
            live: LiveJob { client: n.client, ..Default::default() },
        };
        if n.client.is_some() {
            // Somebody waits at a command line: say no at once instead of queueing.
            self.pick(&job).map_err(|(why, busy)| if busy { PsError::NoRoom(why) } else { PsError::NotReachable(why) })?;
        }
        let mut parts = vec![];
        if let Some(f) = n.frames {
            if f.last < f.first || f.last - f.first >= MAX_FRAMES {
                return bad("The frame numbers are not right");
            }
            let argv = &job.spec.argv;
            let single = !argv.iter().any(|a| a.contains("{first}")) && argv.iter().any(|a| a.contains("{frame}"));
            if single && f.last - f.first >= 500 {
                return bad("With {frame} at most 500 frames are possible. Use {first} and {last}");
            }
            for r in split_frames(f.first, f.last, self.peers.values().filter(|p| p.offer.sharing).count(), single) {
                let mut part = job.clone();
                part.spec.id = JobId(new_id());
                part.spec.argv = frame_argv(argv, r.0, r.1)?;
                part.spec.name = format!("{} ({}-{})", job.spec.name, r.0, r.1);
                (part.parent, part.frames) = (Some(id.clone()), Some(r));
                parts.push(part);
            }
            job.frames = Some((f.first, f.last));
        }
        for j in std::iter::once(job).chain(parts) {
            let id = j.spec.id.clone();
            self.jobs.insert(id.clone(), j);
            self.save_job(&id)?;
        }
        Ok(id)
    }

    fn ask_first(&self, p: &PeerId) -> String {
        let pc = self.pc_name(p);
        format!("Not sent yet: the owner of \"{pc}\" can read what you send there, the files of the project and the sign-in of an AI agent. Say once that this is all right: in the Corevoy window, or with: voy trust \"{pc}\"")
    }

    /// The best PC for a job now and what the job gets there, or why there is none.
    /// True = there are PCs, but no room.
    fn pick(&self, job: &Job) -> std::result::Result<(PeerId, Power), (String, bool)> {
        let now = self.steady();
        let flexible = job.usual.is_some();
        let mut need = job.usual.unwrap_or(job.spec.need);
        if need.vram_mib > lendable_vram(need.vram_mib) {
            // A job from an older version.
            return Err((NO_GPU.into(), true));
        }
        let mut all = self.sharers();
        if let Some(w) = &job.want {
            all.retain(|p| p == w);
        }
        if all.is_empty() {
            return Err(("No other PC is in a group with you yet".into(), false));
        }
        // Only a PC whose owner may read it gets files or an AI sign-in.
        let mut ask = None;
        if private(&job.spec) {
            let (yes, no): (Vec<_>, Vec<_>) = all.into_iter().partition(|p| self.agreed(p));
            ask = no.iter().find(|p| self.peers.get(p).is_some_and(|x| x.online && x.offer.sharing)).or(no.first().filter(|_| yes.is_empty())).map(|p| self.ask_first(p));
            all = yes;
        }
        let ask = |why: String| ask.clone().unwrap_or(why);
        let on: Vec<(&PeerId, &Peer)> = all.iter().filter_map(|p| Some((p, self.peers.get(p)?))).filter(|(_, x)| x.online).collect();
        if on.is_empty() {
            return Err((ask("No PC that shares power is on".into()), false));
        }
        let sharing: Vec<_> = on.iter().filter(|(_, x)| x.offer.sharing).collect();
        if sharing.is_empty() {
            // A PC that lends, but not at this moment, says more than one that never lends.
            let mut on = on;
            on.sort_by_key(|(_, x)| x.offer.why_not.as_deref() == Some(crate::state::NOT_LENDING));
            let why = on.iter().find_map(|(p, x)| Some(match x.clock_diff {
                Some(d) => crate::clock::differ(&self.pc_name(p), d),
                None => format!("{}: {}", self.pc_name(p), x.offer.why_not.as_ref()?),
            }));
            return Err((ask(why.unwrap_or_else(|| "No PC shares power now".into())), false));
        }
        if flexible {
            // The most graphics memory that is lent; none at all: the processor does the work.
            need.vram_mib = need.vram_mib.min(sharing.iter().map(|(_, x)| x.offer.limit.vram_mib).max().unwrap_or(0));
        }
        if !sharing.iter().any(|(_, x)| share_of(&need, &x.offer.limit, flexible).is_some()) {
            let most = sharing.iter().max_by_key(|(_, x)| (x.offer.limit.threads, x.offer.limit.ram_mib));
            let lent = most.map_or_else(String::new, |(p, x)| format!("{} lends {}", self.pc_name(p), size(&x.offer.limit, &need)));
            let asked = size(&if flexible { at_most(&need, &LEAST) } else { need }, &need);
            return Err((format!("This job needs more power than any PC lends. It needs {asked}. {lent}"), true));
        }
        // A PC that just could not take the job is left out for a moment: then its reason is shown.
        let busy = job.live.last_no.clone().filter(|_| sharing.iter().any(|(_, x)| x.avoid_until > now)).unwrap_or_else(|| {
            let turn = sharing.iter().filter(|(_, x)| share_of(&need, &x.offer.limit, flexible).is_some()).find_map(|(p, x)| Some((p, x.turn.as_ref()?)));
            turn.map_or(BUSY.into(), |(p, t)| format!("{BUSY}. {}: {t}", self.pc_name(p)))
        });
        let offers: Vec<(PeerId, Offer)> = sharing
            .iter()
            .filter(|(_, x)| x.avoid_until <= now)
            .map(|(p, x)| {
                let mut o = x.offer.clone();
                x.placing.iter().for_each(|(_, n)| o.free = sub(&o.free, n));
                ((*p).clone(), o)
            })
            .collect();
        let copies: Vec<PeerId> = job
            .spec
            .project
            .as_ref()
            .and_then(|p| self.projects.get(p))
            .map(|p| p.copies.iter().map(|c| c.0.clone()).collect())
            .unwrap_or_default();
        // `why_not` beside `sharing` is only a note (Windows wants to restart soon): such a PC is
        // the last choice, but better than none.
        let any: Vec<(PeerId, Offer)> = offers.iter().map(|(p, o)| (p.clone(), Offer { why_not: None, ..o.clone() })).collect();
        let far = |p: &PeerId| self.peers.get(p).and_then(|x| x.link).map_or(2, |l| if l.near { 0 } else { 1 + u8::from(l.relay) });
        choose(&need, flexible, &offers, &copies, far).or_else(|| choose(&need, flexible, &any, &copies, far)).ok_or((busy, true))
    }

    /// What to tell the PCs about jobs that wait for them, so that they can divide fairly.
    fn waiting_news(&mut self) -> Vec<(PeerId, Option<Power>, u32)> {
        let now = self.steady();
        let mut waiting: Vec<&Job> = self.jobs.values().filter(|j| j.phase == Phase::Waiting && !j.is_parent() && !j.live.busy && !j.stop).collect();
        waiting.sort_by_key(|j| (j.created, j.frames));
        let mut news = vec![];
        for p in self.sharers() {
            let Some(x) = self.peers.get(&p).filter(|x| x.online && crate::parts::since(&x.version, (0, 1, 7))) else { continue };
            let sizes: Vec<Power> = waiting
                .iter()
                .filter(|j| x.offer.sharing && j.want.as_ref().is_none_or(|w| *w == p) && (!private(&j.spec) || self.agreed(&p)))
                .filter_map(|j| share_of(&Power { vram_mib: 0, ..j.usual.unwrap_or(j.spec.need) }, &x.offer.limit, j.usual.is_some()))
                .collect();
            let threads = sizes.iter().fold(0u32, |a, n| a.saturating_add(n.threads));
            match (sizes.first(), &x.told) {
                (None, Some(_)) => news.push((p, None, 0)),
                (Some(n), told) if told.is_none_or(|(a, b, at)| a != *n || b != threads || at + TELL_AGAIN <= now) => news.push((p, Some(*n), threads)),
                _ => {}
            }
        }
        for (p, next, threads) in &news {
            if let Some(x) = self.peers.get_mut(p) {
                x.told = next.map(|n| (n, *threads, now));
                if next.is_none() {
                    x.turn = None;
                }
            }
        }
        news
    }

    /// Gives waiting jobs, oldest first, to PCs with room. Returns the jobs that need a task.
    fn next_jobs(&mut self) -> Result<Vec<JobId>> {
        let now = self.now();
        let mut waiting: Vec<(Time, JobId)> =
            self.jobs.iter().filter(|(_, j)| j.phase == Phase::Waiting && !j.is_parent() && !j.live.busy).map(|(k, j)| (j.created, k.clone())).collect();
        waiting.sort_by_key(|(t, k)| (*t, self.jobs[k].frames, k.clone()));
        let mut go = vec![];
        for (_, id) in waiting {
            let picked = self.pick(&self.jobs[&id]);
            let Some(j) = self.jobs.get_mut(&id) else { continue };
            match picked {
                Ok((p, need)) => {
                    j.spec.need = need;
                    (j.phase, j.live.busy, j.sharer) = (Phase::Placing, true, Some(p.clone()));
                    j.state = JobState::Waiting { reason: "Asking the PC".into() };
                    if let Some(x) = self.peers.get_mut(&p) {
                        x.placing.push((id.clone(), need));
                    }
                    self.dirty = true;
                    self.save_job(&id)?;
                    go.push(id);
                }
                Err((message, _)) if j.live.first_no.is_some_and(|t| t.elapsed() > TRY_AGAIN) => {
                    // The command line runs it here instead of waiting.
                    let message = if j.live.faults > 0 { message } else { format!("No room on the other PC: {message}") };
                    self.end_job(&id, JobState::Failed { exit_code: None, message })?;
                }
                Err((reason, _)) => {
                    let new = JobState::Waiting { reason };
                    if j.state != new {
                        (j.state, self.dirty) = (new, true);
                    }
                }
            }
        }
        // After a restart, and jobs whose PC came back.
        let online = |p: &Option<PeerId>| p.as_ref().and_then(|p| self.peers.get(p)).is_some_and(|x| x.online);
        let open: Vec<JobId> = self
            .jobs
            .iter()
            .filter(|(_, j)| !j.live.busy && !j.is_parent())
            .filter(|(_, j)| j.live.not_before.is_none_or(|t| t <= std::time::Instant::now()))
            .filter(|(_, j)| matches!(j.phase, Phase::Running | Phase::Returning) || (j.lost && online(&j.sharer)))
            .map(|(k, _)| k.clone())
            .collect();
        for id in open {
            if let Some(j) = self.jobs.get_mut(&id) {
                if j.lost && j.local {
                    // One quiet try, see `Run::late`.
                    j.live.busy = true;
                    go.push(id);
                    continue;
                }
                if j.lost {
                    j.phase = if j.outcome.is_some() { Phase::Returning } else { Phase::Running };
                    (j.lost, j.ended, j.live.stop) = (false, None, Default::default());
                    j.state = if j.outcome.is_some() { JobState::Returning } else { JobState::Running };
                }
                // Also after a restart: what the user stopped is stopped there too.
                if j.stop {
                    j.live.stop.cancel();
                }
                j.live.busy = true;
                self.dirty = true;
                go.push(id);
            }
        }
        // A PC that never came back: stop hoping after 7 days.
        for j in self.jobs.values_mut().filter(|j| j.lost && j.ended.unwrap_or(now) + 7 * DAY < now) {
            j.lost = false;
        }
        Ok(go)
    }

    /// The PC answered that the program was started.
    pub fn is_running(&mut self, id: &JobId) -> Result<()> {
        match self.jobs.get_mut(id).filter(|j| j.phase == Phase::Running && j.state != JobState::Running) {
            Some(j) => j.state = JobState::Running,
            None => return Ok(()),
        }
        self.dirty = true;
        self.save_job(id)
    }
    pub fn stop_job(&mut self, id: &JobId) -> Result<()> {
        let j = self.jobs.get_mut(id).ok_or_else(|| PsError::NotFound("This job does not exist".into()))?;
        if j.phase == Phase::Ended && !j.lost {
            return Ok(());
        }
        if j.lost && j.local {
            // Only the files were still to come. The user does not want them.
            (j.lost, j.local, self.dirty) = (false, false, true);
            return self.save_job(id);
        }
        j.stop = true;
        j.live.stop.cancel();
        let waiting = j.phase == Phase::Waiting && !j.live.busy;
        let parent = j.is_parent();
        self.save_job(id)?;
        if parent {
            let parts: Vec<JobId> = self.parts(id).iter().map(|c| c.spec.id.clone()).collect();
            for p in parts {
                self.stop_job(&p)?;
            }
            self.render_step(id, false)
        } else if waiting {
            self.end_job(id, JobState::Stopped { message: "You stopped it before it started".into() })
        } else {
            Ok(())
        }
    }
    /// The program that waited for these jobs is gone. What ended already still brings its files.
    pub fn client_gone(&mut self, client: u64) -> Result<()> {
        self.direct_client_gone(client);
        let mine: Vec<JobId> =
            self.jobs.iter().filter(|(_, j)| j.live.client == Some(client) && !matches!(j.phase, Phase::Returning | Phase::Ended)).map(|(k, _)| k.clone()).collect();
        mine.iter().try_for_each(|id| self.stop_job(id))
    }

    /// The last word about one of my jobs. Files are back already.
    pub fn end_job(&mut self, id: &JobId, state: JobState) -> Result<()> {
        let now = self.now();
        let Some(j) = self.jobs.get_mut(id) else { return Ok(()) };
        // Once, and only what really ran there.
        let count = j.phase != Phase::Ended && j.started.is_some() && !j.local;
        (j.state, j.phase, j.ended) = (state, Phase::Ended, Some(now));
        (j.live.busy, j.live.reconnecting, j.live.input) = (false, false, None);
        j.live.ports.clear();
        let (state, sharer, project, cpu, parent) = (j.state.clone(), j.sharer.clone(), j.spec.project.clone(), (j.cpu_secs - j.cpu_counted).max(0.0), j.parent.clone());
        j.cpu_counted = j.cpu_counted.max(j.cpu_secs);
        self.dirty = true;
        self.save_job(id)?;
        self.not_placing(id);
        if let Some(p) = sharer.as_ref().filter(|_| count) {
            self.count_use(p, false, &state, cpu)?;
        }
        if let Some(p) = project.as_ref().and_then(|p| self.projects.get_mut(p)) {
            let day = now / DAY;
            match p.cpu_days.iter_mut().find(|(d, _)| *d == day) {
                Some(x) => x.1 += cpu,
                None => p.cpu_days.push((day, cpu)),
            }
            p.cpu_days.retain(|(d, _)| d + 14 > day);
            p.last_run = Some(now);
        }
        if let Some(p) = &project {
            self.save_project(p)?;
        }
        let on = sharer.map(|p| format!("on {}. ", self.pc_name(&p))).unwrap_or_default();
        let (what, ok, detail) = match &state {
            JobState::Done { exit_code } => ("Job finished", *exit_code == 0, format!("Exit code {exit_code}")),
            JobState::Failed { exit_code, .. } => ("Job failed", false, exit_code.map(|c| format!("Exit code {c}")).unwrap_or_default()),
            JobState::Stopped { message } => ("Job stopped", true, message.clone()),
            _ => ("Job ended", true, String::new()),
        };
        self.log_me(Kind::Job, what, &format!("{on}{detail}"), ok, Some(id))?;
        match parent {
            Some(p) => self.render_step(&p, false),
            None => {
                let name = &self.jobs[id].spec.name;
                match &state {
                    JobState::Done { exit_code: 0 } => self.notice(&format!("{name} is ready"), true),
                    JobState::Done { exit_code } => self.notice(&format!("{name} ended with exit code {exit_code}"), false),
                    JobState::Failed { message, .. } | JobState::Stopped { message } => self.notice(&format!("{name}: {message}"), false),
                    _ => {}
                }
                Ok(())
            }
        }
    }
    pub fn not_placing(&mut self, id: &JobId) {
        self.peers.values_mut().for_each(|x| x.placing.retain(|(j, _)| j != id));
    }

    /// After a part of a render changed: try parts again that failed before they were started, and
    /// end the whole when all are done. What may have run once is never run again by itself.
    /// `placed` = waiting parts were just looked at, so their reasons are true now.
    pub fn render_step(&mut self, parent: &JobId, placed: bool) -> Result<()> {
        let Some(whole) = self.jobs.get(parent).filter(|j| j.phase != Phase::Ended) else { return Ok(()) };
        let stopping = whole.stop;
        let steady = self.steady();
        let failed: Vec<JobId> = self
            .parts(parent)
            .iter()
            .filter(|c| c.phase == Phase::Ended && !matches!(c.state, JobState::Done { exit_code: 0 }) && c.tries < RENDER_TRIES && !c.stop && !c.start_sent)
            .map(|c| c.spec.id.clone())
            .collect();
        for id in failed.into_iter().filter(|_| !stopping) {
            // A new number: the PC that failed knows the old one as ended.
            let Some(old) = self.jobs.remove(&id) else { continue };
            self.store.del("job", &id.0)?;
            self.store.del_blob(&base_key(&id))?;
            if let Some(x) = old.sharer.as_ref().and_then(|p| self.peers.get_mut(p)) {
                x.avoid_until = steady + 5;
            }
            let new = JobId(new_id());
            let mut j = Job {
                sharer: None,
                state: JobState::Waiting { reason: "This part is tried again".into() },
                phase: Phase::Waiting,
                started: None,
                ended: None,
                outcome: None,
                lost: false,
                local: false,
                cpu_secs: 0.0,
                cpu_counted: 0.0,
                tries: old.tries + 1,
                live: LiveJob::default(),
                ..old
            };
            j.spec.id = new.clone();
            self.jobs.insert(new.clone(), j);
            self.save_job(&new)?;
        }
        let parts = self.parts(parent);
        let open = parts.iter().any(|c| c.phase != Phase::Ended);
        let started = parts.iter().filter_map(|c| c.started).min();
        // Between two parts it still runs; when no PC takes the next part, the reason is shown.
        let moving = parts.iter().any(|c| c.phase != Phase::Ended && !matches!(c.state, JobState::Waiting { .. })) || (started.is_some() && !placed);
        let waiting = parts.iter().find_map(|c| if let JobState::Waiting { reason } = &c.state { Some(reason.clone()) } else { None });
        let bad_parts = parts.iter().filter(|c| !matches!(c.state, JobState::Done { exit_code: 0 })).count();
        if open {
            let state = match (moving, waiting) {
                (false, Some(reason)) => JobState::Waiting { reason },
                _ => JobState::Running,
            };
            if let Some(j) = self.jobs.get_mut(parent).filter(|j| j.state != state || j.started != started) {
                (j.started, j.state, self.dirty) = (started, state, true);
                self.save_job(parent)?;
            }
            return Ok(());
        }
        let end = match (stopping, bad_parts) {
            (_, 0) => JobState::Done { exit_code: 0 },
            (true, _) => JobState::Stopped { message: "You stopped it. Finished pictures were kept".into() },
            (false, n) => JobState::Failed { exit_code: None, message: format!("{n} parts could not be rendered") },
        };
        self.end_job(parent, end)
    }

    /// Not by itself after a cut: the agent would work and cost while nobody looks.
    pub fn go_on(&mut self, id: &JobId) -> Result<JobId> {
        let j = self.jobs.get(id).ok_or_else(|| PsError::NotFound("This job does not exist".into()))?;
        let (Some(tool), true, Phase::Ended, Some(there)) = (j.spec.tool, j.spec.interactive, j.phase, j.sharer.clone()) else {
            return bad("Only an AI agent that ended can go on");
        };
        if !self.sharers().contains(&there) {
            return Err(PsError::NotReachable("The conversation is on a PC that is not in a group with you any more".into()));
        }
        let new = self.rerun(id)?;
        if let Some(j) = self.jobs.get_mut(&new) {
            // The conversation lies in the space on that PC, nowhere else.
            (j.spec.argv, j.want) = (tool.argv(true), Some(there));
        }
        self.save_job(&new)?;
        Ok(new)
    }

    pub fn rerun(&mut self, id: &JobId) -> Result<JobId> {
        let j = self.jobs.get(id).ok_or_else(|| PsError::NotFound("This job does not exist".into()))?;
        let n = NewJob {
            name: j.spec.name.clone(),
            kind: j.spec.kind,
            project: j.spec.project.clone(),
            // "From the beginning", also when that one had opened an old conversation.
            argv: j.spec.tool.filter(|t| j.spec.argv == t.argv(true)).map_or_else(|| j.spec.argv.clone(), |t| t.argv(false)),
            cwd: j.spec.cwd.clone(),
            need: j.usual.is_none().then_some(j.spec.need),
            // The PC that failed may be off: only a wish of the user counts.
            sharer: j.want.clone().filter(|p| self.sharers().contains(p)),
            interactive: j.spec.interactive,
            tool: j.spec.tool,
            ports: j.spec.ports.clone(),
            frames: j.frames.filter(|_| j.is_parent()).map(|(first, last)| Frames { first, last }),
            client: None,
        };
        self.new_job(n)
    }
    pub fn job_input(&self, id: &JobId, f: StreamFrame) -> Result<()> {
        if let Some(tx) = self.direct_input(id) {
            return tx?.try_send(f).map_err(|_| PsError::NoRoom("The other PC does not read what you type".into()));
        }
        let j = self.jobs.get(id).ok_or_else(|| PsError::NotFound("This job does not exist".into()))?;
        let tx = j.live.input.as_ref().ok_or_else(|| PsError::NotReady("The job is not connected now".into()))?;
        tx.try_send(f).map_err(|_| PsError::NoRoom("The job does not read its input".into()))
    }
}

async fn tell_waiting(app: &Arc<App>, p: PeerId, next: Option<Power>, threads: u32) -> Result<()> {
    let r = timeout(Duration::from_secs(5), app.net()?.call(&p, PeerRequest::Waiting { next, threads })).await;
    // It is only a hint: without it the PC gives room to whoever asks first.
    let Ok(Ok(PeerReply::Turn(turn))) = r else { return Ok(()) };
    let turn = turn.map(|t| clean_name(&t, 200));
    let new = app
        .hub
        .read(move |s| {
            let Some(x) = s.peers.get_mut(&p).filter(|x| x.told.is_some() && x.turn != turn) else { return Ok(false) };
            x.turn = turn;
            Ok(true)
        })
        .await?;
    if new {
        app.jobs_wake.notify_one();
    }
    Ok(())
}

/// Hands out waiting jobs whenever something changed.
pub async fn schedule(app: Arc<App>) -> Result<()> {
    loop {
        let (go, news, waiting, soon) = app
            .hub
            .read(|s| {
                let go = s.next_jobs()?;
                let news = s.waiting_news();
                let parents: Vec<JobId> = s.jobs.iter().filter(|(_, j)| j.is_parent() && j.phase != Phase::Ended).map(|(k, _)| k.clone()).collect();
                for p in parents {
                    s.render_step(&p, true)?;
                }
                let soon = s.jobs.values().any(|j| j.phase == Phase::Waiting && j.live.first_no.is_some());
                Ok((go, news, s.jobs.values().any(|j| j.phase == Phase::Waiting), soon))
            })
            .await?;
        for id in go {
            let app2 = app.clone();
            app.spawn("job", async move { crate::runner::run(&app2, id).await });
        }
        for (p, next, threads) in news {
            let app2 = app.clone();
            app.spawn("waiting", async move { tell_waiting(&app2, p, next, threads).await });
        }
        let pause = Duration::from_millis(if soon { 300 } else if waiting { 3000 } else { 30_000 });
        let _ = timeout(pause, app.jobs_wake.notified()).await;
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    fn v(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| s.to_string()).collect()
    }
    #[test]
    fn size_follows_what_is_lent() {
        let pw = |threads, ram_mib, vram_mib| Power { threads, ram_mib, vram_mib, disk_mib: 4096 };
        let pc = |n: &str, limit: Power, free: Power| (PeerId(n.into()), Offer { sharing: true, limit, free, ..Default::default() });
        let (small, big, none) = (pw(2, 2000, 0), pw(8, 16_000, 0), pw(0, 0, 0));
        let need = pw(4, 5120, 0);
        assert_eq!(share_of(&need, &small, true), Some(small));
        assert_eq!(share_of(&need, &small, false), None);
        assert_eq!(share_of(&need, &pw(1, 511, 0), true), None, "too little to be of use");
        assert_eq!(share_of(&pw(4, 5120, 1), &big, true), None, "graphics memory is all or nothing");
        // Enough room: the usual size, also when a smaller PC comes first.
        let two = [pc("a", small, small), pc("b", big, big)];
        assert_eq!(choose(&need, true, &two, &[], |_| 0), Some((PeerId("b".into()), need)));
        // The big one is busy: less now is better than waiting, but only without a size.
        let busy = [pc("a", small, small), pc("b", big, none)];
        assert_eq!(choose(&need, true, &busy, &[], |_| 0), Some((PeerId("a".into()), small)));
        assert_eq!(choose(&need, false, &busy, &[], |_| 0), None);
        // Not even the lent part is free: wait.
        assert_eq!(choose(&need, true, &[pc("a", small, pw(1, 2000, 0))], &[], |_| 0), None);
        // Both have room: the near one, also when the other has more left. No room there: the far one.
        let (little, far) = (pw(4, 5120, 0), |p: &PeerId| if p.0 == "a" { 0 } else { 2 });
        assert_eq!(choose(&need, false, &[pc("a", little, little), pc("b", big, big)], &[], far), Some((PeerId("a".into()), need)));
        assert_eq!(choose(&need, false, &[pc("a", little, none), pc("b", big, big)], &[], far), Some((PeerId("b".into()), need)));
        // The largest of the small ones.
        let c = pw(3, 1500, 0);
        assert_eq!(choose(&need, true, &[pc("a", small, small), pc("c", c, c)], &[], |_| 0), Some((PeerId("c".into()), c)));
    }
    #[test]
    fn frames() {
        assert_eq!(split_frames(1, 10, 2, false), vec![(1, 2), (3, 4), (5, 6), (7, 8), (9, 10)]);
        assert_eq!(split_frames(5, 5, 3, false), vec![(5, 5)]);
        assert_eq!(split_frames(1, 3, 1, true).len(), 3);
        for (a, b, n) in [(1, 250, 1), (0, 6, 4), (10, 99, 7)] {
            let all: Vec<u32> = split_frames(a, b, n, false).into_iter().flat_map(|(x, y)| x..=y).collect();
            assert_eq!(all, (a..=b).collect::<Vec<_>>());
        }
        assert_eq!(frame_argv(&v(&["r", "{first}..{last}"]), 3, 9).unwrap(), v(&["r", "3..9"]));
        assert_eq!(frame_argv(&v(&["blender", "-b", "a.blend"]), 3, 9).unwrap(), v(&["blender", "-b", "a.blend", "-s", "3", "-e", "9", "-a"]));
        assert!(frame_argv(&v(&["r"]), 1, 2).is_err());
    }

    #[test]
    fn only_a_short_no_is_tried_again() {
        assert_eq!(try_again(&PsError::NoRoom(BUSY.into())), Some(TRY_AGAIN));
        assert_eq!(try_again(&PsError::NotReachable("Studio PC: The owner is using this PC".into())), Some(OWNER_AGAIN));
        for no in ["Studio PC: Sharing is off", "Studio PC: This PC runs on battery", "No PC that shares power is on"] {
            assert_eq!(try_again(&PsError::NotReachable(no.into())), None);
        }
    }
}
