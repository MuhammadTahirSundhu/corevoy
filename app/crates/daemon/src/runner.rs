//! The work on one job with the PC that gives the power: copy, start, follow the output through
//! cuts, bring the results back. Every step is written down first, so it can go on after a crash.
use crate::{
    app::{blocking, App},
    output::{Output, Utf8},
    parts::{self, Count, Sender, Source, Speed},
    state::*,
};
use ps_core::{audit::Kind, peer::*, types::*};
use ps_files::{FileMeta, Manifest};
use std::{
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering::Relaxed},
        Arc,
    },
    time::{Duration, Instant},
};
use tokio::{
    sync::mpsc,
    time::{sleep, timeout},
};
use tokio_util::sync::CancellationToken;

/// Base versions of files up to this size are kept, to join changes later.
const KEEP_BASE: u64 = 1 << 20;
const BATCH_FILES: usize = 500;
const BATCH_BYTES: u64 = 64 << 20;
/// Longest file list inside one message; a longer one follows as raw data.
pub const INLINE: usize = 512 * 1024;
pub const MAX_LIST: u64 = 64 << 20;
const LONG: Duration = Duration::from_secs(600);

/// After a space did not start so many times for a job, the job ends.
const MOST_FAULTS: u8 = 3;

/// Why a step did not work.
enum Stop {
    /// Back to the queue: no room, or the PC went away before the start.
    Again(PsError),
    /// The user stopped it.
    User,
    /// It cannot work.
    Fail(PsError),
    /// The PC cannot be reached any more.
    Lost,
    /// The files cannot come in on this PC now, for this reason. Tried again later.
    Later(String),
}
impl From<PsError> for Stop {
    fn from(e: PsError) -> Self {
        Stop::Fail(e)
    }
}
type Step<T> = std::result::Result<T, Stop>;

struct Run<'a> {
    app: &'a Arc<App>,
    id: JobId,
    spec: JobSpec,
    peer: PeerId,
    stop: CancellationToken,
}

pub async fn run(app: &Arc<App>, id: JobId) -> Result<()> {
    let i = id.clone();
    let (spec, peer, phase, stop, outcome) = app
        .hub
        .read(move |s| {
            let j = s.jobs.get(&i).ok_or_else(|| PsError::NotFound("job".into()))?;
            let peer = j.sharer.clone().ok_or_else(|| PsError::Internal("a job without a PC".into()))?;
            Ok((j.spec.clone(), peer, j.phase, j.live.stop.clone(), j.outcome.clone()))
        })
        .await?;
    let r = Run { app, id: id.clone(), spec, peer, stop };
    if let (Phase::Ended, Some(o)) = (phase, &outcome) {
        return r.late(o.clone()).await;
    }
    let end = r.all(phase, outcome).await;
    let name = r.peer.clone();
    app.hub
        .with(move |s| {
            s.not_placing(&id);
            match end {
                Ok(state) => s.end_job(&id, state),
                Err(Stop::User) => s.end_job(&id, JobState::Stopped { message: "You stopped it".into() }),
                Err(Stop::Fail(e)) => s.end_job(&id, JobState::Failed { exit_code: None, message: plain(&e) }),
                Err(Stop::Lost) => {
                    let message = format!("{} cannot be reached. If it comes back, the results are fetched", s.pc_name(&name));
                    if let Some(j) = s.jobs.get_mut(&id) {
                        j.lost = true;
                    }
                    s.end_job(&id, JobState::Stopped { message })
                }
                Err(Stop::Later(message)) => {
                    if let Some(j) = s.jobs.get_mut(&id) {
                        (j.lost, j.local) = (true, true);
                    }
                    s.end_job(&id, JobState::Stopped { message })
                }
                Err(Stop::Again(e)) => {
                    let now = s.steady();
                    let reason = plain(&e);
                    let fault = reason.starts_with(SPACE_FAULT);
                    let on = s.pc_name(&name);
                    if let Some(j) = s.jobs.get_mut(&id) {
                        (j.phase, j.sharer, j.live.busy, j.sent_mb) = (Phase::Waiting, None, false, 0.0);
                        let why = reason.clone();
                        j.live.last_no = (!matches!(e, PsError::NoRoom(_))).then(|| format!("{on}: {reason}"));
                        j.live.faults += u8::from(fault);
                        j.state = JobState::Waiting { reason };
                        // Somebody waits at a command line: tried again only for a moment, see `next_jobs`.
                        let hurry = j.with_client;
                        if hurry {
                            j.live.first_no.get_or_insert_with(Instant::now);
                        }
                        if let Some(x) = s.peers.get_mut(&name) {
                            x.avoid_until = now + if hurry { 1 } else { 3 };
                        }
                        // This does not go away by waiting, unlike a lack of room.
                        if j.live.faults >= MOST_FAULTS {
                            return s.end_job(&id, JobState::Failed { exit_code: None, message: format!("{on}: {why}") });
                        }
                        if j.live.first_no.is_some_and(|t| t.elapsed() > crate::user::TRY_AGAIN) {
                            return s.end_job(&id, JobState::Failed { exit_code: None, message: format!("No room on the other PC: {why}") });
                        }
                    }
                    s.save_job(&id)
                }
            }
        })
        .await?;
    app.jobs_wake.notify_one();
    Ok(())
}
/// The text without the kind of error in front.
fn plain(e: &PsError) -> String {
    let s = e.to_string();
    s.split_once(": ").map_or(s.clone(), |(_, m)| m.to_string())
}
fn far(e: &PsError) -> bool {
    matches!(e, PsError::NotReachable(_))
}
/// A reason that goes away: a file is open, the disk is full. The results are safe meanwhile.
fn passing(e: &PsError) -> bool {
    matches!(e, PsError::NotReady(_) | PsError::NoRoom(_))
}
fn what_to_do(e: &PsError) -> String {
    let m = plain(e);
    match m.strip_suffix(" and try again") {
        Some(m) => format!("{m}, then the files come in"),
        None => format!("{}. The files come in after that", m.trim_end_matches('.')),
    }
}

