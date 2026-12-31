//! Work that comes back: permissions, the lease of groups, old entries, disk, comparing logs.
use crate::{
    app::{blocking, App},
    state::*,
};
use ps_core::{api::DiskView, audit, audit::Kind, peer::*, types::*};
use std::{collections::BTreeSet, path::Path, sync::Arc, time::Duration};
use tokio::time::{sleep, timeout};

const VERSION_DAYS: u32 = 30;
/// Not a limit for the jobs in `State::keep_versions`.
const VERSION_MB: u64 = 2048;

pub async fn run(app: Arc<App>) -> Result<()> {
    let mut n = 0u64;
    app.hub.with(|s| s.check_log().map(|_| ())).await?;
    loop {
        // Every step on its own: one that fails must not stop the others.
        if let Err(e) = step(&app, n).await {
            tracing::warn!("upkeep: {e}");
        }
        n += 1;
        sleep(Duration::from_secs(30)).await;
    }
}
async fn step(app: &Arc<App>, n: u64) -> Result<()> {
    let app2 = app.clone();
    let (news, actions) = app
        .hub
        .read(move |s| {
            let known: std::collections::HashSet<PeerId> = s.known_peers().into_iter().collect();
            let mut news = known != *app2.known.read().unwrap_or_else(|e| e.into_inner());
            let actions = s.enforce()?;
            news |= s.renew()?;
            let now = s.steady();
            let old = s.pairs.len();
            s.pairs.retain(|_, p| p.at + 900 > now);
            s.dirty |= old != s.pairs.len();
            Ok((news, actions))
        })
        .await?;
    app.act_on(actions);
    if news {
        app.changed().await?;
    }
    // PCs that only call us (guests) are off when their connection is gone.
    let net = app.net()?.clone();
    let quiet: Vec<PeerId> = app.hub.read(|s| Ok(s.peers.iter().filter(|(_, p)| p.online).map(|(k, _)| k.clone()).collect())).await?;
    for p in quiet {
        if !net.connected(&p) {
            crate::sync::offline(app, &p).await?;
        }
    }
    if app.hub.read(|s| Ok(s.listening())).await? {
        crate::projects::look_claude(app).await?;
    }
    // At the start, then now and then: a new agent finds us too.
    if n % 10 == 1 {
        crate::projects::sync_agents(app).await?;
    }
    if n.is_multiple_of(20) {
        // Tests decide themselves what the PC looks like.
        let restart = match app.cfg.fake_host.clone() {
            None => blocking(|| Ok(ps_metrics::restart_planned())).await?,
            Some(f) => std::fs::read(f).ok().and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok()).is_some_and(|v| v["restart"] == true),
        };
        app.hub
            .read(move |s| {
                if restart != s.restart_planned {
                    (s.restart_planned, s.dirty) = (restart, true);
                }
                s.meta.clock_max = s.meta.clock_max.max(s.now());
                s.save_meta()
            })
            .await?;
    }
    if n % 2880 == 10 {
        // One part that fails must not keep the others from cleaning.
        let log = app
            .hub
            .with(|s| {
                if s.clock.may_delete() {
                    s.prune_log()?;
                    s.prune_jobs()?;
                    let now = s.now();
                    s.trust.prune(now);
                    s.save_trust()?;
                }
                s.check_log().map(|_| ())
            })
            .await;
        let spaces = match app.space() {
            Ok(space) => crate::spaces::reconcile(app, &space).await,
            Err(_) => Ok(()),
        };
        clean_local(app).await?;
        log.and(spaces)?;
    }
    Ok(())
}

