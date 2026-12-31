//! Requests of the window and the command line.
use crate::{
    app::{blocking, App},
    groups, projects,
    spaces::{missing, set_setup},
    state::*,
    user::NewJob,
};
use ps_core::{api::*, audit::Kind, peer::PeerRequest, trust::Edit, types::*};
use serde::Serialize;
use serde_json::Value;
use std::{sync::Arc, time::Duration};

fn ok(v: impl Serialize) -> Result<Value> {
    serde_json::to_value(v).map_err(|e| PsError::Internal(e.to_string()))
}

pub async fn call(app: &Arc<App>, client: u64, req: Request) -> Result<Value> {
    use Request as Q;
    match req {
        Q::Subscribe | Q::JobOutput { .. } | Q::JobInput { .. } | Q::ResizeJob { .. } => Err(PsError::Internal("wrong order".into())),
        Q::DirectOn { peer, agents } => ok(crate::direct::turn_on(app, peer, agents).await?),
        Q::DirectOff => ok(crate::direct::turn_off(app).await?),
        Q::DirectHello { peer, agent } => ok(crate::direct::hello(app, &peer, agent).await?),
        Q::DirectRun { peer, command, folder, cols, rows, agent } => {
            let size = (cols.clamp(1, 1000), rows.clamp(1, 1000));
            ok(crate::direct::run(app, client, crate::direct::RunAsk { peer, command, folder, size, agent }).await?)
        }
        Q::DirectList { peer, path, agent } => ok(crate::direct::list(app, &peer, path, agent).await?),
        Q::DirectGet { peer, path, to, agent } => ok(crate::direct::get(app, client, &peer, path, to, agent).await?),
        Q::DirectPut { peer, path, folder, replace, agent } => ok(crate::direct::put(app, client, &peer, path, folder, replace, agent).await?),
        Q::DirectStop { id } => ok(app.hub.with(move |s| s.direct_stop(&id)).await?),
        Q::AgentsOn => ok(app.hub.read(|s| Ok(s.meta.settings.agents)).await?),
        Q::GetState => {
            let (v, new) = app
                .hub
                .read(|s| {
                    let new = !s.wants_offers();
                    s.interest_until = s.steady() + 600;
                    Ok((ok(s.view())?, new))
                })
                .await?;
            if new {
                app.watch_rev.send_modify(|v| *v += 1);
            }
            Ok(v)
        }
        Q::SetProfile { person, pc_name } => {
            let (person, pc_name) = (clean_name(&person, 40), clean_name(&pc_name, 40));
            if person.is_empty() || pc_name.is_empty() {
                return Err(PsError::BadInput("Please type a name".into()));
            }
            app.hub
                .with(move |s| {
                    (s.meta.person, s.meta.pc_name) = (person, pc_name);
                    s.save_meta()
                })
                .await?;
            ok(app.changed().await?)
        }
        Q::SetRoles { borrow, lend } => {
            app.hub
                .with(move |s| {
                    let was = (s.meta.borrow, s.meta.lend);
                    (s.meta.borrow, s.meta.lend, s.meta.policy.enabled) = (borrow, lend, lend);
                    s.save_meta()?;
                    if was.1 != lend {
                        s.log_me(Kind::Power, if lend { "Sharing turned on" } else { "Sharing turned off" }, "", true, None)?;
                    }
                    if was.0 != borrow {
                        s.log_me(Kind::Power, if borrow { "Using power turned on" } else { "Using power turned off" }, "", true, None)?;
                    }
                    Ok(())
                })
                .await?;
            ok(app.changed().await?)
        }
        Q::SetPolicy { policy } => {
            app.hub.with(move |s| s.set_policy(policy)).await?;
            ok(app.changed().await?)
        }
        Q::Pause { finish, until } => {
            app.hub
                .with(move |s| {
                    if until.is_some_and(|t| t <= s.now()) {
                        return Err(PsError::BadInput("The end of the pause is in the past".into()));
                    }
                    (s.meta.paused, s.meta.pause_finish, s.meta.paused_until) = (true, finish, until);
                    s.save_meta()?;
                    s.log_me(Kind::Power, "Sharing paused", if finish { "Running jobs may finish" } else { "Running jobs were stopped" }, true, None)
                })
                .await?;
            ok(app.changed().await?)
        }
        Q::Resume => {
            app.hub
                .with(|s| {
                    (s.meta.paused, s.meta.paused_until) = (false, None);
                    s.save_meta()?;
                    s.log_me(Kind::Power, "Sharing goes on", "", true, None)
                })
                .await?;
            ok(app.changed().await?)
        }
        Q::SetSettings { settings } => ok(set_settings(app, settings).await?),
        Q::CheckPc => {
            let c = blocking(|| Ok(ps_metrics::check_pc())).await?;
            let busy = app.hub.read(|s| Ok(s.spaces_ready || matches!(s.setup, SetupView::Installing { .. } | SetupView::DiskAway { .. }))).await?;
            if !busy && !c.ready {
                set_setup(app, missing(&c)).await?;
            }
            ok(c)
        }
        Q::InstallSpace => ok(install(app, None).await?),
        Q::InstallSpaceOn { disk } => ok(install(app, Some(disk)).await?),
        Q::RemoveSpace => ok(remove(app).await?),

        Q::CreateGroup { name, personal } => ok(groups::create(app, name, personal).await?),
        Q::Invite { group } => ok(groups::invite(app, group).await?),
        Q::CancelInvite => ok(groups::cancel_invite(app).await?),
        Q::Join { code_or_link } => ok(groups::join(app, code_or_link).await?),
        Q::ApprovePair { pair, yes } => ok(groups::approve(app, pair, yes).await?),
        Q::RemoveMember { group, peer } => ok(groups::edit(app, group, Edit::Remove { peer }, "Removed from the group").await?),
        Q::RestoreMember { group, peer } => ok(groups::edit(app, group, Edit::Restore { peer }, "Brought back into the group").await?),
        Q::SetOwner { group, peer, owner } => {
            ok(groups::edit(app, group, Edit::SetOwner { peer, owner }, if owner { "Made a group owner" } else { "No longer a group owner" }).await?)
        }
        Q::LeaveGroup { group } => ok(groups::leave(app, group).await?),
        Q::UseRecovery { group, code } => ok(groups::use_recovery(app, group, code).await?),
        Q::CreatePass { group, sharer, limit, expires } => ok(groups::create_pass(app, group, sharer, limit, expires).await?),
        Q::CancelPass { pass } => ok(groups::cancel_pass(app, pass).await?),

        Q::AddProject { path } => ok(projects::add(app, path).await?),
        Q::RemoveProject { project } => ok(projects::remove(app, project).await?),
        Q::SetProject { project, tool, test_command, copy_env } => {
            app.hub
                .with(move |s| {
                    let p = s.projects.get_mut(&project).ok_or_else(projects::unknown)?;
                    (p.tool, p.test_command, p.copy_env) = (tool, clean_name(&test_command, 1000), copy_env);
                    s.save_project(&project)
                })
                .await?;
            Ok(Value::Null)
        }
        Q::DeleteCopy { project, sharer } => {
            app.net()?.call(&sharer, PeerRequest::Forget { project: Some(project.clone()) }).await?;
            app.hub
                .with(move |s| {
                    if let Some(p) = s.projects.get_mut(&project) {
                        p.copies.retain(|c| c.0 != sharer);
                    }
                    s.save_project(&project)
                })
                .await?;
            Ok(Value::Null)
        }
        Q::AgreePc { peer, yes } => {
            app.hub
                .with(move |s| {
                    if !s.sharers().contains(&peer) {
                        return Err(PsError::NotFound("This PC is not in a group with you".into()));
                    }
                    let was = s.meta.agreed.contains(&peer);
                    s.meta.agreed.retain(|p| *p != peer);
                    if yes {
                        s.meta.agreed.push(peer.clone());
                    }
                    s.save_meta()?;
                    if was != yes {
                        let what = if yes { "Agreed: the owner of this PC can read what is sent there" } else { "No more files go to this PC" };
                        s.log_me(Kind::Access, what, &s.pc_name(&peer), true, None)?;
                    }
                    Ok(())
                })
                .await?;
            app.jobs_wake.notify_one();
            ok(app.changed().await?)
        }
        Q::ListChanges { job } => {
            app.hub
                .read(move |s| {
                    let mut v: Vec<FileChange> = vec![];
                    let parts: Vec<JobId> = s.parts(&job).iter().map(|c| c.spec.id.clone()).collect();
                    for id in std::iter::once(job).chain(parts) {
                        v.extend(s.store.get::<Vec<FileChange>>("changes", &id.0)?.unwrap_or_default());
                    }
                    ok(v)
                })
                .await
        }
        Q::ListConflicts => app.hub.read(|s| ok(s.conflicts.values().collect::<Vec<_>>())).await,
        Q::ResolveConflict { conflict, choice } => ok(projects::resolve(app, conflict, choice).await?),
        Q::ListVersions { project } => {
            let versions = app.versions.clone();
            ok(blocking(move || versions.list(&project)).await?)
        }
        Q::RestoreVersion { version } => ok(projects::restore(app, version).await?),
        Q::ReviewFile { job, path, accept } => {
            let mut r = projects::review(app, job, vec![path], accept).await?;
            r.failed.pop().map_or(Ok(Value::Null), |f| Err(f.error))
        }
        Q::ReviewFiles { job, paths, accept } => ok(projects::review(app, job, paths, accept).await?),

        Q::StartJob { name, kind, project, argv, need, sharer, interactive, tool, ports, frames, cwd, with_client } => {
            let client = with_client.unwrap_or(false).then_some(client);
            let n = NewJob { name, kind, project, argv, cwd: cwd.unwrap_or_default(), need, sharer, interactive, tool, ports, frames, client };
            // What a PC offers is up to a second old: a job that just ended may still be in it.
            let start = std::time::Instant::now();
            let id = loop {
                let n = n.clone();
                match app.hub.with(move |s| s.new_job(n)).await {
                    Err(e) if crate::user::try_again(&e).is_some_and(|t| start.elapsed() < t) => {
                        tokio::time::sleep(Duration::from_millis(200)).await;
                    }
                    r => break r?,
                }
            };
            app.jobs_wake.notify_one();
            app.watch_rev.send_modify(|v| *v += 1);
            ok(id)
        }
        Q::StopJob { job } => {
            let j = job.clone();
            // The owner of this PC may stop work of others here.
            if let Some(user) = app.hub.read(move |s| Ok(s.shared.get(&j).filter(|x| !x.state.ended()).map(|x| x.user.clone()))).await? {
                return ok(crate::sharer::stop(app, &user, &job, "The owner of the PC stopped it").await?);
            }
            app.hub.with(move |s| s.stop_job(&job)).await?;
            app.jobs_wake.notify_one();
            Ok(Value::Null)
        }
        q @ (Q::RerunJob { .. } | Q::ContinueJob { .. }) => {
            let id = app.hub.with(move |s| match &q {
                Q::ContinueJob { job } => s.go_on(job),
                Q::RerunJob { job } => s.rerun(job),
                _ => Err(PsError::BadInput("Wrong request".into())),
            }).await?;
            app.jobs_wake.notify_one();
            app.watch_rev.send_modify(|v| *v += 1);
            ok(id)
        }

        Q::ListAudit { kind, before, limit } => app.hub.read(move |s| ok(s.store.audit_page(kind, before, limit)?)).await,
        Q::CheckAudit => app.hub.with(|s| ok(s.check_log()?)).await,
        Q::MakeReport => ok(crate::report::make(app).await?),
        Q::DiskUse => ok(crate::upkeep::disk(app).await?),
        Q::CleanDisk => {
            crate::upkeep::clean(app).await?;
            ok(crate::upkeep::disk(app).await?)
        }
        Q::ClaudeHook { enable, project } => ok(projects::claude_hook(app, enable, project).await?),
    }
}

