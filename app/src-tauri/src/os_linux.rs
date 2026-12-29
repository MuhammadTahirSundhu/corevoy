//! What only Linux does. The Windows twin is `os_windows.rs`.
use std::{io, os::unix::{fs::MetadataExt, process::CommandExt}, process::Command};
use tokio::net::UnixStream;

pub type Conn = UnixStream;
/// Opens the line and checks who answers: only a program of the same user.
pub async fn connect(name: &str) -> io::Result<Conn> {
    let s = match UnixStream::connect(name).await {
        // The socket file of a program that is gone.
        Err(e) if e.kind() == io::ErrorKind::ConnectionRefused => return Err(io::ErrorKind::NotFound.into()),
        r => r?,
    };
    let me = std::fs::metadata("/proc/self")?.uid();
    if s.peer_cred()?.uid() == me { Ok(s) } else { Err(io::ErrorKind::PermissionDenied.into()) }
}
/// Starts a program that goes on when this window ends, also when a terminal is closed.
pub fn start_apart(c: &mut Command) -> io::Result<()> {
    let mut p = c.process_group(0).spawn()?;
    // Waits in a thread so that no dead process stays behind.
    std::thread::spawn(move || p.wait());
    Ok(())
}
/// The app centre shows installed programs; Debian and Ubuntu have different ones.
pub fn installed_apps() -> io::Result<()> {
    for p in ["/usr/bin/gnome-software", "/snap/bin/snap-store", "/usr/bin/plasma-discover"] {
        if std::path::Path::new(p).exists() { return start_apart(&mut Command::new(p)); }
    }
    Err(io::Error::other("Remove it in a terminal: sudo apt remove corevoy"))
}
