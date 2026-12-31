//! Small wrappers around Windows calls. The only `unsafe` code of this crate.
#![allow(unsafe_code)]
use ps_core::types::{PsError, Result};
use std::{
    ffi::c_void,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    path::PathBuf,
    ptr,
    sync::atomic::{AtomicBool, Ordering::SeqCst},
    time::Duration,
};
use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};
use windows_sys::Win32::{
    Foundation::{LocalFree, ERROR_FILE_NOT_FOUND},
    Security::{
        Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1},
        Cryptography::{CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB},
        GetTokenInformation, TokenElevation, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_ELEVATION, TOKEN_QUERY,
    },
    Storage::FileSystem::GetLogicalDrives,
    System::{
        Com::CoTaskMemFree,
        JobObjects::*,
        Registry::{RegDeleteKeyValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ},
        SystemInformation::GetLocalTime,
        Threading::{GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_SET_QUOTA, PROCESS_TERMINATE},
    },
    UI::Shell::{FOLDERID_Downloads, SHGetKnownFolderPath},
};

fn os(what: &str) -> PsError {
    PsError::Internal(format!("{what}: {}", std::io::Error::last_os_error()))
}
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

/// Encrypts for the current Windows user (DPAPI). `purpose` must be the same when reading.
pub fn protect(data: &[u8], purpose: &[u8]) -> Result<Vec<u8>> {
    dpapi(data, purpose, true)
}
pub fn unprotect(data: &[u8], purpose: &[u8]) -> Result<Vec<u8>> {
    dpapi(data, purpose, false)
}
fn dpapi(data: &[u8], purpose: &[u8], seal: bool) -> Result<Vec<u8>> {
    let blob = |b: &[u8]| CRYPT_INTEGER_BLOB { cbData: b.len() as u32, pbData: b.as_ptr() as *mut u8 };
    let (input, extra) = (blob(data), blob(purpose));
    let mut out = CRYPT_INTEGER_BLOB { cbData: 0, pbData: ptr::null_mut() };
    // SAFETY: the input blobs live until the call returns and are only read; Windows allocates
    // `out`, which is copied and freed exactly once.
    unsafe {
        let ok = if seal {
            CryptProtectData(&input, ptr::null(), &extra, ptr::null(), ptr::null(), CRYPTPROTECT_UI_FORBIDDEN, &mut out)
        } else {
            CryptUnprotectData(&input, ptr::null_mut(), &extra, ptr::null(), ptr::null(), CRYPTPROTECT_UI_FORBIDDEN, &mut out)
        };
        if ok == 0 || out.pbData.is_null() {
            return Err(os("Windows could not protect or open the key of this PC"));
        }
        let v = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
        ptr::write_bytes(out.pbData, 0, out.cbData as usize);
        LocalFree(out.pbData as *mut c_void);
        Ok(v)
    }
}

/// One connected program of the same user.
pub type Conn = NamedPipeServer;
/// The place where window and command line come in.
pub struct Door {
    name: String,
    only_me: OnlyMe,
    waiting: NamedPipeServer,
}
impl Door {
    /// Fails if another program holds this name already: a second service, or someone who wants
    /// to be taken for us.
    pub fn first(name: &str) -> Result<Self> {
        let only_me = OnlyMe::new()?;
        let waiting = only_me.pipe(Self::options().first_pipe_instance(true), name).map_err(|e| {
            if e.raw_os_error() == Some(5) {
                PsError::NotReady("Corevoy is already running".into())
            } else {
                PsError::Internal(format!("pipe: {e}"))
            }
        })?;
        Ok(Self { name: name.into(), only_me, waiting })
    }
    fn options() -> ServerOptions {
        let mut o = ServerOptions::new();
        o.reject_remote_clients(true).max_instances(crate::pipe::MAX_CLIENTS + 2).in_buffer_size(64 * 1024).out_buffer_size(64 * 1024);
        o
    }
    /// The next program that connects.
    pub async fn next(&mut self) -> Conn {
        loop {
            let connected = self.waiting.connect().await;
            // The name always has a waiting end, so nobody else can take it.
            let next = loop {
                match self.only_me.pipe(&Self::options(), &self.name) {
                    Ok(p) => break p,
                    Err(e) => {
                        tracing::warn!("pipe: {e}");
                        tokio::time::sleep(Duration::from_secs(1)).await;
                    }
                }
            };
            let pipe = std::mem::replace(&mut self.waiting, next);
            if connected.is_ok() {
                return pipe;
            }
        }
    }
}

