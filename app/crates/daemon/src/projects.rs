//! Project folders of this PC: adding, conflicts, reviews, old versions, and the Claude hook.
use crate::{
    app::{blocking, App},
    state::*,
};
use ps_core::{api::*, audit::Kind, pc, types::*};
use std::{
    collections::{HashMap, VecDeque},
    path::{Path, PathBuf},
    sync::Arc,
};

/// Files in one answer: it fits in one line of the pipe and ends in time.
const MAX_REVIEW: usize = 1000;

pub fn unknown() -> PsError {
    PsError::NotFound("This project does not exist".into())
}

/// The test command that fits the files in the folder; the user can change it.
fn guess_tests(root: &Path) -> &'static str {
    let has = |f: &str| root.join(f).is_file();
    match () {
        () if has("pnpm-lock.yaml") => "pnpm test",
        () if has("yarn.lock") => "yarn test",
        () if has("package.json") => "npm test",
        () if has("Cargo.toml") => "cargo test",
        () if has("go.mod") => "go test ./...",
        () if has("pyproject.toml") || has("pytest.ini") || has("requirements.txt") => "pytest",
        () => "",
    }
}
/// Windows does not tell capital letters apart in paths.
fn within(inner: &Path, outer: &Path) -> bool {
    if cfg!(unix) {
        return inner.starts_with(outer);
    }
    let low = |p: &Path| PathBuf::from(p.to_string_lossy().to_lowercase());
    low(inner).starts_with(low(outer))
}
/// Without the `\\?\` that Windows puts in front of real paths.
fn plain(p: &Path) -> PathBuf {
    let text = p.to_string_lossy();
    PathBuf::from(text.strip_prefix(r"\\?\").filter(|t| !t.starts_with("UNC")).unwrap_or(&text))
}
/// A whole drive, the user's own folder or the system itself are never a project.
fn check_folder(path: &str) -> Result<PathBuf> {
    let bad = |m: &str| Err(PsError::BadInput(m.into()));
    let p = PathBuf::from(path);
    if !p.is_absolute() || !p.is_dir() {
        return bad("Please choose a folder that exists");
    }
    let p = std::fs::canonicalize(&p).map_err(|_| PsError::BadInput("This folder cannot be opened".into()))?;
    let p = plain(&p);
    let system: Vec<PathBuf> = if cfg!(windows) {
        ["SystemRoot", "ProgramFiles"].iter().filter_map(std::env::var_os).map(PathBuf::from).collect()
    } else {
        ["/bin", "/boot", "/dev", "/etc", "/lib", "/lib64", "/proc", "/run", "/sbin", "/sys", "/usr", "/snap"].iter().map(PathBuf::from).collect()
    };
    let has_home = pc::home().is_some_and(|h| within(&std::fs::canonicalize(&h).map_or(h, |r| plain(&r)), &p));
    if p.parent().is_none() || has_home || system.iter().any(|s| within(&p, s)) || (cfg!(unix) && p.components().count() < 3) {
        return bad(&format!("This folder is too large or belongs to {}. Choose the folder of one project", pc::SYSTEM));
    }
    Ok(p)
}

pub async fn add(app: &Arc<App>, path: String) -> Result<ProjectId> {
    let (root, tests) = blocking(move || {
        let p = check_folder(&path)?;
        let t = guess_tests(&p);
        Ok((p, t))
    })
    .await?;
    let id = app
        .hub
        .with(move |s| {
            if let Some(p) = s.projects.values().find(|p| within(&p.path, &root) && within(&root, &p.path)) {
                return Ok(p.id.clone());
            }
            if s.projects.values().any(|p| within(&p.path, &root) || within(&root, &p.path)) {
                return Err(PsError::BadInput("This folder is inside another project, or holds one".into()));
            }
            let id = ProjectId(new_id());
            let name = clean_name(&root.file_name().unwrap_or(root.as_os_str()).to_string_lossy(), 80);
            let p = Project {
                id: id.clone(),
                name,
                path: root,
                tool: AiTool::Claude,
                test_command: tests.into(),
                copy_env: false,
                has_env: false,
                size_mb: 0.0,
                files: 0,
                copies: vec![],
                last_run: None,
                cpu_days: vec![],
            };
            s.projects.insert(id.clone(), p);
            s.save_project(&id)?;
            s.log_me(Kind::File, "Project added", "", true, None)?;
            Ok(id)
        })
        .await?;
    // Size and number of files come a moment later.
    let (app2, p) = (app.clone(), id.clone());
    app.spawn("project size", async move { measure(&app2, &p).await });
    Ok(id)
}
async fn root_of(app: &Arc<App>, p: &ProjectId) -> Result<PathBuf> {
    let p = p.clone();
    app.hub.read(move |s| s.projects.get(&p).map(|p| p.path.clone()).ok_or_else(unknown)).await
}
async fn measure(app: &Arc<App>, p: &ProjectId) -> Result<()> {
    let root = root_of(app, p).await?;
    let scan = blocking(move || ps_files::scan(&root, false, None)).await?;
    let p = p.clone();
    app.hub
        .with(move |s| {
            if let Some(x) = s.projects.get_mut(&p) {
                (x.size_mb, x.files, x.has_env) = (scan.total_bytes as f32 / 1e6, scan.manifest.files.len() as u32, scan.has_env);
            }
            s.save_project(&p)
        })
        .await
}

pub async fn remove(app: &Arc<App>, project: ProjectId) -> Result<()> {
    let p = project.clone();
    let (root, copies) = app
        .hub
        .read(move |s| {
            let x = s.projects.get(&p).ok_or_else(unknown)?;
            if s.jobs.values().any(|j| j.spec.project.as_ref() == Some(&p) && j.phase != Phase::Ended) {
                return Err(PsError::BadInput("A job still uses this project. Stop it first".into()));
            }
            Ok((x.path.clone(), x.copies.clone()))
        })
        .await?;
    // The folder of the user stays. Copies on other PCs go.
    let _ = blocking(move || if ps_cli::setup::is_on(&root) { ps_cli::setup::disable(&root) } else { Ok(()) }).await;
    let net = app.net()?.clone();
    let p = project.clone();
    app.spawn("delete copies", async move {
        for (peer, _) in copies {
            let _ = net.call(&peer, ps_core::peer::PeerRequest::Forget { project: Some(p.clone()) }).await;
        }
        Ok(())
    });
    app.hub
        .with(move |s| {
            s.projects.remove(&project);
            s.store.del("project", &project.0)?;
            let gone: Vec<String> = s.conflicts.values().filter(|c| c.project == project).map(|c| c.id.clone()).collect();
            for c in gone {
                s.conflicts.remove(&c);
                s.store.del("conflict", &c)?;
            }
            s.log_me(Kind::File, "Project removed", "The folder on this PC stays", true, None)
        })
        .await
}

pub async fn resolve(app: &Arc<App>, conflict: String, choice: Choice) -> Result<()> {
    let id = conflict.clone();
    let c = app.hub.read(move |s| s.conflicts.get(&id).cloned().ok_or_else(|| PsError::NotFound("This conflict is solved already".into()))).await?;
    let root = root_of(app, &c.project).await?;
    let lock = app.project_lock(&c.project);
    let _one = lock.lock().await;
    let (blobs, versions, job) = (app.blobs.clone(), app.versions.of(&c.project), c.job.clone());
    blocking(move || ps_files::resolve(&root, &c, choice, &blobs, &versions)).await?;
    app.hub
        .with(move |s| {
            s.conflicts.remove(&conflict);
            s.store.del("conflict", &conflict)?;
            s.log_me(Kind::File, "Conflict solved", "", true, Some(&job))
        })
        .await
}

/// Yes or no for files that wait. A file that fails keeps waiting, the others go on.
pub async fn review(app: &Arc<App>, job: JobId, paths: Vec<String>, accept: bool) -> Result<ReviewDone> {
    if paths.is_empty() || paths.len() > MAX_REVIEW {
        return Err(PsError::BadInput(format!("Choose between 1 and {MAX_REVIEW} files at a time")));
    }
    let j = job.clone();
    let project = app.hub.read(move |s| s.jobs.get(&j).and_then(|j| j.spec.project.clone()).ok_or_else(unknown)).await?;
    let root = root_of(app, &project).await?;
    // Before looking what waits: two answers at the same time come one after the other.
    let lock = app.project_lock(&project);
    let _one = lock.lock().await;
    let j = job.clone();
    let (found, mut failed) = app
        .hub
        .read(move |s| {
            let parts: Vec<JobId> = s.parts(&j).iter().map(|c| c.spec.id.clone()).collect();
            // The same path can wait for more than one part of a job.
            let mut waiting: HashMap<&str, VecDeque<(&JobId, &Review)>> = HashMap::new();
            for (id, r) in std::iter::once(&j).chain(&parts).filter_map(|id| s.reviews.get(id).map(|r| (id, r))) {
                r.iter().for_each(|r| waiting.entry(&r.path).or_default().push_back((id, r)));
            }
            let (mut found, mut failed) = (vec![], vec![]);
            for path in paths {
                match waiting.get_mut(path.as_str()).and_then(VecDeque::pop_front) {
                    Some((id, r)) => found.push((id.clone(), r.clone())),
                    None => failed.push(ReviewFailed { path, error: PsError::NotFound("This file does not wait for a review".into()) }),
                }
            }
            Ok((found, failed))
        })
        .await?;
    let done = if accept {
        let (blobs, versions) = (app.blobs.clone(), app.versions.of(&project));
        let (done, more) = blocking(move || {
            let (mut done, mut failed) = (vec![], vec![]);
            for (id, r) in found {
                match ps_files::accept_review(&root, &r.path, r.meta.as_ref(), &blobs, &versions, &id) {
                    Ok(()) => done.push((id, r.path)),
                    Err(error) => failed.push(ReviewFailed { path: r.path, error }),
                }
            }
            Ok((done, failed))
        })
        .await?;
        failed.extend(more);
        done
    } else {
        found.into_iter().map(|(id, r)| (id, r.path)).collect()
    };
    let n = done.len();
    if n > 0 {
        app.hub.with(move |s| s.reviewed(&job, done, accept)).await?;
    }
    Ok(ReviewDone { done: n as u32, failed })
}

pub async fn restore(app: &Arc<App>, version: String) -> Result<()> {
    let all: Vec<(ProjectId, PathBuf)> = app.hub.read(|s| Ok(s.projects.values().map(|p| (p.id.clone(), p.path.clone())).collect())).await?;
    for (p, root) in all {
        let (versions, v) = (app.versions.of(&p), version.clone());
        let p2 = p.clone();
        if !blocking(move || Ok(versions.list(&p2)?.iter().any(|x| x.id == v))).await? {
            continue;
        }
        let lock = app.project_lock(&p);
        let _one = lock.lock().await;
        let versions = app.versions.of(&p);
        blocking(move || versions.restore(&version, &root)).await?;
        return app.hub.with(|s| s.log_me(Kind::File, "Earlier version brought back", "", true, None)).await;
    }
    Err(PsError::NotFound("This version is no longer kept".into()))
}

/// Turns the hook of Claude Code on or off, for one project or for all.
pub async fn claude_hook(app: &Arc<App>, enable: bool, project: Option<ProjectId>) -> Result<()> {
    let roots: Vec<PathBuf> = app
        .hub
        .with(move |s| {
            s.meta.claude_asked = true;
            s.save_meta()?;
            if project.as_ref().is_some_and(|p| !s.projects.contains_key(p)) {
                return Err(unknown());
            }
            Ok(s.projects.values().filter(|p| project.as_ref().is_none_or(|x| *x == p.id)).map(|p| p.path.clone()).collect())
        })
        .await?;
    let instance = app.cfg.instance.clone();
    blocking(move || {
        let exe = std::env::current_exe().map_err(|e| PsError::Internal(e.to_string()))?.with_file_name(pc::program("voy"));
        if enable && !exe.is_file() {
            return Err(PsError::NotFound("voy is missing next to the background program".into()));
        }
        roots.iter().try_for_each(|r| if enable { ps_cli::setup::enable(r, &exe, &instance) } else { ps_cli::setup::disable(r) })
    })
    .await?;
    look_claude(app).await
}
/// Every coding agent on this PC finds Corevoy, or none does, as the user set it. Writes only what is different.
/// Copies for tests never touch the settings of other programs.
pub async fn sync_agents(app: &Arc<App>) -> Result<()> {
    if app.cfg.instance != "main" || app.cfg.own_data_dir {
        return Ok(());
    }
    let on = app.hub.read(|s| Ok(s.meta.settings.agents)).await?;
    let v = blocking(move || {
        let exe = std::env::current_exe().map_err(|e| PsError::Internal(e.to_string()))?.with_file_name(pc::program("voy"));
        let home = ps_cli::agents::Home::of_user().ok_or_else(|| PsError::Internal("no home folder".into()))?;
        Ok(ps_cli::agents::sync(&home, on.then_some(exe.as_path())))
    })
    .await?;
    app.hub
        .read(move |s| {
            // The user may have used the switch meanwhile: the next look puts it right.
            if v != s.agents {
                (s.agents, s.dirty) = (v, true);
            }
            Ok(())
        })
        .await
}
/// Is Claude Code there, and is the hook on in any project?
pub async fn look_claude(app: &Arc<App>) -> Result<()> {
    let roots: Vec<PathBuf> = app.hub.read(|s| Ok(s.projects.values().map(|p| p.path.clone()).collect())).await?;
    let v = blocking(move || {
        let home = pc::home().unwrap_or_default().join(".claude");
        Ok(ClaudeView { installed: home.is_dir(), hook_on: roots.iter().any(|r| ps_cli::setup::is_on(r)), asked: false, open_sessions: open_sessions(&home) })
    })
    .await?;
    app.hub
        .read(move |s| {
            if (v.installed, v.hook_on, v.open_sessions) != (s.claude.installed, s.claude.hook_on, s.claude.open_sessions) {
                (s.claude, s.dirty) = (v, true);
            }
            Ok(())
        })
        .await
}
/// Session logs that Claude Code wrote to in the last 10 minutes. Only names and times are read.
fn open_sessions(home: &Path) -> u32 {
    let new = |e: &std::fs::DirEntry| {
        e.path().extension().is_some_and(|x| x == "jsonl")
            && e.metadata().and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().is_ok_and(|d| d.as_secs() < 600))
    };
    let Ok(projects) = std::fs::read_dir(home.join("projects")) else { return 0 };
    projects.flatten().take(2000).filter_map(|p| std::fs::read_dir(p.path()).ok()).map(|d| d.flatten().filter(new).count() as u32).sum()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    #[test]
    fn folders() {
        let home = pc::home().unwrap().to_string_lossy().into_owned();
        #[cfg(windows)]
        let system = ["C:\\", "C:\\Windows\\System32", "C:\\Users", "C:\\not-there-9"];
        #[cfg(unix)]
        let system = ["/", "/usr/lib", "/home", "/not-there-9"];
        for p in system.into_iter().chain(["relative", &home]) {
            assert!(check_folder(p).is_err(), "{p}");
        }
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("Cargo.toml"), "").unwrap();
        let p = check_folder(&d.path().to_string_lossy()).unwrap();
        assert!(!p.to_string_lossy().starts_with(r"\\?\"));
        assert_eq!(guess_tests(&p), "cargo test");
    }
}