/// Contents that no open job, conflict or review needs any more.
async fn clean_local(app: &Arc<App>) -> Result<()> {
    let keep = app
        .hub
        .read(|s| {
            let mut keep: BTreeSet<[u8; 32]> = BTreeSet::new();
            for (id, _) in s.jobs.iter().filter(|(_, j)| j.phase != Phase::Ended || j.lost) {
                if let Some(m) = s.store.blob(&base_key(id))?.and_then(|b| ps_files::Manifest::decode(&b).ok()) {
                    keep.extend(m.files.values().map(|f| f.hash));
                }
            }
            keep.extend(s.reviews.values().flatten().filter_map(|r| r.meta.as_ref()).map(|m| m.hash));
            Ok((keep, s.conflicts.is_empty(), s.keep_versions()))
        })
        .await?;
    let known: BTreeSet<_> = app.hub.read(|s| Ok(s.peers.keys().cloned().collect())).await?;
    let (blobs, versions, parts) = (app.blobs.clone(), app.versions.clone(), app.parts.clone());
    blocking(move || {
        // A conflict shows text of files that is only known by its number here: keep all then.
        if keep.1 {
            blobs.prune(&keep.0)?;
        }
        versions.prune(VERSION_DAYS, VERSION_MB, &keep.2)?;
        parts.clean(&known);
        Ok(())
    })
    .await
}
pub async fn clean(app: &Arc<App>) -> Result<()> {
    clean_local(app).await?;
    if let Ok(space) = app.space() {
        timeout(Duration::from_secs(600), space.clean()).await.map_err(|_| PsError::NotReady("Cleaning takes too long".into()))??;
    }
    app.hub.with(|s| s.log_me(Kind::File, "Disk cleaned", "", true, None)).await
}
fn space_file(dir: &Path, depth: u32) -> u64 {
    let Ok(rd) = std::fs::read_dir(dir) else { return 0 };
    rd.flatten()
        .map(|e| match e.metadata() {
            Ok(m) if m.is_dir() && depth > 0 => space_file(&e.path(), depth - 1),
            Ok(m) if m.is_file() && e.path().extension().is_some_and(|x| x == "vhdx") => m.len(),
            _ => 0,
        })
        .sum()
}
pub async fn disk(app: &Arc<App>) -> Result<DiskView> {
    let usage = match app.space() {
        Ok(s) => timeout(Duration::from_secs(20), s.usage()).await.map_err(|_| PsError::NotReady("The space did not answer".into()))??,
        Err(_) => vec![],
    };
    let (data, blobs) = (app.cfg.data.clone(), app.blobs.clone());
    // Test copies have no Ubuntu of their own.
    let place = ps_core::pc::space_dir().filter(|_| cfg!(windows) && !app.cfg.fake_spaces);
    let wsl = place.clone().or_else(|| data.parent().map(|d| d.join("wsl"))).unwrap_or_default();
    let (free_mb, file, cache) = blocking(move || Ok((ps_metrics::free_mb(place.as_deref().unwrap_or(&data)), space_file(&wsl, 1), blobs.size()))).await?;
    app.hub
        .read(move |s| {
            let people = usage.into_iter().map(|(p, u)| (p.clone(), s.person_of(&p), (u.disk_mib as f64 * 1.048_576) as f32)).collect();
            Ok(DiskView { total_mb: s.facts.disk_total_mb, free_mb, space_file_mb: file / 1_000_000, people, cleanable_mb: cache / 1_000_000 })
        })
        .await
}

/// What we remember of another PC's log about us: number, time, check value.
type Seen = Vec<(u64, Time, String)>;
/// Reads what the other PC wrote about us and compares it with what we saw before. A changed or
/// missing entry becomes an alert.
pub async fn compare_log(app: &Arc<App>, peer: &PeerId) -> Result<()> {
    let p = peer.clone();
    let old: Seen = app.hub.read(move |s| Ok(s.store.get("peerlog", &p.0)?.unwrap_or_default())).await?;
    let since = old.first().map_or(0, |e| e.0.saturating_sub(1));
    let PeerReply::Audit(new) = app.net()?.call(peer, PeerRequest::AuditSince { seq: since }).await? else {
        return Err(PsError::BadInput("The other PC gave a wrong answer".into()));
    };
    let p = peer.clone();
    app.hub
        .read(move |s| {
            let me = s.me.clone();
            let own = |e: &audit::Entry| e.pc == p && e.who_peer.as_ref() == Some(&me) && audit::check(std::iter::once(e)).ok;
            let ordered = new.windows(2).all(|w| w[0].seq < w[1].seq);
            // The other PC may delete entries by age (90 days, or less if its owner chose so).
            let first = new.first().map_or(u64::MAX, |e| e.seq);
            let same = old.iter().filter(|o| o.0 >= first).all(|o| new.iter().any(|e| e.seq == o.0 && e.hash == o.2));
            let gone = !old.is_empty() && new.is_empty();
            let good = new.iter().all(own) && ordered && same && !gone;
            let mut keep: Seen = new.iter().map(|e| (e.seq, e.at, e.hash.clone())).collect();
            keep.drain(..keep.len().saturating_sub(200));
            if !good {
                keep = old;
            }
            s.store.put("peerlog", &p.0, &keep)?;
            let x = s.peers.entry(p.clone()).or_default();
            if x.rec.log_differs == good {
                x.rec.log_differs = !good;
                s.save_peer(&p)?;
                s.dirty = true;
                if !good {
                    let name = s.pc_name(&p);
                    s.log_app(Kind::Problem, "The log of another PC was changed", &name, false)?;
                }
            }
            Ok(())
        })
        .await
}