impl State {
    fn set_policy(&mut self, mut p: SharePolicy) -> Result<()> {
        if p.hours.len() != 24 {
            return Err(PsError::BadInput("The hours need 24 entries".into()));
        }
        if p.weights.len() > 1000 || p.no_internet.len() > 1000 {
            return Err(PsError::BadInput("Too many people in the list".into()));
        }
        let f = &self.facts;
        if f.threads > 0 {
            p.max.threads = p.max.threads.min(f.threads);
        }
        if f.ram_mib > 0 {
            p.max.ram_mib = p.max.ram_mib.min(f.ram_mib);
        }
        p.max.vram_mib = lendable_vram(p.max.vram_mib.min(f.vram_mib.unwrap_or(0)));
        p.gpu_pct = p.gpu_pct.min(100);
        p.weights.iter_mut().for_each(|w| w.1 = w.1.clamp(1, 10));
        self.meta.lend = p.enabled;
        let detail = format!(
            "{} up to {} threads, {} MiB RAM, {} MiB graphics memory, {} MiB disk",
            if p.mode == ShareMode::Automatic { "Automatic," } else { "Fixed," },
            p.max.threads,
            p.max.ram_mib,
            p.max.vram_mib,
            p.max.disk_mib
        );
        let same = self.meta.policy == p;
        self.meta.policy = p;
        self.save_meta()?;
        if same {
            return Ok(());
        }
        self.log_me(Kind::Power, "Limits set", &detail, true, None)
    }
}

