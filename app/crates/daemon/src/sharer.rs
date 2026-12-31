//! Requests of other PCs. Every one passes `State::gate`, and open streams pass it again after
//! every change of trust or sharing and every 30 s.
use crate::{
    app::{blocking, App},
    parts::{with, Count, Sender, Source, SMALL},
    runner::{INLINE, MAX_LIST},
    spaces,
    state::*,
};
use ps_core::{audit::Kind, peer::*, trust::*, types::*};
use ps_net::{PeerHandler, PeerIo};
use std::{future::Future, sync::Arc, time::Duration};
use tokio::time::{interval, sleep, timeout};

/// Same limit as in ps_files.
const MAX_BLOB: u64 = 2 << 30;
/// Most addresses of other PCs in one answer.
pub const MAX_ADDRS: usize = 100;
const MAX_HASHES: usize = 30_000;
const RECHECK: Duration = Duration::from_secs(30);
/// A hung Ubuntu must not hold requests for ever. The first use of a space takes the longest.
const SPACE_TIME: Duration = Duration::from_secs(600);

pub struct Handler(pub Arc<App>);
#[async_trait::async_trait]
impl PeerHandler for Handler {
    async fn handle(&self, from: PeerId, req: PeerRequest, mut io: PeerIo) {
        let name = name_of(&req);
        // Has its own check: a space, limits and sharing play no part.
        if let PeerRequest::Direct { agent, ask } = req {
            if let Err(e) = crate::direct::serve(&self.0, &from, agent, ask, io).await {
                tracing::debug!("request {name} ended: {e}");
            }
            return;
        }
        let r = match need_of(&req) {
            Some(need) => match self.0.gate(&from, need).await {
                Ok(a) => handle(&self.0, &from, a, req, &mut io).await,
                Err(e) => Err(e),
            },
            // Both must work when the clocks differ so much that no permission is good.
            None if matches!(req, PeerRequest::Time) => self.0.hub.read(|s| Ok(PeerReply::Time { now: s.now() })).await.map(Next::Reply),
            None => hello(&self.0, &from, req).await.map(Next::Reply),
        };
        let r = match r {
            Ok(Next::Stream(job, s)) => stream(&self.0, &from, job, s, io).await,
            Ok(Next::Reply(r)) => io.reply(&r).await,
            Ok(Next::Watch) => watch(&self.0, &from, io).await,
            Ok(Next::Done) => Ok(()),
            Err(e) => {
                tracing::info!("request {name} refused: {e}");
                io.reply(&PeerReply::Err(e)).await
            }
        };
        if let Err(e) = r {
            tracing::debug!("request {name} ended: {e}");
        }
    }
    fn known(&self, peer: &PeerId) -> bool {
        self.0.known.read().unwrap_or_else(|e| e.into_inner()).contains(peer)
    }
    fn person(&self) -> (String, String) {
        self.0.person.read().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

#[allow(clippy::large_enum_variant)] // lives only until it is answered
enum Next {
    Reply(PeerReply),
    Watch,
    Done,
    Stream(JobId, Open),
}
enum Open {
    Attach(u64),
    Tunnel(u16),
}

fn name_of(r: &PeerRequest) -> &'static str {
    use PeerRequest::*;
    match r {
        Hello { .. } => "Hello",
        Watch => "Watch",
        Reserve { .. } => "Reserve",
        Release { .. } => "Release",
        Missing { .. } => "Missing",
        PutBlobs { .. } => "PutBlobs",
        GetBlobs { .. } => "GetBlobs",
        PutParts { .. } => "PutParts",
        GetParts { .. } => "GetParts",
        PlaceProject { .. } => "PlaceProject",
        Start { .. } => "Start",
        Attach { .. } => "Attach",
        Stop { .. } => "Stop",
        ResultManifest { .. } => "ResultManifest",
        JobStatus { .. } => "JobStatus",
        Tunnel { .. } => "Tunnel",
        Forget { .. } => "Forget",
        AuditSince { .. } => "AuditSince",
        Leave { .. } => "Leave",
        Time => "Time",
        Addrs => "Addrs",
        Waiting { .. } => "Waiting",
        Direct { .. } => "Direct",
    }
}
/// `None` only for Time, which gives nothing away, and for Hello: it may bring the fresh roster that access needs, see `hello`.
/// Rule 14 is decided here: what uses power says `Power`. Reading results starts as `Info` and
/// needs `Power` as long as the job runs, see `results_gate`.
fn need_of(r: &PeerRequest) -> Option<Need> {
    use PeerRequest::*;
    Some(match r {
        // Direct has its own check, see `handle`.
        Hello { .. } | Time | Direct { .. } => return None,
        Reserve { .. } => Need::NewWork,
        Missing { .. } | PutBlobs { .. } | PutParts { .. } | PlaceProject { .. } | Start { .. } | Attach { .. } | Tunnel { .. } => Need::Power,
        Watch | Release { .. } | Stop { .. } | JobStatus { .. } | GetBlobs { .. } | GetParts { .. } | ResultManifest { .. } | Forget { .. } | AuditSince { .. } | Leave { .. } | Addrs | Waiting { .. } => {
            Need::Info
        }
    })
}

impl App {
    pub async fn gate(&self, from: &PeerId, need: Need) -> Result<Access> {
        let from = from.clone();
        self.hub.read(move |s| s.gate(&from, need)).await
    }
    /// Resolves when `from` may not go on, with the reason.
    async fn until_refused(&self, from: &PeerId, need: Need) -> PsError {
        let mut rev = self.trust_rev.subscribe();
        loop {
            if let Err(e) = self.gate(from, need).await {
                return e;
            }
            let _ = timeout(RECHECK, rev.changed()).await;
        }
    }
    /// Runs `f`, but stops it as soon as the caller loses access, and keeps the reservation alive.
    async fn guarded<R>(&self, from: &PeerId, job: &JobId, need: Need, f: impl Future<Output = Result<R>>) -> Result<R> {
        let alive = async {
            let mut t = interval(Duration::from_secs(20));
            loop {
                t.tick().await;
                let job = job.clone();
                let _ = self
                    .hub
                    .read(move |s| {
                        let now = s.steady();
                        s.book.touch(&job, now)
                    })
                    .await;
            }
        };
        tokio::select! {
            r = f => r,
            e = self.until_refused(from, need) => Err(e),
            () = alive => Err(PsError::Internal("timer".into())),
        }
    }
}

fn no_job() -> PsError {
    PsError::NotFound("This job is not known on this PC".into())
}
/// The caller's own job. Jobs of others look exactly like jobs that do not exist.
fn own<'a>(s: &'a State, from: &PeerId, job: &JobId) -> Result<&'a Shared> {
    s.shared.get(job).filter(|x| x.user == *from).ok_or_else(no_job)
}

