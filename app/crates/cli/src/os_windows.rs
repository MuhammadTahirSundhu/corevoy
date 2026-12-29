#![allow(unsafe_code)] // small wrappers around single Windows calls
use ps_core::types::{PsError, Result};
use std::{ffi::c_void, path::{Path, PathBuf}, os::windows::io::{AsRawHandle, RawHandle}, time::{Duration, Instant}};
use tokio::net::windows::named_pipe::{ClientOptions, NamedPipeClient};
use windows::{core::HSTRING, Win32::{Foundation::*, Security::*, System::{Pipes::GetNamedPipeServerProcessId, Registry::*, Threading::*}}};

pub type Conn = NamedPipeClient;
const PIPE_BUSY: i32 = 231;
/// Opens the connection to the background program. Refuses a pipe of another Windows user.
pub async fn connect(name: &str, wait: Duration) -> Result<Conn> {
    let end = Instant::now() + wait;
    let pipe = loop {
        // tokio opens the pipe so that the server can identify us, but not act as us.
        match ClientOptions::new().open(name) {
            Ok(p) => break p,
            Err(e) if e.raw_os_error() == Some(PIPE_BUSY) && Instant::now() < end => tokio::time::sleep(Duration::from_millis(10)).await,
            Err(e) => return Err(crate::client::cannot_reach(&e)),
        }
    };
    if !server_is_me(pipe.as_raw_handle()) {
        return Err(PsError::NotAllowed("another Windows user holds the Corevoy pipe; nothing was sent".into()));
    }
    Ok(pipe)
}

struct Owned(HANDLE);
impl Drop for Owned {
    fn drop(&mut self) {
        // SAFETY: a handle that we opened, closed once.
        let _ = unsafe { CloseHandle(self.0) };
    }
}
/// TOKEN_USER of a process: the buffer holds the structure and, behind it, the SID it points to.
fn user_of(process: HANDLE) -> Option<Vec<u64>> {
    let (mut t, mut n) = (HANDLE::default(), 0);
    let mut buf = vec![0u64; 32];
    // SAFETY: valid process handle; `buf` is aligned and its true size is given.
    unsafe {
        OpenProcessToken(process, TOKEN_QUERY, &mut t).ok()?;
        let t = Owned(t);
        GetTokenInformation(t.0, TokenUser, Some(buf.as_mut_ptr().cast::<c_void>()), 256, &mut n).ok()?;
    }
    Some(buf)
}
/// Folders where an organization puts settings of Claude Code.
pub fn managed_dirs() -> std::collections::BTreeSet<std::path::PathBuf> {
    let env = |n: &str| std::env::var_os(n).filter(|v| !v.is_empty()).map(std::path::PathBuf::from);
    [env("ProgramFiles"), env("ProgramW6432"), Some(r"C:\Program Files".into())].into_iter().flatten().map(|p| p.join("ClaudeCode")).collect()
}
/// Settings of an organization in the registry. None = there, but not readable.
pub fn managed_texts() -> Option<Vec<String>> {
    let mut v = vec![];
    for machine in [true, false] { v.extend(registry_text(machine, r"SOFTWARE\Policies\ClaudeCode", "Settings").ok()?); }
    Some(v)
}
/// A text of the registry (64-bit view, reading only). `machine`: HKEY_LOCAL_MACHINE, else HKEY_CURRENT_USER.
/// Ok(None) = not there; Err = there, but not a text or not readable.
pub fn registry_text(machine: bool, key: &str, value: &str) -> std::result::Result<Option<String>, u32> {
    let root = if machine { HKEY_LOCAL_MACHINE } else { HKEY_CURRENT_USER };
    let (key, value) = (HSTRING::from(key), HSTRING::from(value));
    let kind = RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ | RRF_NOEXPAND | RRF_SUBKEY_WOW6464KEY;
    let mut buf: Vec<u16> = vec![0; 4096];
    // It may grow between two tries.
    for _ in 0..4 {
        let mut size = (buf.len() * 2) as u32;
        // SAFETY: valid texts; `size` is the length of `buf` in bytes, which Windows never exceeds.
        let r = unsafe { RegGetValueW(root, &key, &value, kind, None, Some(buf.as_mut_ptr().cast()), Some(&mut size)) };
        match r {
            ERROR_SUCCESS => return Ok(Some(String::from_utf16_lossy(&buf[..size as usize / 2]).trim_end_matches('\0').to_string())),
            ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => return Ok(None),
            ERROR_MORE_DATA if size <= 8 << 20 => buf = vec![0; size as usize / 2 + 2],
            e => return Err(e.0),
        }
    }
    Err(ERROR_MORE_DATA.0)
}
/// Is the program at the other end of the pipe run by the same Windows user as we are?
fn server_is_me(pipe: RawHandle) -> bool {
    let mut pid = 0;
    // SAFETY: an open pipe handle and valid out pointers. Both buffers start with a TOKEN_USER and live until the end.
    unsafe {
        if GetNamedPipeServerProcessId(HANDLE(pipe), &mut pid).is_err() { return false; }
        let Ok(p) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return false };
        let p = Owned(p);
        let (Some(a), Some(b)) = (user_of(p.0), user_of(GetCurrentProcess())) else { return false };
        EqualSid((*a.as_ptr().cast::<TOKEN_USER>()).User.Sid, (*b.as_ptr().cast::<TOKEN_USER>()).User.Sid).is_ok()
    }
}