impl Run<'_> {
    async fn all(&self, phase: Phase, outcome: Option<JobState>) -> Step<JobState> {
        if phase == Phase::Placing {
            self.place().await?;
        }
        let outcome = match outcome {
            Some(o) if phase == Phase::Returning => o,
            _ => self.follow().await?,
        };
        self.collect(outcome).await
    }
    /// A job whose PC cannot be reached for this long, or whose files cannot come in here, is shown
    /// as ended. Its results are still fetched if that changes within 7 days.
    fn give_up(&self) -> Duration {
        Duration::from_secs(self.app.cfg.give_up)
    }
    async fn set(&self, f: impl FnOnce(&mut Job) + Send + 'static) -> Result<()> {
        let id = self.id.clone();
        self.app
            .hub
            .with(move |s| {
                if let Some(j) = s.jobs.get_mut(&id) {
                    f(j);
                }
                s.save_job(&id)
            })
            .await
    }
    async fn call(&self, req: PeerRequest) -> Result<PeerReply> {
        self.app.net()?.call(&self.peer, req).await
    }
    /// Runs `f` unless the user stops the job. Before the start this gives the power back.
    async fn or_stop<T>(&self, f: impl std::future::Future<Output = Step<T>>) -> Step<T> {
        tokio::select! {
            r = f => r,
            _ = self.stop.cancelled() => Err(Stop::User),
        }
    }

    // ---- before the start
    async fn place(&self) -> Step<()> {
        let mut r = self.or_stop(self.place_all()).await;
        if r.is_ok() {
            r = match self.or_stop(self.start()).await {
                // The program may run already. `follow` stops it, and asks until that is sure.
                Err(Stop::User) => return Ok(()),
                r => r,
            };
        }
        if r.is_err() {
            let _ = timeout(Duration::from_secs(5), self.call(PeerRequest::Release { job: self.id.clone() })).await;
        }
        match r {
            // Before the start nothing is lost: another PC, or later.
            Err(Stop::Fail(e @ (PsError::NoRoom(_) | PsError::NotReachable(_) | PsError::NotReady(_) | PsError::Expired(_)))) => Err(Stop::Again(e)),
            r => r,
        }
    }
    async fn place_all(&self) -> Step<()> {
        self.reserve().await?;
        if let Some(p) = self.spec.project.clone() {
            // A file that changes while it is copied: look again, at most three times.
            let mut tries = 0;
            let copy = async {
                loop {
                    match self.copy(&p).await {
                        Err(PsError::BadInput(m)) if m == CHANGED && tries < 3 => tries += 1,
                        r => break r,
                    }
                }
            };
            tokio::select! {
                r = copy => r?,
                e = self.keep_reserved() => return Err(e.into()),
            }
        }
        Ok(())
    }
    async fn start(&self) -> Step<()> {
        // Written first: if we crash now, the other PC is asked what became of it.
        let now = self.app.hub.read(|s| Ok(s.now())).await?;
        self.set(move |j| {
            j.phase = Phase::Running;
            j.started = Some(now);
            j.start_sent = true;
            j.state = JobState::Waiting { reason: "Starting".into() };
        })
        .await?;
        let sure = match self.call(PeerRequest::Start { job: self.id.clone() }).await {
            Ok(_) => true,
            // It may have arrived: `follow` asks.
            Err(e) if far(&e) => false,
            // A clear no: the sharer says these only before it asks its space, see `start_all`.
            // Only then the job may go to another PC. `start_sent` stays.
            Err(e) => {
                self.set(|j| (j.phase, j.started) = (Phase::Placing, None)).await?;
                return Err(e.into());
            }
        };
        let (id, me) = (self.id.clone(), self.peer.clone());
        self.app
            .hub
            .with(move |s| {
                // Its power stays booked here until an offer of that PC shows it, see `take_live`.
                if sure {
                    s.is_running(&id)?;
                }
                let on = s.pc_name(&me);
                s.log_me(Kind::Job, "Job started", &format!("on {on}"), true, Some(&id))
            })
            .await?;
        Ok(())
    }
    /// A reservation lasts 60 seconds. Reading a big folder can take longer, and the other PC sees
    /// nothing of it: asked for again until the files are there. Ends only when the PC says no.
    async fn keep_reserved(&self) -> PsError {
        loop {
            tokio::time::sleep(Duration::from_secs(20)).await;
            match self.call(PeerRequest::Reserve { spec: self.sent_spec() }).await {
                Err(e) if !far(&e) => return e,
                _ => {}
            }
        }
    }
    /// The job as the other PC gets it.
    fn sent_spec(&self) -> JobSpec {
        let mut spec = self.spec.clone();
        if spec.project.is_some() && !spec.interactive {
            spec.argv = ps_cli::prepare::argv(&spec.argv);
        }
        spec
    }
    async fn reserve(&self) -> Result<()> {
        let spec = self.sent_spec();
        // The very first use of a PC makes the space there and can take minutes. The same
        // request again waits for the same work.
        let mut tries = 0;
        loop {
            match self.call(PeerRequest::Reserve { spec: spec.clone() }).await {
                Ok(_) => return Ok(()),
                Err(e) if far(&e) && tries < 20 && self.app.net()?.connected(&self.peer) => {
                    tries += 1;
                    self.set(|j| j.state = JobState::Waiting { reason: "The other PC makes your space ready".into() }).await?;
                }
                Err(e) => return Err(e),
            }
        }
    }
    async fn copy(&self, project: &ProjectId) -> Result<()> {
        let app = self.app;
        let p = project.clone();
        let (root, copy_env) = app
            .hub
            .read(move |s| {
                let p = s.projects.get(&p).ok_or_else(|| PsError::NotFound("This project does not exist".into()))?;
                Ok((p.path.clone(), p.copy_env))
            })
            .await?;
        let lock = app.project_lock(project);
        let (base, all_mb) = {
            let _one = lock.lock().await;
            let (root, blobs) = (root.clone(), app.blobs.clone());
            #[cfg(feature = "fake")]
            tokio::time::sleep(Duration::from_secs(app.cfg.slow_scan)).await;
            let scan = blocking(move || {
                if !root.is_dir() {
                    return Err(PsError::NotFound("The project folder is gone".into()));
                }
                let scan = ps_files::scan(&root, copy_env, None)?;
                for (name, f) in scan.manifest.files.iter().filter(|(_, f)| f.size <= KEEP_BASE) {
                    if !blobs.has(&f.hash) {
                        blobs.put_checked(&f.hash, &read(&root, name, f)?)?;
                    }
                }
                Ok(scan)
            })
            .await?;
            let list = scan.manifest.encode()?;
            let (id, p, n) = (self.id.clone(), project.clone(), scan.manifest.files.len() as u32);
            let (bytes, has_env) = (scan.total_bytes, scan.has_env);
            let list2 = list.clone();
            app.hub
                .with(move |s| {
                    s.store.put_blob(&base_key(&id), &list2)?;
                    if let Some(x) = s.projects.get_mut(&p) {
                        (x.size_mb, x.files, x.has_env) = (bytes as f32 / 1e6, n, has_env);
                    }
                    s.save_project(&p)
                })
                .await?;
            ((scan.manifest, list), bytes as f32 / 1e6)
        };
        let (manifest, list) = base;
        self.send(&root, &manifest).await?;
        let job = self.id.clone();
        if list.len() <= INLINE {
            self.call(PeerRequest::PlaceProject { job, manifest: list }).await?;
        } else {
            let (_, mut io) = app.net()?.open(&self.peer, PeerRequest::PlaceProject { job, manifest: vec![] }).await?;
            io.send_raw(&list).await?;
            io.recv_reply(LONG).await?;
        }
        let (p, to) = (project.clone(), self.peer.clone());
        app.hub
            .with(move |s| {
                if let Some(x) = s.projects.get_mut(&p) {
                    x.copies.retain(|c| c.0 != to);
                    x.copies.push((to, all_mb));
                }
                s.save_project(&p)
            })
            .await
    }
    /// Sends what the other PC does not have, through short breaks of the connection.
    async fn send(&self, root: &Path, m: &Manifest) -> Result<()> {
        let patience = self.give_up().min(Duration::from_secs(180));
        let (total, mut good) = (AtomicU64::new(0), Instant::now());
        loop {
            let count = Count::default();
            let r = self.send_once(root, m, &total, &count).await;
            if count.raw.load(Relaxed) > 0 {
                good = Instant::now();
            }
            match r {
                Err(e) if far(&e) && good.elapsed() < patience => {
                    tracing::info!("copying goes on when the connection is back: {e}");
                    self.set(|j| (j.state, j.live.secs_left) = (JobState::Waiting { reason: "Connection lost, trying again".into() }, None)).await?;
                }
                r => return r,
            }
            // The place may have been given up meanwhile, and after a restart that PC does not know
            // the job: nothing is sent before it has said yes again.
            loop {
                sleep(Duration::from_secs(2)).await;
                match self.call(PeerRequest::Reserve { spec: self.sent_spec() }).await {
                    Ok(_) => break,
                    Err(e) if far(&e) && good.elapsed() < patience => {}
                    Err(e) => return Err(e),
                }
            }
        }
    }
    async fn send_once(&self, root: &Path, m: &Manifest, total: &AtomicU64, count: &Count) -> Result<()> {
        let mut by_hash: Vec<([u8; 32], &String, &FileMeta)> = m.files.iter().map(|(n, f)| (f.hash, n, f)).collect();
        by_hash.sort_by_key(|x| x.0);
        by_hash.dedup_by_key(|x| x.0);
        let mut todo = vec![];
        for part in by_hash.chunks(10_000) {
            let hashes: Vec<[u8; 32]> = part.iter().map(|x| x.0).collect();
            let PeerReply::Missing(miss) = self.call(PeerRequest::Missing { job: self.id.clone(), hashes }).await? else {
                return Err(PsError::BadInput("The other PC gave a wrong answer".into()));
            };
            let miss: std::collections::HashSet<[u8; 32]> = miss.into_iter().collect();
            todo.extend(part.iter().filter(|x| miss.contains(&x.0)).copied());
        }
        let left: u64 = todo.iter().map(|x| x.2.size).sum();
        let total = total.fetch_max(left, Relaxed).max(left);
        // What an earlier try has brought over already.
        let before = AtomicU64::new(total - left);
        tokio::select! {
            r = self.send_all(root, &todo, &before, count) => r?,
            e = self.tell(total, &before, count, true) => return Err(e),
        }
        self.progress(total, total, None, None).await
    }
    async fn send_all(&self, root: &Path, todo: &[([u8; 32], &String, &FileMeta)], before: &AtomicU64, count: &Count) -> Result<()> {
        let parts = self.in_parts().await?;
        for batch in batches(todo, |x| x.2.size) {
            let job = self.id.clone();
            let req = if parts {
                PeerRequest::PutParts { job, files: batch.iter().map(|x| (x.0, x.2.size)).collect() }
            } else {
                PeerRequest::PutBlobs { job, hashes: batch.iter().map(|x| x.0).collect() }
            };
            let (first, mut io) = self.app.net()?.open(&self.peer, req).await?;
            let load = |name: &String, f: &FileMeta| {
                let (root, name, f) = (root.to_path_buf(), name.clone(), f.clone());
                blocking(move || read(&root, &name, &f))
            };
            if !parts {
                for (_, name, f) in batch {
                    let _hold = self.app.hold_memory(f.size).await?;
                    io.send_raw(&load(name, f).await?).await?;
                    count.raw.fetch_add(f.size, Relaxed);
                    count.wire.fetch_add(f.size, Relaxed);
                }
                io.recv_reply(LONG).await?;
                continue;
            }
            let have = match first {
                PeerReply::Have(v) if v.len() == batch.len() && v.iter().zip(batch).all(|(n, x)| *n <= x.2.size) => v,
                _ => return Err(PsError::BadInput("The other PC gave a wrong answer".into())),
            };
            before.fetch_add(have.iter().sum(), Relaxed);
            let mut out = Sender::new(&mut io, count, true);
            for ((_, name, f), from) in batch.iter().zip(have) {
                let hold = self.app.hold_memory(f.size).await?;
                let src = self.app.parts.source(load(name, f).await?).await?;
                // What waits on the disk needs no memory.
                let _hold = matches!(src, Source::Memory(_)).then_some(hold);
                out.add(src, from).await?;
            }
            out.finish().await?;
        }
        Ok(())
    }
    /// Does the other PC know how to take files in pieces?
    async fn in_parts(&self) -> Result<bool> {
        let p = self.peer.clone();
        self.app.hub.read(move |s| Ok(s.peers.get(&p).is_some_and(|x| parts::can(&x.version)))).await
    }
    /// Shows how far the copy is. Ends only with an error.
    async fn tell(&self, total: u64, before: &AtomicU64, count: &Count, sending: bool) -> PsError {
        let mut speed = Speed::default();
        loop {
            let sent = (before.load(Relaxed) + count.raw.load(Relaxed)).min(total);
            let (left, mbit) = speed.now(Instant::now(), count, total - sent);
            let r = if sending { self.progress(sent, total, left, mbit).await } else { self.speed(left, mbit).await };
            if let Err(e) = r {
                return e;
            }
            sleep(Duration::from_millis(400)).await;
        }
    }
    async fn progress(&self, sent: u64, total: u64, left: Option<u32>, mbit: Option<f32>) -> Result<()> {
        let id = self.id.clone();
        self.app
            .hub
            .with(move |s| {
                if let Some(j) = s.jobs.get_mut(&id) {
                    j.sent_mb = sent as f32 / 1e6;
                    j.state = JobState::Copying { sent_mb: sent / 1_000_000, total_mb: total.div_ceil(1_000_000) };
                }
                Ok(())
            })
            .await?;
        self.speed(left, mbit).await
    }
    async fn speed(&self, left: Option<u32>, mbit: Option<f32>) -> Result<()> {
        let (id, p) = (self.id.clone(), self.peer.clone());
        self.app
            .hub
            .read(move |s| {
                if let Some(j) = s.jobs.get_mut(&id).filter(|j| j.live.secs_left != left) {
                    j.live.secs_left = left;
                    s.dirty = true;
                }
                if let (Some(m), Some(x)) = (mbit, s.peers.get_mut(&p)) {
                    x.mbit = Some(m);
                    s.dirty = true;
                }
                Ok(())
            })
            .await
    }

    // ---- while it runs
    async fn status(&self) -> Result<JobState> {
        match self.call(PeerRequest::JobStatus { job: self.id.clone() }).await? {
            PeerReply::Status(s) => Ok(s),
            _ => Err(PsError::BadInput("The other PC gave a wrong answer".into())),
        }
    }
    /// Shows the output until the program ends, also through cuts and restarts of both sides.
    async fn follow(&self) -> Step<JobState> {
        let app = self.app;
        let (data, id) = (app.cfg.data.clone(), self.id.clone());
        let mut out = Follow { file: blocking(move || Output::open(&data, &id)).await?, out: Utf8::default(), err: Utf8::default() };
        let (tx, mut input) = mpsc::channel(256);
        // After a restart the text so far comes from the file, so nothing is missing in front.
        let (data, id) = (app.cfg.data.clone(), self.id.clone());
        let so_far = blocking(move || Ok(crate::output::tail(&data, &id, 64 * 1024))).await?;
        self.set(move |j| (j.live.input, j.live.tail) = (Some(tx), so_far)).await?;
        let mut tunnels: Vec<ps_net::Tunnel> = vec![];
        let (mut cut_at, mut pause, mut asked) = (None::<Instant>, 0u64, false);
        // Looks at an ended job that brought no new output, and where the output stood.
        let (mut empty, mut stood) = (0, 0);
        loop {
            if self.stop.is_cancelled() && !asked {
                match self.call(PeerRequest::Stop { job: self.id.clone() }).await {
                    Ok(_) | Err(PsError::NotFound(_)) => asked = true,
                    Err(e) => tracing::info!("the job is not stopped yet, asked again: {e}"),
                }
            }
            if tunnels.is_empty() && !self.spec.ports.is_empty() {
                tunnels = self.open_ports().await?;
            }
            let from = out.file.offset();
            let r = match app.net()?.open(&self.peer, PeerRequest::Attach { job: self.id.clone(), from }).await {
                Ok((_, io)) => {
                    (cut_at, pause) = (None, 0);
                    self.mark(false).await?;
                    let id = self.id.clone();
                    app.hub.read(move |s| s.is_running(&id)).await?;
                    Ok(self.read(io, &mut out, &mut input, asked).await?)
                }
                Err(e) => Err(e),
            };
            // The stream ended or could not be opened. The sharer has the last word.
            match self.status().await {
                // It ended while the line was cut: the last part of its output is still there.
                Ok(s) if s.ended() && self.more(&s, &r) && empty < 5 => {
                    let at = out.file.offset();
                    empty = if at > stood { 0 } else { empty + 1 };
                    stood = at;
                    tracing::info!("the job ended, the rest of its output is fetched from {at}");
                }
                Ok(s) if s.ended() => {
                    if self.more(&s, &r) {
                        self.show("\n[Corevoy: the last part of the output could not be fetched]\n".into(), true).await?;
                    }
                    let rest = [(out.out.end(), false), (out.err.end(), true)];
                    for (text, err) in rest {
                        self.show(text, err).await?;
                    }
                    return Ok(match (s, self.stop.is_cancelled()) {
                        (JobState::Stopped { .. } | JobState::Failed { exit_code: None, .. }, true) => JobState::Stopped { message: "You stopped it".into() },
                        (JobState::Done { exit_code: ps_cli::prepare::EXIT_NOT_PREPARED } | JobState::Failed { exit_code: Some(ps_cli::prepare::EXIT_NOT_PREPARED), .. }, _) => {
                            JobState::Failed { exit_code: Some(ps_cli::prepare::EXIT_NOT_PREPARED), message: "Preparing the project failed. See the output".into() }
                        }
                        (s, _) => s,
                    });
                }
                Ok(JobState::Waiting { .. }) if self.stop.is_cancelled() => {}
                Ok(JobState::Waiting { .. }) => {
                    // The Start never arrived.
                    if let Err(e) = self.call(PeerRequest::Start { job: self.id.clone() }).await {
                        if !far(&e) {
                            return Err(Stop::Fail(e));
                        }
                    }
                }
                Ok(_) => {
                    if let Err(e) = &r {
                        tracing::info!("job goes on, but its output cannot be read: {e}");
                    }
                }
                // It was stopped before the Start arrived.
                Err(PsError::NotFound(_)) if self.stop.is_cancelled() => return Err(Stop::User),
                Err(PsError::NotFound(_)) => {
                    return Err(Stop::Fail(PsError::NotFound("The other PC does not know this job any more. Start it again".into())));
                }
                Err(PsError::NotAllowed(m) | PsError::Expired(m)) => return Err(Stop::Fail(PsError::NotAllowed(m))),
                Err(_) => {
                    let since = *cut_at.get_or_insert_with(Instant::now);
                    self.mark(true).await?;
                    if since.elapsed() > self.give_up() || (self.stop.is_cancelled() && since.elapsed() > Duration::from_secs(20)) {
                        return Err(Stop::Lost);
                    }
                }
            }
            pause = (pause * 2).clamp(1, 5);
            if self.stop.is_cancelled() {
                sleep(Duration::from_secs(1)).await;
            } else {
                let _ = timeout(Duration::from_secs(pause), self.stop.cancelled()).await;
            }
        }
    }
    /// Is there more output of this ended job than the last look (`r`: up to its end?) brought?
    fn more(&self, s: &JobState, r: &Result<bool>) -> bool {
        !self.stop.is_cancelled()
            && match r {
                Ok(whole) => !whole,
                // A job that never ran has no output, and the other PC says so.
                Err(e) => far(e) || matches!(s, JobState::Done { .. }),
            }
    }
    async fn mark(&self, reconnecting: bool) -> Result<()> {
        let id = self.id.clone();
        self.app
            .hub
            .read(move |s| {
                if let Some(j) = s.jobs.get_mut(&id).filter(|j| j.live.reconnecting != reconnecting) {
                    j.live.reconnecting = reconnecting;
                    s.dirty = true;
                }
                Ok(())
            })
            .await
    }
    async fn open_ports(&self) -> Result<Vec<ps_net::Tunnel>> {
        let mut v = vec![];
        let mut ports = vec![];
        for p in &self.spec.ports {
            let t = self.app.net()?.tunnel(&self.peer, &self.id, *p).await?;
            ports.push((t.local_port, *p));
            v.push(t);
        }
        self.set(move |j| j.live.ports = ports).await?;
        Ok(v)
    }
    /// Reads one open stream until it ends. True: up to the end of the job, so nothing is missing.
    async fn read(&self, io: ps_net::PeerIo, out: &mut Follow, input: &mut mpsc::Receiver<StreamFrame>, asked: bool) -> Result<bool> {
        let mut f = io.frames();
        // Nobody types into this job: a program that reads its input must see the end of it.
        if !self.spec.interactive {
            let _ = timeout(Duration::from_secs(10), f.tx.send(StreamFrame::InEnd)).await;
        }
        loop {
            let frame = tokio::select! {
                x = f.rx.recv() => match x { Some(x) => x, None => return Ok(false) },
                Some(x) = input.recv() => {
                    // The program may be busy: wait for it, but not for ever.
                    let _ = timeout(Duration::from_secs(10), f.tx.send(x)).await;
                    continue;
                }
                _ = self.stop.cancelled(), if !asked => return Ok(false),
            };
            match frame {
                StreamFrame::Out(b) => {
                    out.file.add(&b)?;
                    let text = out.out.push(&b);
                    self.show(text, false).await?;
                }
                StreamFrame::Err(b) => {
                    out.file.add(&b)?;
                    let text = out.err.push(&b);
                    self.show(text, true).await?;
                }
                StreamFrame::Skipped(n) => {
                    out.file.skip(n)?;
                    self.show(format!("\n[Corevoy: {n} bytes of older output are no longer there]\n"), false).await?;
                }
                StreamFrame::Exit(_) => return Ok(true),
                StreamFrame::State(s) if s.ended() => return Ok(true),
                _ => {}
            }
        }
    }
    /// To the windows, in order. Slows down for a slow reader, and drops it if it stands still.
    async fn show(&self, text: String, err: bool) -> Result<()> {
        if text.is_empty() {
            return Ok(());
        }
        let id = self.id.clone();
        let mut ok = self.app.hub.read(move |s| Ok(s.output(&id, text, err))).await?;
        let start = Instant::now();
        while !ok {
            sleep(Duration::from_millis(20)).await;
            let late = start.elapsed() > Duration::from_secs(10);
            ok = self
                .app
                .hub
                .read(move |s| {
                    if late {
                        s.drop_slow();
                    }
                    Ok(late || !s.clients.values().any(|c| c.subscribed && c.slow()))
                })
                .await?;
        }
        Ok(())
    }

    // ---- after it ended
    async fn collect(&self, mut outcome: JobState) -> Step<JobState> {
        let o = outcome.clone();
        let project = self.spec.project.clone();
        if let Some(project) = project {
            // A stop until here meant the program. From now on it means: do not wait for the files.
            let stop = CancellationToken::new();
            let stop2 = stop.clone();
            self.set(move |j| {
                (j.phase, j.outcome, j.state) = (Phase::Returning, Some(o), JobState::Returning);
                (j.live.input, j.live.stop, j.stop) = (None, stop2, false);
            })
            .await?;
            let start = Instant::now();
            loop {
                match self.bring(&project).await {
                    Ok(()) => break,
                    Err(e) if far(&e) => {
                        self.mark(true).await?;
                        if start.elapsed() > self.give_up() || stop.is_cancelled() {
                            return Err(Stop::Lost);
                        }
                        let _ = timeout(Duration::from_secs(3), stop.cancelled()).await;
                    }
                    Err(e) if passing(&e) => {
                        if stop.is_cancelled() {
                            outcome = JobState::Stopped { message: format!("You stopped waiting for the changed files. {}", plain(&e)) };
                            break;
                        }
                        let reason = what_to_do(&e);
                        if start.elapsed() > self.give_up() {
                            return Err(Stop::Later(reason));
                        }
                        self.mark(false).await?;
                        let new = JobState::Waiting { reason };
                        self.set(move |j| j.state = new).await?;
                        let _ = timeout(Duration::from_secs(5), stop.cancelled()).await;
                    }
                    // Access was taken away: the exit code is known, the files stay there.
                    Err(e) => {
                        tracing::warn!("results could not be fetched: {e}");
                        return Ok(no_files(&outcome, &e));
                    }
                }
            }
        }
        self.release().await;
        Ok(outcome)
    }
    /// The results are not needed there any more.
    async fn release(&self) {
        let _ = timeout(Duration::from_secs(10), self.call(PeerRequest::Release { job: self.id.clone() })).await;
        let (app, peer) = (self.app.clone(), self.peer.clone());
        self.app.spawn("compare logs", async move { crate::upkeep::compare_log(&app, &peer).await });
    }
    /// One more quiet try for a job that ended with `Stop::Later`. It shows its reason until then.
    async fn late(&self, outcome: JobState) -> Result<()> {
        let r = match &self.spec.project {
            Some(p) => self.bring(p).await,
            None => Ok(()),
        };
        let again = r.as_ref().is_err_and(|e| far(e) || passing(e));
        if !again {
            self.release().await;
        }
        let (id, wait) = (self.id.clone(), Duration::from_secs((self.app.cfg.give_up / 10).max(1)));
        self.app
            .hub
            .with(move |s| {
                let Some(j) = s.jobs.get_mut(&id) else { return Ok(()) };
                if again {
                    (j.live.busy, j.live.not_before) = (false, Some(Instant::now() + wait));
                    return Ok(());
                }
                (j.lost, j.local) = (false, false);
                let end = if let Err(e) = r { no_files(&outcome, &e) } else { outcome };
                s.end_job(&id, end)
            })
            .await
    }
    async fn list(&self) -> Result<Manifest> {
        let (r, mut io) = self.app.net()?.open(&self.peer, PeerRequest::ResultManifest { job: self.id.clone() }).await?;
        let list = match r {
            PeerReply::Manifest(v) if !v.is_empty() => v,
            PeerReply::Manifest(_) => io.recv_raw(MAX_LIST).await?,
            _ => return Err(PsError::BadInput("The other PC gave a wrong answer".into())),
        };
        blocking(move || Manifest::decode(&list)).await
    }
    /// Changed files, into the store of this PC.
    async fn fetch(&self, need: &[([u8; 32], u64)], before: &AtomicU64, count: &Count) -> Result<()> {
        let app = self.app;
        let store = |hash, data: Vec<u8>| {
            let blobs = app.blobs.clone();
            blocking(move || blobs.put_checked(&hash, &data))
        };
        if self.in_parts().await? {
            let turn = app.parts.turn(&self.peer, &self.id).await?;
            for batch in batches(need, |x| x.1) {
                let have = turn.have(batch).await;
                before.fetch_add(have.iter().sum(), Relaxed);
                let files = batch.iter().zip(&have).map(|(x, n)| (x.0, *n)).collect();
                let (_, mut io) = app.net()?.open(&self.peer, PeerRequest::GetParts { job: self.id.clone(), files }).await?;
                turn.receive(&mut io, &parts::with(batch, &have), false, count, app, store).await?;
            }
            drop(turn);
            app.parts.forget(&self.peer, Some(&self.id)).await;
            return Ok(());
        }
        for batch in batches(need, |x| x.1) {
            let hashes = batch.iter().map(|x| x.0).collect();
            let (_, mut io) = app.net()?.open(&self.peer, PeerRequest::GetBlobs { job: self.id.clone(), hashes }).await?;
            for (hash, size) in batch {
                let _hold = app.hold_memory(*size).await?;
                store(*hash, io.recv_blob(hash, *size).await?).await?;
                count.raw.fetch_add(*size, Relaxed);
                count.wire.fetch_add(*size, Relaxed);
            }
        }
        Ok(())
    }
    async fn bring(&self, project: &ProjectId) -> Result<()> {
        let app = self.app;
        let theirs = self.list().await?;
        let id = self.id.clone();
        let base = app.hub.read(move |s| s.store.blob(&base_key(&id))).await?.ok_or_else(|| PsError::NotFound("The list of sent files is gone".into()))?;
        let base = Manifest::decode(&base)?;
        let mut need: Vec<([u8; 32], u64)> = theirs
            .files
            .iter()
            .filter(|(n, f)| base.files.get(*n).is_none_or(|b| b.hash != f.hash) && !app.blobs.has(&f.hash))
            .map(|(_, f)| (f.hash, f.size))
            .collect();
        need.sort();
        need.dedup();
        let bytes: u64 = need.iter().map(|x| x.1).sum();
        if bytes / 1_000_000 + 1000 > ps_metrics::free_mb(&app.cfg.data) {
            return Err(PsError::NoRoom("There is not enough free disk space on this PC".into()));
        }
        if !need.is_empty() {
            let (before, count) = (AtomicU64::new(0), Count::default());
            tokio::select! {
                r = self.fetch(&need, &before, &count) => r?,
                e = self.tell(bytes, &before, &count, false) => return Err(e),
            }
            self.speed(None, None).await?;
        }
        let p = project.clone();
        let root: PathBuf = app.hub.read(move |s| Ok(s.projects.get(&p).map(|p| p.path.clone()))).await?.ok_or_else(|| PsError::NotFound("This project was removed".into()))?;
        let lock = app.project_lock(project);
        let _one = lock.lock().await;
        let (blobs, versions, job) = (app.blobs.clone(), app.versions.of(project), self.id.clone());
        let metas = theirs.clone();
        let done = blocking(move || {
            if !root.is_dir() {
                return Err(PsError::NotFound("The project folder is gone".into()));
            }
            ps_files::apply(&root, &base, &theirs, &blobs, &versions, &job)
        })
        .await?;
        let id = self.id.clone();
        app.hub
            .with(move |s| {
                let review: Vec<Review> = done.review.iter().map(|p| Review { path: p.clone(), meta: metas.files.get(p).cloned() }).collect();
                let n = done.changes.len();
                // One unit: either all of it is known after a crash, or the step is done again.
                s.store.unit(|st| {
                    // A second try after a crash finds the files already in place: keep the first list.
                    let mut changes: Vec<ps_core::api::FileChange> = st.get("changes", &id.0)?.unwrap_or_default();
                    changes.retain(|c| !done.changes.iter().any(|d| d.path == c.path));
                    changes.extend(done.changes);
                    st.put("changes", &id.0, &changes)?;
                    for c in &done.conflicts {
                        st.put("conflict", &c.id, c)?;
                    }
                    if !review.is_empty() {
                        st.put("review", &id.0, &review)?;
                    }
                    Ok(())
                })?;
                let conflicts = done.conflicts.len();
                s.conflicts.extend(done.conflicts.into_iter().map(|c| (c.id.clone(), c)));
                let reviews = review.len();
                if reviews > 0 {
                    s.reviews.insert(id.clone(), review);
                }
                if let Some(j) = s.jobs.get_mut(&id) {
                    j.changed = j.changed.max(n as u32);
                }
                s.log_me(Kind::File, "Files came back", &format!("{n} changed, {conflicts} conflicts, {reviews} to review"), true, Some(&id))
            })
            .await
    }
}
fn no_files(outcome: &JobState, e: &PsError) -> JobState {
    let exit_code = if let JobState::Done { exit_code } = outcome { Some(*exit_code) } else { None };
    JobState::Failed { exit_code, message: format!("The changed files did not come back: {}", plain(e)) }
}
struct Follow {
    file: Output,
    out: Utf8,
    err: Utf8,
}