/// Checks what another PC sent before anything uses it.
pub fn check_spec(spec: &JobSpec) -> Result<()> {
    let bad = |m: &str| Err(PsError::BadInput(m.into()));
    if !good_id(&spec.id.0) || spec.project.as_ref().is_some_and(|p| !good_id(&p.0)) {
        return bad("The job has a wrong number");
    }
    if spec.argv.is_empty() || spec.argv.len() > 512 || spec.argv[0].is_empty() {
        return bad("The job has no command, or too many parts");
    }
    let size: usize = spec.argv.iter().map(String::len).sum::<usize>() + spec.env.iter().map(|(a, b)| a.len() + b.len()).sum::<usize>();
    if size > 64 * 1024 || spec.name.len() > 200 || spec.env.len() > 128 {
        return bad("The command is too long");
    }
    if spec.argv.iter().chain(spec.env.iter().map(|(_, v)| v)).any(|a| a.contains('\0')) {
        return bad("The command has a character that is not allowed");
    }
    let good_env = |n: &str| !n.is_empty() && !n.as_bytes()[0].is_ascii_digit() && n.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
    if spec.env.iter().any(|(n, _)| !good_env(n)) {
        return bad("An environment name is not allowed");
    }
    if spec.ports.len() > 16 || spec.ports.contains(&0) {
        return bad("The ports are not allowed");
    }
    if !spec.cwd.is_empty() {
        ps_files::path::check(&spec.cwd)?;
    }
    if spec.need.threads == 0 || spec.need.ram_mib == 0 {
        return bad("A job needs at least 1 thread and some RAM");
    }
    if spec.need.vram_mib > lendable_vram(spec.need.vram_mib) {
        return Err(PsError::NotReady(NO_GPU.into()));
    }
    Ok(())
}
/// Fresh rosters may come from a PC whose own permission ran out, so they are read before the
/// access check. They are signed, and unknown groups are never taken.
async fn hello(app: &Arc<App>, from: &PeerId, req: PeerRequest) -> Result<PeerReply> {
    let PeerRequest::Hello { rosters, passes, cancels, facts, person, pc_name, version } = req else {
        return Err(PsError::BadInput("wrong request".into()));
    };
    // Maybe it just started again with another time: do not wait for our own next round.
    crate::sync::compare_soon(app, from).await?;
    crate::sync::take_trust(app, rosters, passes, cancels).await?;
    if let Err(e) = app.gate(from, Need::Info).await {
        // Somebody who was removed gets the signed list that says so, and nothing else.
        let to = from.clone();
        let rosters = app.hub.read(move |s| Ok(s.removed_lately(&to).then(|| s.trust.rosters_for(&to)))).await?.ok_or(e)?;
        return Ok(PeerReply::Hello { rosters, passes: vec![], cancels: vec![], facts: Default::default(), person: String::new(), pc_name: String::new(), version: VERSION.into() });
    }
    crate::sync::take_facts(app, from, facts, person, pc_name, version).await?;
    let to = from.clone();
    app.hub.read(move |s| Ok(crate::sync::hello_reply(s, &to))).await
}