/// A file or folder that only this user can open: in Windows the user's own data folder already is.
pub fn write_private(path: &std::path::Path, data: &[u8]) -> std::io::Result<()> {
    std::fs::write(path, data)
}
pub fn private_dir(path: &std::path::Path) -> std::io::Result<()> {
    std::fs::create_dir_all(path)
}

/// Security of the named pipe: only the current user, full access, nobody else.
struct OnlyMe {
    sd: PSECURITY_DESCRIPTOR,
    attrs: Box<SECURITY_ATTRIBUTES>,
}
// SAFETY: the descriptor is never changed after creation, and freed once in Drop.
unsafe impl Send for OnlyMe {}
// SAFETY: as above, only shared for reading.
unsafe impl Sync for OnlyMe {}
impl OnlyMe {
    fn new() -> Result<Self> {
        // Protected list (no inheritance), only our user id; programs with low integrity are kept out.
        let sddl = wide(&format!("D:P(A;;GA;;;{})S:(ML;;NWNR;;;ME)", ps_box::user_sid()?));
        let mut sd: PSECURITY_DESCRIPTOR = ptr::null_mut();
        // SAFETY: `sddl` ends with a zero; `sd` is allocated by Windows and freed in Drop.
        if unsafe { ConvertStringSecurityDescriptorToSecurityDescriptorW(sddl.as_ptr(), SDDL_REVISION_1, &mut sd, ptr::null_mut()) } == 0 {
            return Err(os("pipe security"));
        }
        let attrs = Box::new(SECURITY_ATTRIBUTES { nLength: size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: sd, bInheritHandle: 0 });
        Ok(Self { sd, attrs })
    }
    fn pipe(&self, opts: &ServerOptions, name: &str) -> std::io::Result<NamedPipeServer> {
        let p = &*self.attrs as *const SECURITY_ATTRIBUTES as *mut c_void;
        // SAFETY: `p` points to a valid SECURITY_ATTRIBUTES that lives as long as self.
        unsafe { opts.create_with_security_attributes_raw(name, p) }
    }
}
impl Drop for OnlyMe {
    fn drop(&mut self) {
        // SAFETY: allocated by ConvertStringSecurityDescriptor..., freed once.
        unsafe { LocalFree(self.sd) };
    }
}

const RUN: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
/// Start with Windows, for this user only. `None` removes the entry.
pub fn set_autostart(name: &str, command: Option<&str>) -> Result<()> {
    let (key, name) = (wide(RUN), wide(name));
    // SAFETY: all strings end with a zero and live during the call; the length is in bytes.
    let rc = unsafe {
        match command {
            Some(c) => {
                let c = wide(c);
                RegSetKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr(), REG_SZ, c.as_ptr() as *const c_void, (c.len() * 2) as u32)
            }
            None => RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr()),
        }
    };
    if rc == 0 || (command.is_none() && rc == ERROR_FILE_NOT_FOUND) {
        Ok(())
    } else {
        Err(PsError::Internal(format!("start with Windows could not be changed (Windows error {rc})")))
    }
}

/// Local hour (0-23) and day of the week (Monday = 0).
pub fn local_hour_day() -> (u8, u8) {
    // SAFETY: SYSTEMTIME is plain numbers; Windows fills it.
    let t = unsafe {
        let mut t = std::mem::zeroed();
        GetLocalTime(&mut t);
        t
    };
    (t.wHour.min(23) as u8, ((t.wDayOfWeek + 6) % 7) as u8)
}

