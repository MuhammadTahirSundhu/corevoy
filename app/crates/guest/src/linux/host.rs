//! Spaces directly on a Linux PC, without a machine in between. The owner approves the setup with
//! the administrator password; from then on systemd starts the helper when Corevoy opens its
//! socket. Only the user who did the setup can open it.
use super::{setup, space::Spaces, sys::*};
use ps_core::types::*;
use ps_guest::proto::HOST_SOCKET;
use std::{fs, os::unix::fs::PermissionsExt, path::Path};

const UNITS: &str = "/etc/systemd/system";
const SOCKET: &str = "corevoy-door.socket";
const SERVICE: &str = "corevoy-door@.service";

pub fn is_host() -> bool { Path::new(UNITS).join(SOCKET).exists() }
fn root() -> Result<()> { if rustix::process::geteuid().is_root() { Ok(()) } else { Err(PsError::NotAllowed("Only root can run this.".into())) } }
async fn ctl(args: &[&str]) -> Result<()> { run("/usr/bin/systemctl", args, None, 90).await.map(|_| ()) }
fn unit(name: &str, text: &str) -> Result<()> {
    let p = Path::new(UNITS).join(name);
    save(&p, text.as_bytes())?;
    fs::set_permissions(p, fs::Permissions::from_mode(0o644)).map_err(int)
}
/// Our own program, in a place that only root can change. Running helpers of jobs keep their old file.
fn copy_self() -> Result<()> {
    dir(OPT, 0o755)?;
    let me = fs::read("/proc/self/exe").map_err(int)?;
    if fs::read(SELF).is_ok_and(|old| old == me) { return Ok(()); }
    let new = Path::new(SELF).with_extension("copy");
    save(&new, &me)?;
    fs::set_permissions(&new, fs::Permissions::from_mode(0o755)).map_err(int)?;
    fs::rename(&new, SELF).map_err(int)
}

pub async fn setup() -> Result<()> {
    root()?;
    let uid: u32 = std::env::var("PKEXEC_UID").ok().and_then(|u| u.parse().ok()).filter(|u| (1000..super::space::UID0).contains(u)).ok_or_else(|| PsError::BadInput("Start the setup from the Corevoy window.".into()))?;
    copy_self()?;
    unit(SOCKET, &format!("# Written by Corevoy.\n[Unit]\nDescription=Corevoy: door to the closed spaces\n[Socket]\nListenStream={HOST_SOCKET}\nSocketUser={uid}\nSocketMode=0600\nAccept=yes\nMaxConnections=16\n[Install]\nWantedBy=sockets.target\n"))?;
    unit(SERVICE, &format!("# Written by Corevoy.\n[Unit]\nDescription=Corevoy: helper for the closed spaces\nCollectMode=inactive-or-failed\n[Service]\nExecStart={SELF} serve\nStandardInput=socket\nStandardOutput=socket\nStandardError=journal\n"))?;
    setup::run().await?;
    ctl(&["daemon-reload"]).await?;
    ctl(&["enable", SOCKET]).await?;
    // Also when it ran already: it may have belonged to another user of this PC.
    ctl(&["restart", SOCKET]).await
}
/// After the installer brought a newer version. Does nothing if this PC was never prepared.
pub async fn update() -> Result<()> {
    root()?;
    if !is_host() { return Ok(()); }
    copy_self()?;
    // The service connects again by itself and then meets the new helper. Jobs go on.
    let _ = ctl(&["stop", "corevoy-door@*"]).await;
    // New programs for the spaces are made in the background, after the installer has ended.
    if setup::version() != 0 && setup::version() != ps_guest::proto::SETUP_VERSION {
        let _ = run("/usr/bin/systemd-run", &["--no-block", "--collect", "--quiet", "--unit=corevoy-setup", "--nice=15", SELF, "setup"], None, 30).await;
    }
    Ok(())
}
/// Takes back everything that the setup and the spaces made. Installed packages stay: other
/// programs may use them by now.
pub async fn remove() -> Result<()> {
    root()?;
    // Without the door, but with files: a setup that was cut off.
    setup::clear_build().await;
    if !is_host() && !Path::new(OPT).exists() && !Path::new(VAR).exists() { return Ok(()); }
    let _ = ctl(&["disable", "--now", SOCKET]).await;
    let _ = ctl(&["stop", "corevoy-door@*"]).await;
    if setup::version() != 0 {
        // One that fails must not keep the others here. A disk still in use is found below.
        match Spaces::open().await {
            Ok(s) => for p in s.peers().await { if let Err(e) = s.forget(&p).await { eprintln!("space {}: {e}", p.0); } },
            Err(e) => eprintln!("spaces: {e}"),
        }
    }
    let _ = ctl(&["stop", "corevoy.slice"]).await;
    let _ = ctl(&["revert", "corevoy.slice"]).await;
    let _ = fs::remove_dir("/sys/fs/cgroup/corevoy.slice");
    // Users whose space was damaged, so that nothing above knew them.
    for l in fs::read_to_string("/etc/passwd").map_err(int)?.lines().filter(|l| l.starts_with("ps-") && l.contains(":Corevoy space:")) {
        if let Some(u) = l.split(':').next() { if let Err(e) = run("/usr/sbin/userdel", &[u], None, 20).await { eprintln!("user {u}: {e}"); } }
    }
    let _ = run("/usr/sbin/nft", &["delete", "table", "inet", "corevoy"], None, 10).await;
    // Every disk was unmounted above, or we would not be here.
    if fs::read_to_string("/proc/mounts").map_err(int)?.lines().any(|l| l.contains(" /var/lib/corevoy/")) { return Err(int("A disk of a space is still in use.")); }
    for d in [RUN, VAR, OPT] { match fs::remove_dir_all(d) { Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(int(format!("{d}: {e}"))), _ => {} } }
    for u in [SOCKET, SERVICE] { let _ = fs::remove_file(Path::new(UNITS).join(u)); }
    ctl(&["daemon-reload"]).await
}