async fn handle(app: &Arc<App>, from: &PeerId, access: Access, req: PeerRequest, io: &mut PeerIo) -> Result<Next> {
    use PeerRequest as Q;
    let me = from.clone();
    let ok = Next::Reply(PeerReply::Ok);
    Ok(match req {
        Q::Hello { .. } | Q::Time | Q::Direct { .. } => return Err(PsError::BadInput("wrong request".into())),
        Q::Watch => Next::Watch,
        Q::Reserve { spec } => Next::Reply(PeerReply::Reserved { until: reserve(app, from, access, spec).await? }),
        Q::Release { job } => {
            app.hub
                .with(move |s| {
                    own(s, &me, &job)?;
                    if s.shared[&job].running {
                        if !s.shared[&job].state.ended() {
                            return Err(PsError::BadInput("This job is still running".into()));
                        }
                        if let Some(x) = s.shared.get_mut(&job) {
                            x.released = true;
                        }
                        s.save_shared(&job)
                    } else {
                        s.end_shared(&job, JobState::Stopped { message: String::new() }).map(|_| ())
                    }
                })
                .await?;
            app.limit_wake.notify_one();
            ok
        }
        Q::Missing { job, hashes } => {
            own_slot(app, from, &job).await?;
            if hashes.len() > MAX_HASHES {
                return Err(PsError::BadInput("Too many files in one request".into()));
            }
            let space = app.space()?;
            let v = app.guarded(from, &job, Need::Power, in_time(space.missing_blobs(from, &hashes))).await?;
            Next::Reply(PeerReply::Missing(v))
        }
        Q::PutBlobs { job, hashes } => {
            own_slot(app, from, &job).await?;
            if hashes.len() > MAX_HASHES {
                return Err(PsError::BadInput("Too many files in one request".into()));
            }
            io.reply(&PeerReply::Ok).await?;
            let space = app.space()?;
            app.guarded(from, &job, Need::Power, async {
                for h in hashes {
                    let data = io.recv_blob(&h, MAX_BLOB).await?;
                    let _hold = app.hold_memory(data.len() as u64).await?;
                    in_time(space.put_blob(from, h, data)).await?;
                }
                Ok(())
            })
            .await?;
            // The second answer says that everything is stored.
            ok
        }
        Q::GetBlobs { job, hashes } => {
            let need = results_gate(app, from, &job).await?;
            if hashes.len() > MAX_HASHES {
                return Err(PsError::BadInput("Too many files in one request".into()));
            }
            let space = crate::spaces::for_results(app).await?;
            io.reply(&PeerReply::Ok).await?;
            app.guarded(from, &job, need, async {
                for h in hashes {
                    let data = in_time(space.get_blob(from, h)).await?;
                    let _hold = app.hold_memory(data.len() as u64).await?;
                    io.send_raw(&data).await?;
                }
                Ok(())
            })
            .await?;
            ok
        }
        Q::PutParts { job, files } => {
            own_slot(app, from, &job).await?;
            if files.len() > MAX_HASHES || files.iter().any(|f| f.1 > MAX_BLOB) {
                return Err(PsError::BadInput("Too many files, or a file is too big".into()));
            }
            let big: u64 = files.iter().map(|f| f.1).filter(|n| *n > SMALL).sum();
            if big / 1_000_000 + 1000 > ps_metrics::free_mb(&app.cfg.data) {
                return Err(PsError::NoRoom("There is not enough free disk space on the other PC".into()));
            }
            let turn = app.parts.turn(from, &job).await?;
            let have = turn.have(&files).await;
            io.reply(&PeerReply::Have(have.clone())).await?;
            let space = app.space()?;
            let put = |h, data| in_time(space.put_blob(from, h, data));
            app.guarded(from, &job, Need::Power, turn.receive(io, &with(&files, &have), true, &Count::default(), app, put)).await?;
            ok
        }
        Q::GetParts { job, files } => {
            let need = results_gate(app, from, &job).await?;
            if files.len() > MAX_HASHES {
                return Err(PsError::BadInput("Too many files in one request".into()));
            }
            let space = crate::spaces::for_results(app).await?;
            io.reply(&PeerReply::Ok).await?;
            app.guarded(from, &job, need, async {
                let count = Count::default();
                let mut out = Sender::new(io, &count, false);
                for (h, at) in files {
                    let data = in_time(space.get_blob(from, h)).await?;
                    let hold = app.hold_memory(data.len() as u64).await?;
                    let src = app.parts.source(data).await?;
                    // What waits on the disk needs no memory.
                    let _hold = matches!(src, Source::Memory(_)).then_some(hold);
                    out.add(src, at).await?;
                }
                out.finish().await
            })
            .await?;
            ok
        }
        Q::PlaceProject { job, manifest } => {
            let slot = own_slot(app, from, &job).await?.ok_or_else(|| PsError::BadInput("This job has no project".into()))?;
            // A long list comes after the first answer.
            let manifest = if manifest.is_empty() {
                io.reply(&PeerReply::Ok).await?;
                io.recv_raw(MAX_LIST).await?
            } else {
                manifest
            };
            let manifest = blocking(move || ps_files::Manifest::decode(&manifest).map(|_| manifest)).await?;
            let space = app.space()?;
            app.guarded(from, &job, Need::Power, in_time(space.place(from, &slot, &manifest))).await?;
            ok
        }
        Q::Start { job } => {
            start(app, from, &job).await?;
            app.parts.forget(from, Some(&job)).await;
            ok
        }
        Q::Attach { job, from: at } => Next::Stream(job, Open::Attach(at)),
        Q::Tunnel { job, port } => Next::Stream(job, Open::Tunnel(port)),
        Q::Stop { job } => {
            let j = job.clone();
            app.hub.read(move |s| own(s, &me, &j).map(|_| ())).await?;
            stop(app, from, &job, "Stopped by the user").await?;
            ok
        }
        Q::ResultManifest { job } => {
            let need = results_gate(app, from, &job).await?;
            let j = job.clone();
            let slot = app.hub.read(move |s| Ok(own(s, &me, &j)?.slot.clone())).await?.ok_or_else(|| PsError::BadInput("This job has no project".into()))?;
            let space = crate::spaces::for_results(app).await?;
            let v = app.guarded(from, &job, need, in_time(space.manifest(from, &slot))).await?;
            if v.len() <= INLINE {
                Next::Reply(PeerReply::Manifest(v))
            } else {
                io.reply(&PeerReply::Manifest(vec![])).await?;
                io.send_raw(&v).await?;
                Next::Done
            }
        }
        Q::JobStatus { job } => {
            let j = job.clone();
            app.hub.read(move |s| own(s, &me, &j).map(|_| ())).await?;
            let _ = refresh(app, from, &job).await;
            let me = from.clone();
            Next::Reply(PeerReply::Status(app.hub.read(move |s| Ok(own(s, &me, &job)?.state.clone())).await?))
        }
        Q::Forget { project } => {
            app.parts.forget(from, None).await;
            forget(app, from, project).await?;
            ok
        }
        Q::AuditSince { seq } => Next::Reply(PeerReply::Audit(app.hub.read(move |s| s.store.audit_of(&me.0, seq, 500)).await?)),
        Q::Addrs => {
            let known = app.hub.read(move |s| Ok(s.members_with(&me))).await?;
            let net = app.net()?;
            Next::Reply(PeerReply::Addrs(known.into_iter().filter_map(|p| net.addr_of(&p).map(|a| (p, a))).take(MAX_ADDRS).collect()))
        }
        Q::Waiting { next, threads } => {
            Next::Reply(PeerReply::Turn(app.hub.read(move |s| Ok(s.note_waiting(&me, &access, next, threads))).await?))
        }
        Q::Leave { group } => {
            crate::groups::member_left(app, from, group).await?;
            ok
        }
    })
}