async fn set_settings(app: &Arc<App>, mut n: Settings) -> Result<()> {
    n.audit_days = n.audit_days.clamp(7, 3650);
    let old = app.hub.read(|s| Ok(s.meta.settings.clone())).await?;
    if n.start_with_windows != old.start_with_windows {
        // Test copies never touch the registry.
        if app.cfg.instance != "main" || app.cfg.own_data_dir {
            return Err(PsError::NotAllowed("Only the normal installation can start by itself".into()));
        }
        let on = n.start_with_windows;
        blocking(move || {
            let exe = std::env::current_exe().map_err(|e| PsError::Internal(e.to_string()))?;
            let command = format!("\"{}\"", exe.display());
            crate::os::set_autostart("Corevoy", on.then_some(command.as_str()))
        })
        .await?;
    }
    if n.relay != old.relay {
        app.net()?.set_relay(n.relay.clone()).await?;
    }
    let agents = n.agents != old.agents;
    app.hub
        .with(move |s| {
            if n.agents != s.meta.settings.agents {
                s.log_me(Kind::Access, if n.agents { "Coding agents turned on" } else { "Coding agents turned off" }, "", true, None)?;
            }
            if n.relay != s.meta.settings.relay {
                s.log_me(Kind::Access, if n.relay == Relay::Off { "Relay turned off" } else { "Relay turned on" }, "", true, None)?;
            }
            s.meta.settings = n;
            s.save_meta()?;
            s.prune_log()
        })
        .await?;
    if agents {
        projects::sync_agents(app).await?;
    }
    Ok(())
}

