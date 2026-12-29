//! What only Windows itself can tell or do about the disk file of our Ubuntu.
#![allow(unsafe_code)] // Calls of Windows: the registry and virtual disks. No administrator needed.
use ps_core::types::*;
use std::path::{Path, PathBuf};
use windows_sys::Win32::{
    Foundation::{CloseHandle, ERROR_SHARING_VIOLATION, ERROR_SUCCESS},
    Storage::Vhd::*,
    System::Registry::*,
};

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