async fn in_time<R>(f: impl Future<Output = Result<R>>) -> Result<R> {
    timeout(SPACE_TIME, f).await.map_err(|_| PsError::Internal("The space of this PC did not answer".into()))?
}
/// The job must be the caller's own and must not have ended.
async fn own_slot(app: &App, from: &PeerId, job: &JobId) -> Result<Option<ProjectId>> {
    let (me, job) = (from.clone(), job.clone());
    app.hub
        .read(move |s| {
            let x = own(s, &me, &job)?;
            if x.state.ended() || (!x.running && s.book.get(&job).is_none()) {
                return Err(PsError::Expired("The reservation has ended. Start the job again".into()));
            }
            Ok(x.slot.clone())
        })
        .await
}
/// Finished results can always be fetched; files of a running job only while sharing is on.
async fn results_gate(app: &App, from: &PeerId, job: &JobId) -> Result<Need> {
    let (me, job) = (from.clone(), job.clone());
    app.hub
        .read(move |s| {
            let x = own(s, &me, &job)?;
            if !x.running {
                return Err(PsError::NotReady("This job has not started".into()));
            }
            let need = if x.state.ended() { Need::Info } else { Need::Power };
            s.gate(&me, need).map(|_| need)
        })
        .await
}

async fn reserve(app: &Arc<App>, from: &PeerId, access: Access, spec: JobSpec) -> Result<Time> {
    check_spec(&spec)?;
    let (me, id) = (from.clone(), spec.id.clone());
    app.hub
        .with(move |s| {
            if !s.spaces_ready {
                return Err(PsError::NotReady("This PC is getting ready".into()));
            }
            // Checked again: this closure and the booking are one step.
            s.gate(&me, Need::NewWork)?;
            let id = spec.id.clone();
            if s.shared.get(&id).is_some_and(|x| x.user != me || x.running) {
                return Err(PsError::BadInput("This job number is used already".into()));
            }
            if s.shared.iter().filter(|(k, x)| **k != id && x.user == me && !x.state.ended()).count() >= 32 {
                return Err(PsError::NoRoom("Too many jobs of one person".into()));
            }
            let (now, steady) = (s.now(), s.steady());
            s.book.expire(steady);
            // Not more than the fair part: see `Reservations::room`.
            let limit = plus(&s.book.used(), &s.room_for(&me, &access));
            let giver = match &access {
                Access::Member { .. } => {
                    s.book.reserve(&id, &me, None, &spec.need, &limit, None, steady)?;
                    None
                }
                Access::Guest { pass, .. } => {
                    s.book.reserve_guest(&id, pass, &spec.need, &limit, None, steady)?;
                    Some(pass.giver.clone())
                }
            };
            if !s.shared.contains_key(&id) {
                let slot = spec.project.as_ref().map(|p| s.free_slot(&me, p));
                let waiting = JobState::Waiting { reason: "Files are on the way".into() };
                let rec = Shared {
                    spec,
                    user: me.clone(),
                    giver,
                    slot,
                    state: waiting,
                    created: now,
                    started: None,
                    ended: None,
                    running: false,
                    released: false,
                    cpu_secs: 0.0,
                    ram_mib: None,
                };
                s.shared.insert(id.clone(), rec);
                s.save_shared(&id)?;
            }
            let person = s.person_of(&me);
            let busy_since = s.spaces.get(&me).and_then(|r| r.busy_since);
            s.spaces.insert(me.clone(), SpaceRec { person, last_use: now, removed: None, secrets_wiped: false, busy_since });
            s.save_space(&me)
        })
        .await?;
    // The first space of a person takes long to make. It goes on if the caller hangs up, and a
    // second try waits for the same work.
    let (app2, me, id2) = (app.clone(), from.clone(), id.clone());
    let made = tokio::spawn(async move {
        let r = app2.guarded(&me, &id2, Need::Power, spaces::ensure(&app2, &me)).await;
        if r.is_err() {
            let _ = app2.hub.with(move |s| s.end_shared(&id2, JobState::Stopped { message: String::new() })).await;
        }
        r
    });
    made.await.map_err(|_| PsError::Internal("a worker stopped".into()))??;
    app.hub
        .read(move |s| {
            // Told as a time of the clock, kept as a time that cannot jump.
            let now = s.steady();
            Ok(s.now() + (s.book.touch(&id, now)? - now))
        })
        .await
}

