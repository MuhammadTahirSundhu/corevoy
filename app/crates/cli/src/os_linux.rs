//! What `voy` needs from Linux. The Windows twin is `os_windows.rs`.
use ps_core::types::{PsError, Result};
use std::{collections::BTreeSet, os::unix::{fs::MetadataExt, process::ExitStatusExt}, path::PathBuf, time::Duration};
use tokio::net::UnixStream;

pub type Conn = UnixStream;
/// Opens the connection to the background program. Refuses a program of another user.
pub async fn connect(name: &str, wait: Duration) -> Result<Conn> {
    let c = tokio::time::timeout(wait, UnixStream::connect(name)).await.map_err(|_| PsError::NotReady("Corevoy did not answer in time".into()))?;
    let c = c.map_err(|e| crate::client::cannot_reach(&e))?;
    let me = std::fs::metadata("/proc/self").map(|m| m.uid());
    match (c.peer_cred(), me) {
        (Ok(p), Ok(me)) if p.uid() == me => Ok(c),
        _ => Err(PsError::NotAllowed("another user holds the Corevoy connection; nothing was sent".into())),
    }
}
/// Folders where an organization puts settings of Claude Code.
pub fn managed_dirs() -> BTreeSet<PathBuf> { ["/etc/claude-code".into()].into() }
pub fn managed_texts() -> Option<Vec<String>> { Some(vec![]) }

/// The command on this PC. Arguments stay as they are: no shell in between.
pub fn local_command(argv: &[String]) -> tokio::process::Command {
    let mut c = tokio::process::Command::new(&argv[0]);
    c.args(&argv[1..]);
    c
}
/// Like a shell: 128 + the signal that ended the program.
pub fn exit_code(s: std::process::ExitStatus) -> i32 { s.code().unwrap_or_else(|| 128 + s.signal().unwrap_or(1)) }
