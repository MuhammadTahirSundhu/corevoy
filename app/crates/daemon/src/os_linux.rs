//! What the service needs from Linux. The Windows twin is `os_windows.rs`.
use ps_core::types::{PsError, Result};
use std::{
    fs::{DirBuilder, File, OpenOptions, Permissions, TryLockError},
    io::Write,
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering::SeqCst},
    time::Duration,
};
use tokio::net::{UnixListener, UnixStream};

/// Linux has no protection that works on every desktop without a question, so the key is in a file
/// only this user can read, like the keys of SSH. The purpose in front finds a wrong file.
pub fn protect(data: &[u8], purpose: &[u8]) -> Result<Vec<u8>> {
    Ok([purpose, b"\n", data].concat())
}
pub fn unprotect(data: &[u8], purpose: &[u8]) -> Result<Vec<u8>> {
    let bad = || PsError::Internal("The key file of this PC is damaged".into());
    data.strip_prefix(purpose).and_then(|d| d.strip_prefix(b"\n")).map(<[u8]>::to_vec).ok_or_else(bad)
}
pub fn write_private(path: &Path, data: &[u8]) -> std::io::Result<()> {
    let mut f = OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(path)?;
    // It may have been there with other rights.
    f.set_permissions(Permissions::from_mode(0o600))?;
    f.write_all(data)?;
    f.sync_all()
}
/// A folder that only this user can open.
pub fn private_dir(path: &Path) -> std::io::Result<()> {
    DirBuilder::new().recursive(true).mode(0o700).create(path)?;
    let m = std::fs::metadata(path)?;
    if m.uid() != me()? {
        return Err(std::io::Error::other(format!("{} belongs to another user", path.display())));
    }
    if m.mode() & 0o077 != 0 {
        std::fs::set_permissions(path, Permissions::from_mode(0o700))?;
    }
    Ok(())
}
fn me() -> std::io::Result<u32> {
    std::fs::metadata("/proc/self").map(|m| m.uid())
}

/// One connected program of the same user.
pub type Conn = UnixStream;
/// The place where window and command line come in: a socket in a folder only this user can open.
pub struct Door {
    listener: UnixListener,
    me: u32,
    /// Held as long as we run: the lock against a second service.
    _lock: File,
}
impl Door {
    pub fn first(name: &str) -> Result<Self> {
        let bad = |e: std::io::Error| PsError::Internal(format!("socket: {e}"));
        let path = PathBuf::from(name);
        private_dir(path.parent().ok_or_else(|| PsError::Internal("socket: no folder".into()))?).map_err(bad)?;
        let lock = OpenOptions::new().write(true).create(true).truncate(false).mode(0o600).open(path.with_extension("lock")).map_err(bad)?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => return Err(PsError::NotReady("Corevoy is already running".into())),
            Err(TryLockError::Error(e)) => return Err(bad(e)),
        }
        // We hold the lock, so a socket that is there is left from an earlier run.
        match std::fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(bad(e)),
            _ => {}
        }
        let listener = UnixListener::bind(&path).map_err(bad)?;
        std::fs::set_permissions(&path, Permissions::from_mode(0o600)).map_err(bad)?;
        Ok(Self { listener, me: me().map_err(bad)?, _lock: lock })
    }
    /// The next program that connects.
    pub async fn next(&mut self) -> Conn {
        loop {
            match self.listener.accept().await {
                Ok((c, _)) if c.peer_cred().is_ok_and(|p| p.uid() == self.me) => return c,
                Ok(_) => tracing::warn!("another user tried to connect"),
                Err(e) => {
                    tracing::warn!("socket: {e}");
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
            }
        }
    }
}

/// Start after signing in, for this user only. `None` removes the entry.
pub fn set_autostart(name: &str, command: Option<&str>) -> Result<()> {
    let bad = |e: std::io::Error| PsError::Internal(format!("start with Linux could not be changed: {e}"));
    let base = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).filter(|p| p.is_absolute());
    let base = base.or_else(|| ps_core::pc::home().map(|h| h.join(".config"))).ok_or_else(|| PsError::NotReady("The home folder of this user is not known".into()))?;
    let dir = base.join("autostart");
    let file = dir.join(format!("{}-service.desktop", name.to_lowercase()));
    let Some(command) = command else {
        return match std::fs::remove_file(&file) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(bad(e)),
            _ => Ok(()),
        };
    };
    std::fs::create_dir_all(&dir).map_err(bad)?;
    // TryExec: the entry is skipped after the package was removed.
    let program = command.strip_prefix('"').and_then(|c| c.split('"').next()).or_else(|| command.split(' ').next()).unwrap_or(command);
    let text = format!("[Desktop Entry]\nType=Application\nName={name}\nComment=Shares computing power between your PCs\nExec={command}\nTryExec={program}\nNoDisplay=true\nX-GNOME-Autostart-enabled=true\n");
    std::fs::write(&file, text).map_err(bad)
}