/// Goes on if the caller hangs up, so the job is never left half started.
async fn start(app: &Arc<App>, from: &PeerId, job: &JobId) -> Result<()> {
    let (app, from, job) = (app.clone(), from.clone(), job.clone());
    tokio::spawn(async move { start_all(&app, &from, &job).await }).await.map_err(|_| PsError::Internal("a worker stopped".into()))?
}
async fn start_all(app: &Arc<App>, from: &PeerId, job: &JobId) -> Result<()> {
    let (me, id) = (from.clone(), job.clone());
    let spec = app
        .hub
        .with(move |s| {
            let x = own(s, &me, &id)?;
            if x.running {
                // The answer to an earlier Start was lost.
                return Ok(None);
            }
            s.gate(&me, Need::Power)?;
            let (now, steady) = (s.now(), s.steady());
            s.book.confirm(&id, steady)?;
            let Some(x) = s.shared.get_mut(&id) else { return Err(no_job()) };
            (x.running, x.state, x.started) = (true, JobState::Running, Some(now));
            let mut spec = x.spec.clone();
            spec.project = x.slot.clone();
            let detail = format!("{:?}, {} threads, {} MiB RAM", spec.kind, spec.need.threads, spec.need.ram_mib);
            // Written before the program starts: after a crash it is found again or marked stopped.
            s.save_shared(&id)?;
            s.starting.insert(id.clone());
            let who = s.person_of(&me);
            s.log(Kind::Job, &who, Some(&me), "Job started", &detail, true, Some(&id))?;
            Ok(Some(spec))
        })
        .await?;
    let Some(spec) = spec else { return Ok(()) };
    let (r, asked) = match app.space() {
        Ok(space) => (in_time(space.start(from, &spec)).await, true),
        Err(e) => (Err(e), false),
    };
    let id = job.clone();
    app.hub
        .read(move |s| {
            s.starting.remove(&id);
            Ok(())
        })
        .await?;
    if let Err(e) = r {
        // It may run in part, or start a little later: end it. Without a space nothing began.
        if asked {
            let _ = act(app, Action::StopJob { user: from.clone(), job: job.clone() }).await;
        }
        let (id, message) = (job.clone(), e.to_string());
        app.hub.with(move |s| s.end_shared(&id, JobState::Failed { exit_code: None, message })).await?;
        app.limit_wake.notify_one();
        return Err(if asked { tried(e) } else { e });
    }
    // The owner may have stopped sharing in the same moment: nothing keeps running then. A short
    // program may be done already, that is no reason to say no.
    let id = job.clone();
    if app.hub.read(move |s| Ok(s.shared.get(&id).is_none_or(|x| matches!(x.state, JobState::Stopped { .. })))).await? {
        act(app, Action::StopJob { user: from.clone(), job: job.clone() }).await?;
        return Err(tried(PsError::NotReady("This PC stopped sharing".into())));
    }
    Ok(())
}
/// An error after the space was asked: the program may have run for a moment. The user's side
/// takes "no room", "not ready" and the like as a clear no and goes to another PC, so these must
/// not be said here.
fn tried(e: PsError) -> PsError {
    match e {
        PsError::NoRoom(m) | PsError::NotReady(m) | PsError::NotReachable(m) | PsError::Expired(m) => PsError::Internal(m),
        e => e,
    }
}