/// A program and all it starts. They end together, also when this program dies, until `let_go`.
pub struct Tree {
    job: OwnedHandle,
    gone: AtomicBool,
}
impl Tree {
    pub fn of(pid: u32) -> Result<Self> {
        // SAFETY: both handles are new and only ours; the struct is plain numbers and lives during the call.
        unsafe {
            let h = CreateJobObjectW(ptr::null(), ptr::null());
            if h.is_null() {
                return Err(os("the program cannot be watched"));
            }
            let t = Self { job: OwnedHandle::from_raw_handle(h), gone: AtomicBool::new(false) };
            let p = OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, 0, pid);
            if p.is_null() {
                return Err(os("the program ended at once"));
            }
            let p = OwnedHandle::from_raw_handle(p);
            if !t.limit(JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE) || AssignProcessToJobObject(h, p.as_raw_handle()) == 0 {
                return Err(os("the program cannot be watched"));
            }
            Ok(t)
        }
    }
    fn limit(&self, flags: JOB_OBJECT_LIMIT) -> bool {
        // SAFETY: our own open handle; the struct is plain numbers and lives during the call.
        unsafe {
            let mut i: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            i.BasicLimitInformation.LimitFlags = flags;
            SetInformationJobObject(self.job.as_raw_handle(), JobObjectExtendedLimitInformation, (&raw const i).cast(), size_of_val(&i) as u32) != 0
        }
    }
    /// It ended by itself: what it left running may stay.
    pub fn let_go(&self) {
        self.gone.store(true, SeqCst);
        self.limit(0);
    }
    pub fn end(&self) {
        if !self.gone.load(SeqCst) {
            // SAFETY: our own open handle.
            unsafe { TerminateJobObject(self.job.as_raw_handle(), 1) };
        }
    }
}
/// No window for programs that run in the background.
pub fn quiet(c: &mut tokio::process::Command) {
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    c.creation_flags(CREATE_NO_WINDOW);
}
/// Does this program have the rights of an administrator?
pub fn is_admin() -> bool {
    // SAFETY: the token handle is new and closed by its owner; Windows fills the plain struct.
    unsafe {
        let mut h = ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut h) == 0 {
            return true;
        }
        let h = OwnedHandle::from_raw_handle(h);
        let (mut e, mut n) = (TOKEN_ELEVATION { TokenIsElevated: 0 }, 0u32);
        let ok = GetTokenInformation(h.as_raw_handle(), TokenElevation, (&raw mut e).cast(), size_of::<TOKEN_ELEVATION>() as u32, &mut n);
        ok == 0 || e.TokenIsElevated != 0
    }
}
pub fn downloads() -> Option<PathBuf> {
    // SAFETY: Windows allocates the text, which ends with a zero; it is copied and freed once.
    unsafe {
        let mut p = ptr::null_mut();
        let rc = SHGetKnownFolderPath(&FOLDERID_Downloads, 0, ptr::null_mut(), &mut p);
        let v = (rc == 0 && !p.is_null()).then(|| {
            let n = (0..).take_while(|i| *p.add(*i) != 0).count();
            PathBuf::from(String::from_utf16_lossy(std::slice::from_raw_parts(p, n)))
        });
        CoTaskMemFree(p as *const c_void);
        v
    }
}
/// `C:\\`, `D:\\` and so on.
pub fn disks() -> Vec<String> {
    // SAFETY: no arguments.
    let set = unsafe { GetLogicalDrives() };
    (0..26u8).filter(|i| set & (1 << i) != 0).map(|i| format!("{}:\\", char::from(b'A' + i))).collect()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn name_is_ours_alone() {
        let name = format!(r"\\.\pipe\corevoy-test-{}", crate::state::new_id());
        let _p = Door::first(&name).unwrap();
        assert!(matches!(Door::first(&name), Err(PsError::NotReady(_))));
    }
    #[test]
    fn key_protection_round_trip() {
        let c = protect(b"secret key bytes", b"a").unwrap();
        assert!(!c.windows(6).any(|w| w == b"secret"));
        assert_eq!(unprotect(&c, b"a").unwrap(), b"secret key bytes");
        assert!(unprotect(&c, b"b").is_err());
    }
}
