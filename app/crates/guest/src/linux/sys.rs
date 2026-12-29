//! Running fixed programs, small files, and dropping rights.
use ps_core::types::*;
use rustix::{fs::{flock, FlockOperation}, process::{Gid, Uid}};
use serde::{de::DeserializeOwned, Serialize};
use std::{ffi::OsStr, fs::{self, File, OpenOptions}, io::Write, os::unix::fs::{DirBuilderExt, OpenOptionsExt}, path::Path, process::Stdio, time::Duration};

pub const OPT: &str = "/opt/corevoy";
pub const SELF: &str = "/opt/corevoy/ps-guest";
pub const BASE: &str = "/opt/corevoy/base/current";
pub const SECCOMP: &str = "/opt/corevoy/seccomp.json";
pub const SETUP: &str = "/opt/corevoy/setup";
pub const VAR: &str = "/var/lib/corevoy";
pub const RUN: &str = "/run/corevoy";
/// Sockets and job texts that only root may read.
pub const PRIVATE: &str = "/run/corevoy/private";
const PATH: &str = "/usr/sbin:/usr/bin:/sbin:/bin";

pub fn int(e: impl std::fmt::Display) -> PsError { PsError::Internal(e.to_string()) }
/// An error of the disk in words for people.
pub fn io(what: &'static str) -> impl Fn(std::io::Error) -> PsError {
    move |e| match e.raw_os_error() {
        Some(28 | 122) => PsError::NoRoom("This space has used all its disk space.".into()),
        _ => PsError::Internal(format!("{what}: {e}")),
    }
}
pub fn runtime() -> Result<tokio::runtime::Runtime> { tokio::runtime::Builder::new_multi_thread().worker_threads(4).max_blocking_threads(32).enable_all().build().map_err(int) }
pub fn small_runtime() -> Result<tokio::runtime::Runtime> { tokio::runtime::Builder::new_current_thread().max_blocking_threads(6).enable_all().build().map_err(int) }

/// Runs a fixed program with an argument list, a clean environment and a time limit.
pub async fn run<S: AsRef<OsStr>>(prog: &str, args: &[S], input: Option<&str>, secs: u64) -> Result<String> {
    use tokio::io::AsyncWriteExt;
    let mut c = tokio::process::Command::new(prog);
    c.args(args).env_clear().env("PATH", PATH).env("LC_ALL", "C.UTF-8").env("DEBIAN_FRONTEND", "noninteractive").env("HOME", "/root").current_dir("/")
        .stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() }).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    let work = async {
        let mut p = c.spawn().map_err(|e| int(format!("{prog}: {e}")))?;
        if let (Some(t), Some(mut i)) = (input, p.stdin.take()) { i.write_all(t.as_bytes()).await.map_err(int)?; }
        p.wait_with_output().await.map_err(int)
    };
    let o = tokio::time::timeout(Duration::from_secs(secs), work).await.map_err(|_| PsError::NotReady(format!("{prog} took too long.")))??;
    if o.status.success() { return Ok(String::from_utf8_lossy(&o.stdout).into_owned()); }
    let e = String::from_utf8_lossy(&o.stderr);
    let e = e.trim();
    let from = e.char_indices().rev().nth(600).map_or(0, |x| x.0);
    Err(int(format!("{prog} failed ({}): {}", o.status, &e[from..])))
}

/// Makes a folder of root (or fixes its mode).
pub fn dir(p: impl AsRef<Path>, mode: u32) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let p = p.as_ref();
    match fs::DirBuilder::new().mode(mode).create(p) { Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => return Err(int(format!("{}: {e}", p.display()))), _ => {} }
    let m = fs::symlink_metadata(p).map_err(int)?;
    if !m.is_dir() { return Err(int(format!("{} is not a folder", p.display()))); }
    fs::set_permissions(p, fs::Permissions::from_mode(mode)).map_err(int)
}
/// Replaces a file of root in one step.
pub fn save(p: &Path, data: &[u8]) -> Result<()> {
    let t = p.with_extension("new");
    let mut f = OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&t).map_err(int)?;
    f.write_all(data).and_then(|()| f.sync_data()).map_err(int)?;
    fs::rename(&t, p).map_err(int)
}
pub fn save_json(p: &Path, v: &impl Serialize) -> Result<()> { save(p, &serde_json::to_vec(v).map_err(int)?) }
pub fn load_json<T: DeserializeOwned>(p: &Path) -> Result<Option<T>> {
    match fs::read(p) { Ok(b) => serde_json::from_slice(&b).map(Some).map_err(int), Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None), Err(e) => Err(int(e)) }
}
/// A lock that ends with the process, also when it crashes. `None` = someone else has it.
pub fn lock(p: &Path, wait: bool) -> Result<Option<File>> {
    let f = OpenOptions::new().create(true).truncate(false).write(true).mode(0o600).open(p).map_err(int)?;
    match flock(&f, if wait { FlockOperation::LockExclusive } else { FlockOperation::NonBlockingLockExclusive }) {
        Ok(()) => Ok(Some(f)), Err(rustix::io::Errno::WOULDBLOCK) => Ok(None), Err(e) => Err(int(e)),
    }
}
/// From root to the user of a space, for good. Only while the process has one thread.
pub fn become_user(uid: u32) -> Result<()> {
    if uid < super::space::UID0 { return Err(int("wrong user number")); }
    let (u, g) = (Uid::from_raw(uid), Gid::from_raw(uid));
    rustix::thread::set_thread_groups(&[g]).map_err(int)?;
    rustix::thread::set_thread_res_gid(g, g, g).map_err(int)?;
    rustix::thread::set_thread_res_uid(u, u, u).map_err(int)?;
    if rustix::process::geteuid() != u || rustix::thread::set_thread_uid(Uid::ROOT).is_ok() { return Err(int("root rights could not be dropped")); }
    Ok(())
}
pub fn now() -> u64 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs()) }