/// Asks the space how a job is, and books its end.
pub async fn refresh(app: &Arc<App>, user: &PeerId, job: &JobId) -> Result<()> {
    let id = job.clone();
    if !app.hub.read(move |s| Ok(!s.starting.contains(&id) && s.shared.get(&id).is_some_and(|x| x.running && !x.state.ended()))).await? {
        return Ok(());
    }
    let state = match timeout(Duration::from_secs(20), app.space()?.status(user, job)).await {
        Ok(Ok(s)) => s,
        Ok(Err(PsError::NotFound(_))) => JobState::Stopped { message: "The PC that ran it was restarted, and the job ended there".into() },
        Ok(Err(e)) => return Err(e),
        Err(_) => return Err(PsError::NotReady("The space did not answer".into())),
    };
    if state.ended() {
        let id = job.clone();
        app.hub.with(move |s| s.end_shared(&id, state)).await?;
        app.limit_wake.notify_one();
    }
    Ok(())
}

pub async fn stop(app: &Arc<App>, user: &PeerId, job: &JobId, why: &str) -> Result<()> {
    let id = job.clone();
    if !app.hub.read(move |s| Ok(s.shared.get(&id).is_some_and(|x| x.running))).await? {
        let id = job.clone();
        app.hub.with(move |s| s.end_shared(&id, JobState::Stopped { message: String::new() })).await?;
        return Ok(());
    }
    let space = app.space()?;
    let early = match in_time(space.stop(user, job)).await {
        Err(PsError::NotFound(_)) => true,
        r => r.map(|_| false)?,
    };
    let (id, message) = (job.clone(), why.to_string());
    app.hub.with(move |s| s.end_shared(&id, JobState::Stopped { message })).await?;
    if early {
        // The space did not know the job yet: its start is on the way. A start that ends after the
        // line above sees "stopped" and ends the program itself, one that ended before is met here.
        match in_time(space.stop(user, job)).await {
            Ok(()) | Err(PsError::NotFound(_)) => {}
            Err(e) => return Err(e),
        }
    }
    app.limit_wake.notify_one();
    Ok(())
}

async fn forget(app: &Arc<App>, from: &PeerId, project: Option<ProjectId>) -> Result<()> {
    if project.as_ref().is_some_and(|p| !good_id(&p.0)) {
        return Err(PsError::BadInput("The project has a wrong number".into()));
    }
    let (me, p) = (from.clone(), project.clone());
    app.hub
        .read(move |s| {
            let busy = s.shared.values().any(|x| x.user == me && !x.state.ended() && (p.is_none() || x.spec.project == p));
            if busy {
                return Err(PsError::BadInput("A job still uses these files. Stop it first".into()));
            }
            Ok(())
        })
        .await?;
    let space = app.space()?;
    match &project {
        None => in_time(space.forget(from, None)).await?,
        Some(p) => {
            for n in 0..4 {
                in_time(space.forget(from, Some(&slot_id(p, n)))).await?;
            }
        }
    }
    let me = from.clone();
    app.hub
        .with(move |s| {
            let gone: Vec<JobId> =
                s.shared.iter().filter(|(_, x)| x.user == me && (project.is_none() || x.spec.project == project)).map(|(k, _)| k.clone()).collect();
            for id in gone {
                s.shared.remove(&id);
                s.store.del("shared", &id.0)?;
            }
            if project.is_none() {
                s.spaces.remove(&me);
                s.save_space(&me)?;
            }
            let who = s.person_of(&me);
            s.log(Kind::File, &who, Some(&me), "Copy deleted", "", true, None)
        })
        .await
}

