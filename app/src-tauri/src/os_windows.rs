//! What only Windows does. The Linux twin is `os_linux.rs`.
#![allow(unsafe_code)] // One question to Windows that has no safe wrapper.
use std::{ffi::c_void, io, os::windows::{io::{AsRawHandle, RawHandle}, process::CommandExt}, process::Command};
use tokio::net::windows::named_pipe::{ClientOptions, NamedPipeClient};
use windows::Win32::{Foundation::*, Security::*, System::{Pipes::GetNamedPipeServerProcessId, Threading::*}};

struct Owned(HANDLE);
impl Drop for Owned {
    fn drop(&mut self) {
        // SAFETY: a handle that we opened, closed once.
        let _ = unsafe { CloseHandle(self.0) };
    }
}
/// The TOKEN_USER of a process. The buffer also holds the SID that the structure points to.
fn user_of(process: HANDLE) -> Option<Vec<u64>> {
    let (mut token, mut len, mut buf) = (HANDLE::default(), 0, vec![0u64; 32]);
    // SAFETY: a valid process handle; `buf` is aligned for TOKEN_USER and its true size is given.
    unsafe {
        OpenProcessToken(process, TOKEN_QUERY, &mut token).ok()?;
        let token = Owned(token);
        GetTokenInformation(token.0, TokenUser, Some(buf.as_mut_ptr().cast::<c_void>()), 256, &mut len).ok()?;
    }
    Some(buf)
}
/// Does the same Windows user run the other end of the pipe? Someone else could have made a pipe with our name first.
fn server_is_me(pipe: RawHandle) -> bool {
    let mut pid = 0;
    // SAFETY: an open pipe handle and valid out pointers. Both buffers start with a TOKEN_USER and live until the end.
    unsafe {
        if GetNamedPipeServerProcessId(HANDLE(pipe), &mut pid).is_err() {
            return false;
        }
        let Ok(p) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return false };
        let p = Owned(p);
        let (Some(a), Some(b)) = (user_of(p.0), user_of(GetCurrentProcess())) else { return false };
        EqualSid((*a.as_ptr().cast::<TOKEN_USER>()).User.Sid, (*b.as_ptr().cast::<TOKEN_USER>()).User.Sid).is_ok()
    }
}

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const PIPE_BUSY: i32 = 231;
pub type Conn = NamedPipeClient;
/// Opens the line and checks who answers. `WouldBlock` = busy, try again at once.
pub async fn connect(name: &str) -> io::Result<Conn> {
    // tokio lets the other end see who we are, but not act as us.
    match ClientOptions::new().open(name) {
        Ok(p) if server_is_me(p.as_raw_handle()) => Ok(p),
        Ok(_) => Err(io::ErrorKind::PermissionDenied.into()),
        Err(e) if e.raw_os_error() == Some(PIPE_BUSY) => Err(io::ErrorKind::WouldBlock.into()),
        Err(e) => Err(e),
    }
}
/// Starts a program that goes on when this window ends.
pub fn start_apart(c: &mut Command) -> io::Result<()> { c.creation_flags(CREATE_NO_WINDOW).spawn().map(drop) }
/// Where this system removes programs.
pub fn installed_apps() -> io::Result<()> {
    let windows = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    Command::new(std::path::Path::new(&windows).join("explorer.exe")).arg("ms-settings:appsfeatures").spawn().map(drop)
}