/// The setup needs room for Ubuntu and for the files of other people; a half full setup helps nobody.
fn room_for_setup(free_mb: u64) -> Result<()> {
    let need = ps_metrics::SETUP_DISK_MB;
    if free_mb >= need {
        return Ok(());
    }
    Err(PsError::NotReady(format!("Not enough free disk: {} GB are free and the setup needs {} GB. Free some space, then try again", free_mb / 1000, need / 1000)))
}

async fn install(app: &Arc<App>, disk: Option<String>) -> Result<()> {
    if !app.cfg.fake_spaces && !app.hub.read(|s| Ok(s.spaces_ready)).await? {
        if let Some(disk) = blocking(|| Ok(ps_box::LocalSpaces::away())).await? {
            let e = PsError::NotReady(format!("Disk {disk} is not here yet"));
            crate::spaces::set_setup(app, SetupView::DiskAway { disk }).await?;
            return Err(e);
        }
        let c = blocking(|| Ok(ps_metrics::check_pc())).await?;
        let free = match &disk {
            None => c.disk_free_mb,
            Some(d) => c.disks.iter().find(|x| x.letter == *d).ok_or_else(|| PsError::NotAllowed("This disk cannot be used. Choose another one".into()))?.free_mb,
        };
        room_for_setup(free)?;
    }
    let start = app
        .hub
        .with(|s| {
            if s.spaces_ready || matches!(s.setup, SetupView::Installing { .. }) {
                return Ok(false);
            }
            s.setup = SetupView::Installing { step: "Starting".into(), pct: 0 };
            s.log_me(Kind::Access, "Setup started", "", true, None)?;
            Ok(true)
        })
        .await?;
    if !start {
        return Ok(());
    }
    app.trust_rev.send_modify(|v| *v += 1);
    let app2 = app.clone();
    app.spawn("setup", async move {
        let (tx, mut rx) = tokio::sync::mpsc::channel(16);
        let app3 = app2.clone();
        let show = async move {
            while let Some((step, pct)) = rx.recv().await {
                let _ = set_setup(&app3, SetupView::Installing { step, pct }).await;
            }
        };
        let fake = app2.cfg.fake_spaces;
        let work = async {
            if fake {
                drop(tx);
                return Ok(());
            }
            ps_box::LocalSpaces::install(&app2.cfg.data, disk.as_deref(), tx).await
        };
        let (r, ()) = tokio::join!(work, show);
        let v = match &r {
            // The connection follows by itself as soon as sharing is on.
            Ok(()) => SetupView::Ready { space_version: String::new() },
            // Nothing can go on before a restart of Windows.
            Err(PsError::NotReady(m)) if m.to_lowercase().contains("restart") => SetupView::NeedsRestart,
            Err(e) => SetupView::Failed { message: e.sentence() },
        };
        // Another disk can be the one that counts now.
        let facts = if fake { None } else { Some(blocking(|| Ok(ps_metrics::facts())).await?) };
        app2.hub
            .with(move |s| {
                if let Some(f) = facts { s.facts = f; }
                s.setup = v;
                s.log_app(Kind::Access, "Setup ended", "", r.is_ok())
            })
            .await?;
        app2.changed().await
    });
    Ok(())
}
async fn remove(app: &Arc<App>) -> Result<()> {
    app.hub
        .with(|s| {
            (s.meta.lend, s.meta.policy.enabled) = (false, false);
            s.save_meta()?;
            s.log_me(Kind::Access, &format!("{} removed", ps_core::pc::SPACE_NAME), "All copies and sign-ins of others are deleted", true, None)
        })
        .await?;
    app.changed().await?;
    crate::spaces::close(app).await;
    if !app.cfg.fake_spaces {
        ps_box::LocalSpaces::remove(&app.cfg.data).await?;
    }
    app.hub
        .with(|s| {
            let all: Vec<PeerId> = s.spaces.keys().cloned().collect();
            s.spaces.clear();
            all.iter().try_for_each(|p| s.save_space(p))?;
            s.spaces_ready = false;
            s.setup = SetupView::Unknown;
            Ok(())
        })
        .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn setup_needs_room_on_the_disk() {
        assert!(room_for_setup(15_000).is_ok());
        let e = room_for_setup(14_999).err().map(|e| e.to_string()).unwrap_or_default();
        assert!(e.contains("14 GB are free and the setup needs 15 GB"), "{e}");
        // "restart" in the text would be shown as "restart Windows".
        assert!(!e.contains("restart"));
    }
}