struct Watching(Arc<App>);
impl Drop for Watching {
    fn drop(&mut self) {
        let app = self.0.clone();
        if let Ok(rt) = tokio::runtime::Handle::try_current() {
            rt.spawn(async move {
                let _ = app
                    .hub
                    .read(|s| {
                        s.watchers = s.watchers.saturating_sub(1);
                        Ok(())
                    })
                    .await;
            });
        }
    }
}
async fn watch(app: &Arc<App>, from: &PeerId, mut io: PeerIo) -> Result<()> {
    io.reply(&PeerReply::Ok).await?;
    app.hub
        .read(|s| {
            s.watchers += 1;
            Ok(())
        })
        .await?;
    let _count = Watching(app.clone());
    app.limit_wake.notify_one();
    let mut rev = app.trust_rev.subscribe();
    loop {
        let me = from.clone();
        let live = app
            .hub
            .read(move |s| {
                s.gate(&me, Need::Info)?;
                Ok(Live { metrics: s.metrics.clone(), offer: s.offer_for(&me), jobs: s.shared_view(&me) })
            })
            .await?;
        io.send_live(&live).await?;
        // A change of sharing is told at once.
        tokio::select! {
            _ = sleep(Duration::from_secs(1)) => {}
            _ = rev.changed() => sleep(Duration::from_millis(100)).await,
            () = io.closed() => return Ok(()),
        }
    }
}

async fn stream(app: &Arc<App>, from: &PeerId, job: JobId, what: Open, mut io: PeerIo) -> Result<()> {
    let opened = async {
        let (me, id) = (from.clone(), job.clone());
        let ports = app
            .hub
            .read(move |s| {
                let x = own(s, &me, &id)?;
                if !x.running {
                    return Err(PsError::NotReady("This job has not started".into()));
                }
                Ok(x.spec.ports.clone())
            })
            .await?;
        let space = app.space()?;
        match what {
            Open::Attach(at) => in_time(space.attach(from, &job, at)).await,
            Open::Tunnel(p) if ports.contains(&p) => in_time(space.tunnel(from, &job, p)).await,
            Open::Tunnel(_) => Err(PsError::NotAllowed("This port was not opened for the job".into())),
        }
    };
    let tunnel = matches!(what, Open::Tunnel(_));
    let proc = match opened.await {
        Ok(p) => p,
        Err(e) => return io.reply(&PeerReply::Err(e)).await,
    };
    io.reply(&PeerReply::Ok).await?;
    let joined = async {
        if tunnel {
            io.join_tunnel(proc).await
        } else {
            io.join_proc(proc).await
        }
    };
    tokio::select! {
        r = joined => r,
        e = app.until_refused(from, Need::Power) => {
            tracing::info!("open stream closed: {e}");
            Ok(())
        }
    }
}

/// Follow-up work of `State::enforce`. Tried again, because our Ubuntu may be starting.
pub async fn act(app: &Arc<App>, a: Action) -> Result<()> {
    if let Action::Disconnect(p) = &a {
        // A moment, so streams can say why they end.
        sleep(Duration::from_millis(500)).await;
        // Let in again in that moment? Then the line stays, or his next job would be cut.
        let peer = p.clone();
        if app.hub.with(move |s| Ok(s.is_out(&peer))).await? {
            app.net()?.disconnect(p);
        }
        return Ok(());
    }
    for pause in [0, 1, 5, 20] {
        sleep(Duration::from_secs(pause)).await;
        let Ok(space) = app.space() else { continue };
        let r = match &a {
            Action::StopJob { user, job } => in_time(space.stop(user, job)).await,
            Action::WipeSecrets(p) => in_time(space.wipe_secrets(p)).await,
            Action::Forget(p) => {
                // Nobody gets a new space meanwhile (`spaces::ensure` waits for this lock), and who
                // was let in again since then keeps the old one.
                let mut told = app.limits.lock().await;
                let peer = p.clone();
                if app.hub.read(move |s| Ok(s.forget_due(&peer).is_none())).await? {
                    return Ok(());
                }
                app.parts.forget(p, None).await;
                told.forget(p);
                in_time(space.forget(p, None)).await
            }
            Action::Disconnect(_) => Ok(()),
        };
        match r {
            Ok(()) | Err(PsError::NotFound(_)) => {
                app.limit_wake.notify_one();
                return app.hub.with(move |s| s.acted(a)).await;
            }
            Err(e) => tracing::warn!("after a change of access: {e}"),
        }
    }
    Err(PsError::NotReady("work after a change of access is still open, it is tried again later".into()))
}
impl State {
    fn acted(&mut self, a: Action) -> Result<()> {
        match a {
            Action::WipeSecrets(p) => {
                if let Some(r) = self.spaces.get_mut(&p).filter(|r| !r.secrets_wiped) {
                    r.secrets_wiped = true;
                    let who = r.person.clone();
                    self.save_space(&p)?;
                    self.log(Kind::Access, &who, Some(&p), "Sign-ins wiped", "", true, None)?;
                }
                Ok(())
            }
            // Only if nobody let the person in again in the meantime.
            Action::Forget(p) => {
                let Some(why) = self.forget_due(&p) else { return Ok(()) };
                let who = self.spaces.remove(&p).map(|r| r.person).unwrap_or_default();
                self.save_space(&p)?;
                self.log(Kind::File, &who, Some(&p), "Private space deleted", why, true, None)
            }
            _ => Ok(()),
        }
    }
}

