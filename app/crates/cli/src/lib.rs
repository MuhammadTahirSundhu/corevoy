//! Reusable parts of `voy`: the client for the local connection to the background program and the Claude Code hook.
pub mod client;
pub mod direct;
pub mod agents;
pub mod heavy;
pub mod hook;
pub mod mcp;
pub mod prepare;
pub mod run;
pub mod setup;
pub mod term;
pub mod view;
mod esc;
#[cfg_attr(windows, path = "os_windows.rs")]
#[cfg_attr(unix, path = "os_linux.rs")]
mod os;

use std::path::Path;

/// Exit code when Corevoy itself failed (not the command).
pub const EXIT_OURS: i32 = 125;
/// Exit code after Ctrl+C.
pub const EXIT_STOPPED: i32 = 130;

pub use ps_core::pc::data_root;

/// One spelling of a path for comparing: real path, `/`, in Windows lower case and no `\\?\`. None = it does not exist.
pub fn norm(p: &Path) -> Option<String> {
    if cfg!(unix) { return Some(std::fs::canonicalize(p).ok()?.to_string_lossy().trim_end_matches('/').to_string()); }
    let s = std::fs::canonicalize(p).ok()?.to_string_lossy().replace('\\', "/").to_lowercase();
    let s = s.strip_prefix("//?/unc/").map(|r| format!("//{r}")).unwrap_or_else(|| s.strip_prefix("//?/").unwrap_or(&s).to_string());
    Some(s.trim_end_matches('/').to_string())
}
/// The project that contains `dir`, and the folder inside it with `/` ("" = its root). The innermost project wins.
pub fn project_of<'a>(projects: &'a [ps_core::api::ProjectView], dir: &Path) -> Option<(&'a ps_core::api::ProjectView, String)> {
    let real = std::fs::canonicalize(dir).ok()?.to_string_lossy().into_owned();
    let real = if cfg!(windows) { real.replace('\\', "/") } else { real };
    let dir = norm(dir)?;
    projects.iter().filter_map(|p| {
        let root = norm(Path::new(&p.path))?;
        let rest = dir.strip_prefix(&root)?;
        if !rest.is_empty() && !rest.starts_with('/') { return None; }
        // Linux makes a difference between big and small letters: take the spelling on disk.
        let count = rest.split('/').filter(|s| !s.is_empty()).count();
        let mut parts: Vec<&str> = real.trim_end_matches('/').rsplit('/').take(count).collect();
        parts.reverse();
        Some((root.len(), p, parts.join("/")))
    }).max_by_key(|(len, ..)| *len).map(|(_, p, rest)| (p, rest))
}
