//! Names and places that differ between Windows and Linux: one place for service, window and `voy`.
use std::path::PathBuf;

/// Name of the system for people.
pub const SYSTEM: &str = if cfg!(windows) { "Windows" } else { "Linux" };
/// How the place for jobs of others is called on the screen.
pub const SPACE: &str = if cfg!(windows) { "private Ubuntu" } else { "closed space" };
pub const SPACE_NAME: &str = if cfg!(windows) { "Private Ubuntu" } else { "Closed space" };

fn var(n: &str) -> Option<PathBuf> {
    std::env::var_os(n).filter(|v| !v.is_empty()).map(PathBuf::from)
}
pub fn home() -> Option<PathBuf> {
    var(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
}
/// `%LOCALAPPDATA%\Corevoy` or `~/.local/share/corevoy`. Not `XDG_DATA_HOME`: terminals inside a snap
/// change it, and then `voy` would look in another place than the service.
pub fn data_root() -> Option<PathBuf> {
    if cfg!(windows) {
        var("LOCALAPPDATA").map(|d| d.join("Corevoy"))
    } else {
        home().filter(|h| h.is_absolute()).map(|h| h.join(".local/share/corevoy"))
    }
}
/// Where service, window and `voy` meet: a named pipe, or a socket in a folder only this user can open.
pub fn address(instance: &str) -> Option<String> {
    if cfg!(windows) {
        return Some(format!(r"\\.\pipe\corevoy-{instance}"));
    }
    data_root().map(|d| d.join("run").join(format!("{instance}.sock")).to_string_lossy().into_owned())
}
/// File name of a program of ours.
pub fn program(name: &str) -> String {
    format!("{name}{}", std::env::consts::EXE_SUFFIX)
}
pub fn user_name() -> Option<String> {
    let v = std::env::var(if cfg!(windows) { "USERNAME" } else { "USER" }).ok();
    v.filter(|v| !v.is_empty()).or_else(|| Some(home()?.file_name()?.to_string_lossy().into_owned()))
}
pub fn pc_name() -> Option<String> {
    if cfg!(windows) {
        return std::env::var("COMPUTERNAME").ok();
    }
    std::fs::read_to_string("/proc/sys/kernel/hostname").ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}
