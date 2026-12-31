//! Linux: the spaces are on this PC itself. The same helper as in Windows runs as root; systemd
//! starts it when we open its socket, which only the user who did the setup can open. Root is
//! needed only for the setup and the removal: then the system itself asks for the password.
use crate::client::{hello, Link, Progress};
use ps_core::types::*;
use ps_guest::{mux::Mux, proto::*};
use std::{path::Path, process::Stdio, time::Duration};
use tokio::{io::{AsyncBufReadExt, BufReader}, net::UnixStream, process::Command, sync::Mutex, time::timeout};

/// Comes with the installer, belongs to root.
const HELPER: &str = "/usr/lib/corevoy/ps-guest";

fn int(e: impl std::fmt::Display) -> PsError { PsError::Internal(e.to_string()) }
pub fn missing() -> PsError { PsError::NotFound("The part for closed spaces is not installed.".into()) }
pub async fn registered() -> Result<bool> { Ok(Path::new(HOST_SOCKET).exists()) }

static SETUP: Mutex<()> = Mutex::const_new(());

/// The spaces are in the system itself: they cannot be on a disk that is away while Linux runs.
pub fn away() -> Option<String> { None }
pub async fn install(_data: &Path, _disk: Option<&str>, progress: Progress) -> Result<()> {
    let Ok(_one) = SETUP.try_lock() else { return Err(PsError::NotReady("The setup is running already.".into())) };
    if link().await.is_err() {
        let _ = progress.send(("Linux asks for your password to prepare this PC".into(), 1)).await;
        as_root("host-setup", Some(&progress)).await?;
        link().await?;
    }
    let _ = progress.send(("Ready".into(), 100)).await;
    Ok(())
}
/// The spaces are plain folders here: there is nothing to give back.
pub async fn wasteful() -> Result<bool> { Ok(false) }
pub async fn rest() -> Result<bool> { Ok(true) }
pub async fn shrink() -> Result<bool> { Ok(true) }
pub async fn remove(_data: &Path) -> Result<()> {
    let Ok(_one) = SETUP.try_lock() else { return Err(PsError::NotReady("The setup is running.".into())) };
    if registered().await? { as_root("host-remove", None).await?; }
    Ok(())
}
/// Runs one of the two root steps of our helper after the owner approved it in the system's own window.
async fn as_root(step: &str, progress: Option<&Progress>) -> Result<()> {
    if !Path::new(HELPER).is_file() { return Err(PsError::NotReady("Install Corevoy with its installer first: the helper for closed spaces is missing.".into())); }
    let mut c = Command::new("/usr/bin/pkexec").args([HELPER, step]).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(|_| PsError::NotReady("This Linux has no window to ask for the password (pkexec is missing).".into()))?;
    let err = c.stderr.take();
    let err = tokio::spawn(async move { let mut last = String::new(); if let Some(e) = err { let mut l = BufReader::new(e).lines(); while let Ok(Some(x)) = l.next_line().await { if !x.trim().is_empty() { last = x; } } } last });
    if let Some(o) = c.stdout.take() {
        let mut l = BufReader::new(o).lines();
        while let Some(x) = timeout(Duration::from_secs(4000), l.next_line()).await.map_err(|_| PsError::NotReady("The setup took too long.".into()))?.map_err(int)? {
            if let Some(((p, t), to)) = x.strip_prefix("P ").and_then(|x| x.split_once(' ')).zip(progress) { let _ = to.send((t.to_string(), p.parse::<u8>().unwrap_or(0).min(99))).await; }
        }
    }
    let st = c.wait().await.map_err(int)?;
    match st.code() {
        Some(0) => Ok(()),
        // pkexec: 126 = the owner closed the question, 127 = not allowed or nobody to ask.
        Some(126 | 127) => Err(PsError::NotAllowed("The password question was closed or could not be shown. Nothing was changed.".into())),
        _ => Err(int(format!("This PC could not be prepared: {}", err.await.unwrap_or_default()))),
    }
}
pub async fn link() -> Result<Link> {
    let c = UnixStream::connect(HOST_SOCKET).await.map_err(|e| if e.kind() == std::io::ErrorKind::NotFound { missing() } else { PsError::NotReady(format!("The part for closed spaces cannot be reached: {e}")) })?;
    let root = c.peer_cred().map_err(int)?.uid() == 0;
    if !root { return Err(PsError::NotAllowed("Another program holds the place of our helper; nothing was sent.".into())); }
    let (r, w) = c.into_split();
    let (mux, _) = Mux::start(r, w);
    let k = Link { mux, _child: None };
    match hello(&k.mux, 60).await? {
        (VERSION, _, OLDEST_SETUP..=SETUP_VERSION) => Ok(k),
        _ => Err(PsError::NotReady("The part for closed spaces needs an update. Run the setup again.".into())),
    }
}
