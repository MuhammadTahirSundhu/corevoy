//! Keeps the connection to our private Ubuntu, and tells it the limits.
use crate::{
    app::{blocking, App},
    state::*,
};
use ps_core::{
    api::SetupView,
    audit::Kind,
    policy::fair_weights,
    traits::{SpaceLimits, Spaces},
    trust::Access,
    types::*,
};
use std::{
    collections::HashMap,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::time::{sleep, timeout};

/// What the private Ubuntu was told last.
#[derive(Default)]
pub struct Applied {
    total: Option<Power>,
    users: HashMap<PeerId, SpaceLimits>,
}
impl Applied {
    pub fn forget(&mut self, user: &PeerId) {
        self.users.remove(user);
    }
}

impl State {
    /// Limits of each person who has a job or a reservation here now.
    pub fn space_limits(&self) -> Vec<(PeerId, SpaceLimits)> {
        let open: Vec<&Shared> = self.shared.values().filter(|s| !s.state.ended()).collect();
        let mut users: Vec<PeerId> = open.iter().map(|s| s.user.clone()).collect();
        users.sort();
        users.dedup();
        // A guest works in the giver's part: both together get the weight of one person.
        let payer = |u: &PeerId| open.iter().find(|s| s.user == *u).and_then(|s| s.giver.clone()).unwrap_or_else(|| u.clone());
        let payers: Vec<PeerId> = users.iter().map(payer).collect();
        let weights: HashMap<PeerId, u8> = fair_weights(&self.meta.policy, &payers).into_iter().collect();
        users
            .iter()
            .zip(&payers)
            .map(|(u, p)| {
                let same = payers.iter().filter(|x| *x == p).count().clamp(1, 10) as u8;
                let mut power = Power { disk_mib: self.meta.policy.max.disk_mib, threads: self.limit.threads.max(1), ..Default::default() };
                for s in open.iter().filter(|s| s.user == *u) {
                    power.ram_mib += s.spec.need.ram_mib;
                    power.vram_mib += s.spec.need.vram_mib;
                }
                if let Ok(Access::Guest { pass, .. }) = self.trust.access(&self.me, u, self.access_now()) {
                    power.threads = power.threads.min(pass.limit.threads.max(1));
                    power.disk_mib = power.disk_mib.min(pass.limit.disk_mib);
                }
                let weight = (weights.get(p).copied().unwrap_or(5) / same).max(1);
                (u.clone(), SpaceLimits { power, weight, internet: self.internet_for(u) })
            })
            .collect()
    }
}

/// Makes the space of `user` with the limits of now. Used when a job is accepted.
pub async fn ensure(app: &Arc<App>, user: &PeerId) -> Result<()> {
    let space = app.space()?;
    // One at a time: two first uses at once would only fight for the disk.
    let mut done = app.limits.lock().await;
    let u = user.clone();
    let mine = app.hub.read(move |s| Ok(s.space_limits().into_iter().find(|(p, _)| *p == u))).await?;
    let (_, l) = mine.ok_or_else(|| PsError::Expired("The reservation has ended. Start the job again".into()))?;
    timeout(Duration::from_secs(600), space.ensure(user, &l)).await.map_err(|_| PsError::NotReady("Making the space took too long".into()))??;
    done.users.insert(user.clone(), l);
    Ok(())
}

/// Tells the private Ubuntu what changed since the last time.
pub async fn apply(app: &Arc<App>) -> Result<()> {
    let Ok(space) = app.space() else { return Ok(()) };
    let mut done = app.limits.lock().await;
    let (total, users) = app
        .hub
        .read(|s| {
            let used = s.book.used();
            // Never below what running jobs were promised in memory; processor time can shrink.
            let total = Power {
                threads: s.limit.threads.max(1),
                ram_mib: s.limit.ram_mib.max(used.ram_mib),
                vram_mib: s.limit.vram_mib.max(used.vram_mib),
                disk_mib: s.meta.policy.max.disk_mib,
            };
            Ok((total, s.space_limits()))
        })
        .await?;
    let time = Duration::from_secs(30);
    let late = |_| PsError::NotReady(format!("The {} did not answer", ps_core::pc::SPACE));
    if done.total != Some(total) {
        timeout(time, space.set_total(&total)).await.map_err(late)??;
        done.total = Some(total);
    }
    done.users.retain(|u, _| users.iter().any(|(p, _)| p == u));
    for (u, l) in users {
        // People without a space yet get theirs in `ensure`.
        if done.users.get(&u).is_some_and(|old| *old != l) {
            timeout(time, space.set_limits(&u, &l)).await.map_err(late)??;
            done.users.insert(u, l);
        }
    }
    Ok(())
}

async fn connect(app: &App) -> Result<Arc<dyn Spaces>> {
    #[cfg(feature = "fake")]
    if app.cfg.fake_spaces {
        return Ok(ps_box::FakeSpaces::open(&app.cfg.data.join("fake-spaces")).await?);
    }
    Ok(ps_box::LocalSpaces::connect(&app.cfg.data).await?)
}

/// Setup result for the window.
pub async fn set_setup(app: &App, v: SetupView) -> Result<()> {
    let set = move |s: &mut State| {
        s.spaces_ready = matches!(v, SetupView::Ready { .. });
        s.setup = v;
        Ok(())
    };
    app.hub.with(set).await
}
pub async fn close(app: &App) {
    app.spaces.send_replace(None);
    *app.limits.lock().await = Applied::default();
}

/// Gives memory and disk space of our Ubuntu back to Windows while nobody needs it.
struct Rest {
    /// The Ubuntu is off, but the disk file is still in use by Windows: try again.
    pending: bool,
    next: Instant,
}
impl Rest {
    fn on(app: &App) -> bool { !app.cfg.fake_spaces && app.cfg.instance == "main" }
    fn busy(s: &mut State) -> Result<bool> { Ok(s.shared.values().any(|x| x.running || !x.state.ended())) }
    /// After the connection was closed: stops the Ubuntu and makes its disk file smaller.
    async fn stop(&mut self) {
        let r = ps_box::LocalSpaces::rest().await;
        self.pending = matches!(r, Ok(false));
        self.next = Instant::now() + Duration::from_secs(600);
        if let Err(e) = r {
            tracing::warn!("disk space could not be given back: {e}");
        }
    }
    async fn again(&mut self) {
        if self.pending && Instant::now() >= self.next {
            self.pending = matches!(ps_box::LocalSpaces::shrink().await, Ok(false));
            self.next = Instant::now() + Duration::from_secs(600);
        }
    }
    /// While sharing stays on: looks once an hour, and stops the Ubuntu for a moment at most once a
    /// day, only when no job is there.
    async fn look(&mut self, app: &App) -> Result<()> {
        if Instant::now() < self.next || app.hub.read(Self::busy).await? {
            return Ok(());
        }
        self.next = Instant::now() + Duration::from_secs(3600);
        if !ps_box::LocalSpaces::wasteful().await.unwrap_or(false) {
            return Ok(());
        }
        close(app).await;
        if !app.hub.read(Self::busy).await? {
            self.stop().await;
            self.next = Instant::now() + Duration::from_secs(86_400);
        }
        Ok(())
    }
}

/// Free disk for a newer base system beside the old one.
const UPDATE_DISK_MB: u64 = 8000;
/// A new version of the app can bring new programs for the spaces. They are made beside the old ones
/// while the spaces go on working; a failure changes nothing and is tried again later.
async fn update(app: &Arc<App>, next: &mut Instant) -> Result<()> {
    if app.cfg.fake_spaces || !ps_box::LocalSpaces::old() || Instant::now() < *next || app.hub.read(Rest::busy).await? {
        return Ok(());
    }
    *next = Instant::now() + Duration::from_secs(3600);
    if blocking(|| Ok(ps_metrics::check_pc())).await?.disk_free_mb < UPDATE_DISK_MB {
        tracing::info!("the programs for the spaces are not updated: too little free disk");
        return Ok(());
    }
    let me = app.clone();
    app.spawn("update of the spaces", async move {
        let (tx, mut rx) = tokio::sync::mpsc::channel(16);
        let drain = async { while rx.recv().await.is_some() {} };
        let (r, ()) = tokio::join!(ps_box::LocalSpaces::install(&me.cfg.data, None, tx), drain);
        r?;
        me.hub.with(|s| s.log_app(Kind::Access, "Programs for shared jobs updated", "Postgres and Redis can be used in tests now", true)).await?;
        me.changed().await
    });
    Ok(())
}

/// Connects while it is needed, and starts the Ubuntu again when it stopped (for example after
/// the owner ran "wsl --shutdown").
pub async fn keep(app: Arc<App>) -> Result<()> {
    let mut pause = 1u64;
    let mut rest = Rest { pending: false, next: Instant::now() + Duration::from_secs(1200) };
    let real = Rest::on(&app);
    let mut newer = Instant::now() + Duration::from_secs(if app.cfg.instance == "main" { 120 } else { 5 });
    let needed = |s: &mut State| {
        let work = s.shared.values().any(|x| x.running && !x.state.ended()) || s.space_work();
        Ok((s.meta.lend || work || s.results_until > s.steady()) && !matches!(s.setup, SetupView::Installing { .. }))
    };
    loop {
        let mut rev = app.trust_rev.subscribe();
        let want = app.hub.read(needed).await?;
        let open = app.spaces.borrow().clone();
        let mut wait = 30;
        match open {
            Some(_) if !want => {
                close(&app).await;
                // Not if it is needed again already, or the setup has just begun.
                if real && !app.hub.read(needed).await? && !app.hub.read(Rest::busy).await? {
                    rest.stop().await;
                }
            }
            Some(sp) => {
                if !matches!(timeout(Duration::from_secs(20), sp.ready()).await, Ok(Ok(_))) {
                    close(&app).await;
                    app.hub.with(|s| s.log_app(Kind::Problem, &format!("{} stopped", ps_core::pc::SPACE_NAME), "It is started again", false)).await?;
                    set_setup(&app, SetupView::Failed { message: format!("The {} stopped. It is started again", ps_core::pc::SPACE) }).await?;
                    wait = 0;
                } else {
                    update(&app, &mut newer).await?;
                    if real { rest.look(&app).await?; }
                    wait = if app.spaces.borrow().is_none() { 0 } else { 30 };
                }
            }
            None if want => {
                let r = async {
                    let sp = connect(&app).await?;
                    let v = sp.ready().await?;
                    Ok((sp, v))
                };
                match r.await {
                    Ok((sp, space_version)) => {
                        pause = 1;
                        // The disk was away when the program started.
                        if real && app.hub.read(|s| Ok(s.facts.disk_total_mb == 0)).await? {
                            let f = blocking(|| Ok(ps_metrics::facts())).await?;
                            app.hub.with(move |s| { s.facts = f; Ok(()) }).await?;
                        }
                        if let Err(e) = reconcile(&app, &sp).await {
                            tracing::warn!("the spaces could not be compared with our books: {e}");
                        }
                        app.spaces.send_replace(Some(sp));
                        set_setup(&app, SetupView::Ready { space_version }).await?;
                        app.changed().await?;
                        rev.mark_unchanged();
                    }
                    Err(e) => {
                        failed(&app, e).await?;
                        // A disk that comes back is found soon.
                        let away = app.hub.read(|s| Ok(matches!(s.setup, SetupView::DiskAway { .. }))).await?;
                        pause = (pause * 2).min(if away { 5 } else { 60 });
                        wait = pause;
                    }
                }
            }
            None if real => rest.again().await,
            None => {}
        }
        // Turning sharing on or off wakes this up at once.
        let end = Instant::now() + Duration::from_secs(wait);
        while Instant::now() < end && app.hub.read(needed).await? == want {
            let _ = timeout(end.saturating_duration_since(Instant::now()), rev.changed()).await;
        }
        sleep(Duration::from_millis(100)).await;
    }
}
/// The connection for fetching finished results. Opens it again if lending was turned off or the
/// PC has just started; answers before the other side stops waiting (30 s).
pub async fn for_results(app: &App) -> Result<Arc<dyn Spaces>> {
    app.hub
        .read(|s| {
            s.results_until = s.steady() + 600;
            Ok(())
        })
        .await?;
    let mut open = app.spaces.subscribe();
    if let Some(s) = open.borrow_and_update().clone() {
        return Ok(s);
    }
    app.trust_rev.send_modify(|v| *v += 1);
    let _ = timeout(Duration::from_secs(25), open.wait_for(|s| s.is_some())).await;
    // If it is still not there, the other PC asks again.
    let now = open.borrow().clone();
    now.ok_or_else(|| PsError::NotReachable(format!("The {} is starting", ps_core::pc::SPACE)))
}
async fn failed(app: &App, e: PsError) -> Result<()> {
    tracing::warn!("place for spaces: {e}");
    // A running setup, or the reason why it failed, stays visible: the regular look must not write over it.
    let keep = |s: &SetupView| matches!(s, SetupView::Installing { .. }) || matches!(s, SetupView::Failed { message } if !message.contains("stopped"));
    if matches!(e, PsError::NotFound(_)) && app.hub.with(move |s| Ok(keep(&s.setup))).await? {
        return Ok(());
    }
    let away = if app.cfg.fake_spaces { None } else { blocking(|| Ok(ps_box::LocalSpaces::away())).await? };
    let v = match e {
        _ if away.is_some() => SetupView::DiskAway { disk: away.unwrap_or_default() },
        PsError::NotFound(_) => missing(&blocking(|| Ok(ps_metrics::check_pc())).await?),
        e => SetupView::Failed { message: e.sentence() },
    };
    set_setup(app, v).await
}
pub fn missing(c: &ps_core::api::SetupCheck) -> SetupView {
    SetupView::Missing { wsl: c.wsl, virtualization: c.virtualization, disk_ok: c.disks.iter().map(|d| d.free_mb).fold(c.disk_free_mb, u64::max) >= ps_metrics::SETUP_DISK_MB }
}
/// Makes the spaces match our books: no job runs that ended or that we do not know, and no space is
/// left of a person we have no record of (after a crash, or when our data was deleted).
pub async fn reconcile(app: &Arc<App>, space: &Arc<dyn Spaces>) -> Result<()> {
    // All instances of one Windows user share the Ubuntu; only the real one may clean up after others.
    let all = app.cfg.fake_spaces || app.cfg.instance == "main";
    // First the list, then the books: a new job or space is in the books before it starts.
    for (u, j) in space.jobs().await? {
        let (user, job) = (u.clone(), j.clone());
        let over = move |s: &mut State| Ok(s.shared.get(&job).filter(|x| x.user == user).map_or(all, |x| x.state.ended()));
        if app.hub.read(over).await? {
            let _ = space.stop(&u, &j).await;
        }
    }
    if !all {
        return Ok(());
    }
    for (p, _) in space.usage().await? {
        let mut told = app.limits.lock().await;
        let peer = p.clone();
        if app.hub.read(move |s| Ok(s.spaces.contains_key(&peer))).await? {
            continue;
        }
        told.forget(&p);
        space.forget(&p, None).await?;
        app.hub.with(move |s| { let name = s.person_of(&p); s.log_app(Kind::File, "Leftover space deleted", &name, true) }).await?;
    }
    Ok(())
}