// ---- a command on this PC ----
/// bash.exe of Git (never the one of WSL in System32 or WindowsApps).
fn git_bash() -> Option<PathBuf> {
    std::env::var_os("MSYSTEM").or_else(|| std::env::var_os("SHELL"))?;
    std::env::split_paths(&std::env::var_os("PATH")?).map(|d| d.join("bash.exe")).find(|f| {
        let p = f.to_string_lossy().to_lowercase();
        f.is_file() && !p.contains(r"\system32\") && !p.contains(r"\windowsapps\")
    })
}
fn find_program(name: &str) -> PathBuf {
    let direct = Path::new(name);
    let dirs: Vec<PathBuf> = if name.contains(['/', '\\']) { vec![PathBuf::new()] } else { std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default() };
    let ends: &[&str] = if direct.extension().is_some() { &["", ".exe", ".cmd", ".bat"] } else { &[".exe", ".cmd", ".bat"] };
    dirs.iter().flat_map(|d| ends.iter().map(move |e| d.join(format!("{name}{e}")))).find(|f| f.is_file()).unwrap_or_else(|| direct.to_path_buf())
}
/// One argument for a Windows command line, always in quotes (the rules of the C runtime).
fn quoted(a: &str) -> String {
    let (mut out, mut slashes) = (String::from("\""), 0);
    for c in a.chars() {
        if c == '"' { out.push_str(&"\\".repeat(slashes + 1)); }
        slashes = if c == '\\' { slashes + 1 } else { 0 };
        out.push(c);
    }
    out + &"\\".repeat(slashes) + "\""
}
/// The command, through the same kind of shell that would have run it.
pub fn local_command(argv: &[String]) -> tokio::process::Command { through(git_bash(), argv) }
pub fn exit_code(s: std::process::ExitStatus) -> i32 { s.code().unwrap_or(1) }
fn through(bash: Option<PathBuf>, argv: &[String]) -> tokio::process::Command {
    match bash {
        Some(b) => {
            let mut c = tokio::process::Command::new(b);
            // Every argument in quotes: else Git Bash would expand a `*` in it.
            for a in ["-c", r#"exec "$@""#, "bash"].into_iter().chain(argv.iter().map(String::as_str)) { c.raw_arg(quoted(a)); }
            c
        }
        None => { let mut c = tokio::process::Command::new(find_program(&argv[0])); c.args(&argv[1..]); c }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)] // a failing test may panic
mod tests {
    use super::*;
    /// In Claude's Bash tool the command goes through Git Bash, which reads arguments in its own way.
    #[tokio::test]
    async fn git_bash_gets_the_same_arguments() {
        let bash = PathBuf::from(r"C:\Program Files\Git\usr\bin\bash.exe");
        if !bash.is_file() { println!("no Git Bash here: not tested"); return; }
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("args.sh"), "for a in \"$@\"; do echo \"<$a>\"; done; exit 9").unwrap();
        let args = ["a  b", "*.sh", "q\"z", "", "back\\", "$HOME", "it's", "a\\\"b"];
        let argv: Vec<String> = ["sh", "args.sh"].into_iter().chain(args).map(String::from).collect();
        let path = std::env::join_paths(std::iter::once(bash.parent().unwrap().to_path_buf()).chain(std::env::split_paths(&std::env::var_os("PATH").unwrap()))).unwrap();
        let o = through(Some(bash), &argv).current_dir(d.path()).env("PATH", path).output().await.unwrap();
        assert_eq!(o.status.code(), Some(9), "{o:?}");
        assert_eq!(String::from_utf8_lossy(&o.stdout).lines().collect::<Vec<_>>(), args.map(|a| format!("<{a}>")), "{o:?}");
    }
}
