//! What only Windows itself can tell or do about the disk file of our Ubuntu.
#![allow(unsafe_code)] // Calls of Windows: the registry, rights and virtual disks. No administrator needed.
use ps_core::types::*;
use std::path::{Path, PathBuf};
use windows_sys::Win32::{
    Foundation::{CloseHandle, GetLastError, LocalFree, ERROR_ALREADY_EXISTS, ERROR_SHARING_VIOLATION, ERROR_SUCCESS, HANDLE},
    Security::{
        Authorization::{ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1},
        GetTokenInformation, TokenUser, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER,
    },
    Storage::{FileSystem::CreateDirectoryW, Vhd::*},
    System::{Registry::*, Threading::{GetCurrentProcess, OpenProcessToken}},
};

fn last(what: &str) -> PsError { PsError::Internal(format!("{what}: {}", std::io::Error::last_os_error())) }

fn wide(s: impl AsRef<std::ffi::OsStr>) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    s.as_ref().encode_wide().chain([0]).collect()
}
fn value(key: &str, name: &str) -> Option<String> {
    let (key, name) = (wide(key), wide(name));
    let mut buf = [0u16; 1024];
    let mut len = size_of_val(&buf) as u32;
    // SAFETY: both names end with 0, and `len` is the size of `buf` in bytes.
    let r = unsafe { RegGetValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), buf.as_mut_ptr().cast(), &mut len) };
    (r == ERROR_SUCCESS).then(|| String::from_utf16_lossy(&buf[..(len as usize / 2).saturating_sub(1).min(buf.len())]))
}
/// The folder in which WSL keeps the disk of the distribution with this name.
pub fn place_of(distro: &str) -> Option<PathBuf> {
    const LXSS: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Lxss";
    let mut key: HKEY = std::ptr::null_mut();
    // SAFETY: the name ends with 0; the key is closed below.
    if unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, wide(LXSS).as_ptr(), 0, KEY_READ, &mut key) } != ERROR_SUCCESS {
        return None;
    }
    let mut found = None;
    for i in 0.. {
        let mut buf = [0u16; 256];
        let mut len = buf.len() as u32;
        // SAFETY: `len` is the size of `buf` in characters.
        let r = unsafe { RegEnumKeyExW(key, i, buf.as_mut_ptr(), &mut len, std::ptr::null(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut()) };
        if r != ERROR_SUCCESS {
            break;
        }
        let sub = format!("{LXSS}\\{}", String::from_utf16_lossy(&buf[..len as usize]));
        if value(&sub, "DistributionName").is_some_and(|n| n.eq_ignore_ascii_case(distro)) {
            found = value(&sub, "BasePath").map(|p| PathBuf::from(p.strip_prefix("\\\\?\\").unwrap_or(&p)));
            break;
        }
    }
    // SAFETY: opened above.
    unsafe { RegCloseKey(key) };
    found
}
/// Gives the empty parts of the disk file back to Windows. false = the file is in use: WSL lets go
/// of it only when no other distribution runs either.
pub fn compact(file: &Path) -> Result<bool> {
    let kind = VIRTUAL_STORAGE_TYPE { DeviceId: VIRTUAL_STORAGE_TYPE_DEVICE_VHDX, VendorId: VIRTUAL_STORAGE_TYPE_VENDOR_MICROSOFT };
    let mut h = std::ptr::null_mut();
    let fail = |step: &str, r: u32| PsError::Internal(format!("{step}: {}", std::io::Error::from_raw_os_error(r as i32)));
    // SAFETY: the path ends with 0; no parameters are needed for this kind of access.
    let r = unsafe { OpenVirtualDisk(&kind, wide(file).as_ptr(), VIRTUAL_DISK_ACCESS_METAOPS, OPEN_VIRTUAL_DISK_FLAG_NONE, std::ptr::null(), &mut h) };
    if r == ERROR_SHARING_VIOLATION {
        return Ok(false);
    }
    if r != ERROR_SUCCESS {
        return Err(fail("The disk file could not be opened", r));
    }
    let mut p = COMPACT_VIRTUAL_DISK_PARAMETERS { Version: COMPACT_VIRTUAL_DISK_VERSION_1, ..Default::default() };
    p.Anonymous.Version1.Reserved = 0;
    // SAFETY: `h` was opened above and is closed here; without an OVERLAPPED the call waits for the end.
    let r = unsafe {
        let r = CompactVirtualDisk(h, COMPACT_VIRTUAL_DISK_FLAG_NONE, &p, std::ptr::null());
        CloseHandle(h);
        r
    };
    if r == ERROR_SUCCESS { Ok(true) } else { Err(fail("The disk file could not be made smaller", r)) }
}
/// Makes a folder that only this user, administrators and Windows can open. In the root of a second
/// disk every user of the PC could read it otherwise. false = something with this name is there already.
pub fn private_folder(path: &Path) -> Result<bool> {
    let sddl = wide(format!("D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;FA;;;{})", user_sid()?));
    let mut sd: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
    // SAFETY: the text ends with 0; `sd` is made by Windows and freed below.
    if unsafe { ConvertStringSecurityDescriptorToSecurityDescriptorW(sddl.as_ptr(), SDDL_REVISION_1, &mut sd, std::ptr::null_mut()) } == 0 {
        return Err(last("The rights of the folder could not be made"));
    }
    let rights = SECURITY_ATTRIBUTES { nLength: size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: sd, bInheritHandle: 0 };
    // SAFETY: the path ends with 0 and `rights` lives during the call; the error is read before the next call.
    let (made, error) = unsafe {
        let ok = CreateDirectoryW(wide(path).as_ptr(), &rights) != 0;
        let e = GetLastError();
        LocalFree(sd);
        (ok, e)
    };
    match error {
        _ if made => Ok(true),
        ERROR_ALREADY_EXISTS => Ok(false),
        e => Err(PsError::NotAllowed(format!("This disk cannot be used: {}", std::io::Error::from_raw_os_error(e as i32)))),
    }
}
/// The Windows user as text ("S-1-5-...").
pub fn user_sid() -> Result<String> {
    // SAFETY: the buffer is aligned for TOKEN_USER and as large as Windows was told; the token
    // handle is closed and the string freed exactly once.
    unsafe {
        let mut token: HANDLE = std::ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return Err(last("The Windows user could not be read"));
        }
        let mut buf = [0u64; 64];
        let mut len = 0u32;
        let ok = GetTokenInformation(token, TokenUser, buf.as_mut_ptr() as *mut std::ffi::c_void, size_of_val(&buf) as u32, &mut len);
        CloseHandle(token);
        if ok == 0 {
            return Err(last("The Windows user could not be read"));
        }
        let user = &*(buf.as_ptr() as *const TOKEN_USER);
        let mut s: *mut u16 = std::ptr::null_mut();
        if ConvertSidToStringSidW(user.User.Sid, &mut s) == 0 {
            return Err(last("The Windows user could not be read"));
        }
        let mut n = 0;
        while *s.add(n) != 0 {
            n += 1;
        }
        let out = String::from_utf16_lossy(std::slice::from_raw_parts(s, n));
        LocalFree(s as *mut std::ffi::c_void);
        Ok(out)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)] // a failing test may panic
mod tests {
    use super::*;
    #[test]
    fn a_private_folder_is_made_once() {
        assert!(user_sid().unwrap().starts_with("S-1-5-"));
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("Corevoy");
        assert!(private_folder(&p).unwrap() && !private_folder(&p).unwrap());
        std::fs::write(p.join("x"), "1").unwrap();
        // Only Windows, administrators and we ourselves.
        let o = std::process::Command::new("icacls").arg(&p).output().unwrap();
        let o = String::from_utf8_lossy(&o.stdout).into_owned();
        assert_eq!(o.matches("(OI)(CI)(F)").count(), 3, "{o}");
        assert!(private_folder(&d.path().join("no").join("way")).is_err());
    }
}