/// Local hour (0-23) and day of the week (Monday = 0).
#[allow(unsafe_code)]
pub fn local_hour_day() -> (u8, u8) {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs()) as libc::time_t;
    // SAFETY: `tm` is plain numbers and a pointer that may be null; localtime_r fills it and keeps nothing.
    let t = unsafe {
        let mut t: libc::tm = std::mem::zeroed();
        libc::localtime_r(&now, &mut t);
        t
    };
    (t.tm_hour.clamp(0, 23) as u8, ((t.tm_wday + 6) % 7) as u8)
}

/// A program and all it starts: it must lead its own process group.
pub struct Tree {
    group: i32,
    gone: AtomicBool,
}
impl Tree {
    pub fn of(pid: u32) -> Result<Self> {
        let group = i32::try_from(pid).ok().filter(|p| *p > 1).ok_or_else(|| PsError::Internal("the program ended at once".into()))?;
        Ok(Self { group, gone: AtomicBool::new(false) })
    }
    /// It ended by itself: what it left running may stay.
    pub fn let_go(&self) {
        self.gone.store(true, SeqCst);
    }
    #[allow(unsafe_code)]
    pub fn end(&self) {
        if !self.gone.load(SeqCst) {
            // SAFETY: plain numbers; the group is that of a program we started and did not wait for yet.
            unsafe { libc::kill(-self.group, libc::SIGKILL) };
        }
    }
}
/// Its own process group, so all of it can be ended.
pub fn quiet(c: &mut tokio::process::Command) {
    c.process_group(0);
}
/// Does this program have the rights of an administrator?
#[allow(unsafe_code)]
pub fn is_admin() -> bool {
    // SAFETY: no arguments, cannot fail.
    unsafe { libc::geteuid() == 0 }
}
/// The folder of the desktop's own settings, or `~/Downloads`.
pub fn downloads() -> Option<PathBuf> {
    let home = PathBuf::from(std::env::var_os("HOME")?);
    let config = std::env::var_os("XDG_CONFIG_HOME").map_or_else(|| home.join(".config"), PathBuf::from);
    let text = std::fs::read_to_string(config.join("user-dirs.dirs")).unwrap_or_default();
    let set = text.lines().find_map(|l| l.trim().strip_prefix("XDG_DOWNLOAD_DIR=\"")?.strip_suffix('"')).map(|p| match p.strip_prefix("$HOME/") {
        Some(rest) => home.join(rest),
        None => PathBuf::from(p),
    });
    Some(set.filter(|p| p.is_absolute() && *p != home).unwrap_or_else(|| home.join("Downloads")))
}
pub fn disks() -> Vec<String> {
    vec![]
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn name_is_ours_alone() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("run/a.sock");
        let name = path.to_string_lossy().into_owned();
        let mut p = Door::first(&name).unwrap();
        assert!(matches!(Door::first(&name), Err(PsError::NotReady(_))));
        assert_eq!(std::fs::metadata(path.parent().unwrap()).unwrap().mode() & 0o777, 0o700);
        let (c, _) = tokio::join!(UnixStream::connect(&name), p.next());
        c.unwrap();
        // The socket file stays after the end; the next start takes it over.
        drop(p);
        assert!(path.exists());
        Door::first(&name).unwrap();
    }
    #[test]
    fn key_file() {
        let c = protect(b"secret", b"a").unwrap();
        assert_eq!(unprotect(&c, b"a").unwrap(), b"secret");
        assert!(unprotect(&c, b"b").is_err());
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("k");
        std::fs::write(&f, "old").unwrap();
        write_private(&f, &c).unwrap();
        assert_eq!(std::fs::metadata(&f).unwrap().mode() & 0o777, 0o600);
    }
}