/// Books the end of jobs, their use, and reservations that ran out.
pub async fn watch_jobs(app: Arc<App>) -> Result<()> {
    let mut awake: Option<ps_metrics::KeepAwake> = None;
    let mut last: std::collections::HashMap<PeerId, f64> = Default::default();
    let mut silent = 0u32;
    let mut n = 0u32;
    loop {
        sleep(Duration::from_secs(1)).await;
        n = n.wrapping_add(1);
        if app.hub.read(|s| s.check_clock()).await? {
            app.changed().await?;
        }
        let (running, stay, changed) = app
            .hub
            .read(|s| {
                let now = s.steady();
                s.book.expire(now);
                let old: Vec<JobId> =
                    s.shared.iter().filter(|(k, x)| !x.running && s.book.get(k).is_none()).map(|(k, _)| k.clone()).collect();
                for id in &old {
                    s.end_shared(id, JobState::Stopped { message: String::new() })?;
                }
                let v: Vec<(PeerId, JobId)> =
                    s.shared.iter().filter(|(_, x)| x.running && !x.state.ended()).map(|(k, x)| (x.user.clone(), k.clone())).collect();
                Ok((v, s.meta.policy.stay_awake, !old.is_empty()))
            })
            .await?;
        if changed {
            app.limit_wake.notify_one();
        }
        if running.is_empty() {
            (awake, silent) = (None, 0);
            last.clear();
            continue;
        }
        if stay && awake.is_none() {
            awake = ps_metrics::KeepAwake::new("Corevoy: someone is using this PC").map_err(|e| tracing::warn!("stay awake: {e}")).ok();
        } else if !stay {
            awake = None;
        }
        let mut lost = false;
        for (user, job) in &running {
            lost |= refresh(&app, user, job).await.is_err();
        }
        silent = if lost { silent + 1 } else { 0 };
        if silent >= 60 {
            for (_, id) in running {
                let message = format!("The {} on this PC was stopped", ps_core::pc::SPACE);
                app.hub.with(move |s| s.end_shared(&id, JobState::Stopped { message })).await?;
            }
            app.limit_wake.notify_one();
            continue;
        }
        if n.is_multiple_of(5) {
            if let Ok(space) = app.space() {
                if let Ok(Ok(usage)) = timeout(Duration::from_secs(10), space.usage()).await {
                    let used: Vec<(PeerId, f32, u64)> = usage
                        .into_iter()
                        .map(|(p, u)| {
                            let before = last.insert(p.clone(), u.cpu_secs).unwrap_or(u.cpu_secs);
                            (p, (u.cpu_secs - before).max(0.0) as f32, u.ram_mib)
                        })
                        .collect();
                    app.hub.with(move |s| s.note_usage(&used, 5.0)).await?;
                }
            }
        }
    }
}
impl State {
    /// Use is measured per space. With several jobs in one space it is divided by their threads.
    fn note_usage(&mut self, used: &[(PeerId, f32, u64)], secs: f32) -> Result<()> {
        let now = self.steady();
        let threads = self.facts.threads.max(1) as f32;
        let sum: f32 = used.iter().map(|u| u.1).sum();
        self.metrics.cpu_shared_pct = (sum / secs / threads * 100.0).min(100.0);
        self.metrics.ram_shared_mib = used.iter().map(|u| u.2).sum();
        for (p, cpu, ram) in used {
            let jobs: Vec<JobId> =
                self.shared.iter().filter(|(_, x)| x.user == *p && x.running && !x.state.ended()).map(|(k, _)| k.clone()).collect();
            let all: u32 = jobs.iter().map(|j| self.shared[j].spec.need.threads).sum();
            for j in &jobs {
                if let Some(x) = self.shared.get_mut(j) {
                    x.cpu_secs += cpu * x.spec.need.threads as f32 / all.max(1) as f32;
                    x.ram_mib = (jobs.len() == 1).then_some(*ram);
                }
            }
            // "Nonstop": at least 80 % of the reserved threads busy, without a break.
            let busy = *cpu / secs >= 0.8 * all.max(1) as f32;
            if let Some(r) = self.spaces.get_mut(p) {
                r.busy_since = if busy { r.busy_since.or(Some(now)) } else { None };
            }
        }
        Ok(())
    }
}