const CHANGED: &str = "A file changed while it was copied";
/// Reads a file that was listed before; an older kept copy is used if it changed since.
fn read(root: &Path, name: &str, f: &FileMeta) -> Result<Vec<u8>> {
    let data = std::fs::read(root.join(name)).map_err(|_| PsError::BadInput(CHANGED.into()))?;
    if blake3::hash(&data) != blake3::Hash::from_bytes(f.hash) {
        return Err(PsError::BadInput(CHANGED.into()));
    }
    Ok(data)
}
/// Groups of a size that one request can carry.
fn batches<T>(v: &[T], size: impl Fn(&T) -> u64) -> Vec<&[T]> {
    let mut out = vec![];
    let (mut from, mut bytes) = (0, 0u64);
    for (i, x) in v.iter().enumerate() {
        if i > from && (i - from >= BATCH_FILES || bytes + size(x) > BATCH_BYTES) {
            out.push(&v[from..i]);
            (from, bytes) = (i, 0);
        }
        bytes += size(x);
    }
    if from < v.len() {
        out.push(&v[from..]);
    }
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    #[test]
    fn batches_hold_everything_once() {
        let v: Vec<u64> = (0..2000).map(|i| if i % 700 == 0 { 100 << 20 } else { 200_000 }).collect();
        let b = batches(&v, |x| *x);
        assert_eq!(b.concat(), v);
        assert!(b.iter().all(|b| b.len() <= BATCH_FILES && (b.len() == 1 || b.iter().sum::<u64>() <= BATCH_BYTES)));
        assert!(batches(&[] as &[u64], |x| *x).is_empty());
    }
}
