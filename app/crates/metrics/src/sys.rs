#![allow(unsafe_code)] // small wrappers around single Windows calls
use std::{ffi::c_void, mem::size_of, os::windows::ffi::OsStringExt, path::{Path, PathBuf}};
use windows::{core::HSTRING, Win32::{
    Foundation::*,
    Graphics::Dxgi::*,
    NetworkManagement::{IpHelper::*, Ndis::IfOperStatusUp},
    Networking::WinSock::{AF_INET, IN_ADDR, IN_ADDR_0, SOCKADDR_IN},
    Storage::FileSystem::*,
    System::{Ioctl::IOCTL_STORAGE_QUERY_PROPERTY, IO::DeviceIoControl, Power::*, Registry::*, SystemInformation::*, Threading::*},
    UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO},
}};

fn text(w: &[u16]) -> String { String::from_utf16_lossy(w.split(|c| *c == 0).next().unwrap_or(&[])).trim().to_string() }

// ---- registry (reading only, 64-bit view) ----
pub fn reg_string(key: &str, value: &str) -> Option<String> {
    let mut buf = [0u16; 512];
    let mut size = size_of::<[u16; 512]>() as u32;
    // SAFETY: `size` is the length of `buf` in bytes; Windows ends the text with a zero.
    let r = unsafe { RegGetValueW(HKEY_LOCAL_MACHINE, &HSTRING::from(key), &HSTRING::from(value), RRF_RT_REG_SZ | RRF_SUBKEY_WOW6464KEY, None, Some(buf.as_mut_ptr().cast()), Some(&mut size)) };
    (r == ERROR_SUCCESS).then(|| text(&buf)).filter(|s| !s.is_empty())
}
pub fn reg_key_exists(key: &str) -> bool {
    let mut h = HKEY::default();
    // SAFETY: valid text and out pointer; the key is closed below.
    let r = unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, &HSTRING::from(key), None, KEY_READ | KEY_WOW64_64KEY, &mut h) };
    // SAFETY: opened just before.
    if r == ERROR_SUCCESS { let _ = unsafe { RegCloseKey(h) }; }
    r == ERROR_SUCCESS || r == ERROR_ACCESS_DENIED // denied = it is there
}
pub fn windows_build() -> u32 { reg_string(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion", "CurrentBuildNumber").and_then(|v| v.parse().ok()).unwrap_or(0) }

// ---- processor ----
pub fn cpu_name() -> String { reg_string(r"HARDWARE\DESCRIPTION\System\CentralProcessor\0", "ProcessorNameString").unwrap_or_default() }
// SAFETY: no pointers.
pub fn threads() -> u32 { unsafe { GetActiveProcessorCount(ALL_PROCESSOR_GROUPS) } }
pub fn cores() -> u32 {
    let mut len = 0;
    // SAFETY: asks only for the size.
    let _ = unsafe { GetLogicalProcessorInformationEx(RelationProcessorCore, None, &mut len) };
    let mut buf = vec![0u64; (len as usize).div_ceil(8)]; // u64: aligned for the structure
    // SAFETY: `buf` holds at least `len` bytes.
    if len == 0 || unsafe { GetLogicalProcessorInformationEx(RelationProcessorCore, Some(buf.as_mut_ptr().cast()), &mut len) }.is_err() { return 0; }
    let bytes: Vec<u8> = buf.iter().flat_map(|v| v.to_le_bytes()).take(len as usize).collect();
    // Records of different length: u32 relation, u32 size, ... One per core.
    let (mut at, mut n) = (0, 0);
    while let Some(s) = bytes.get(at + 4..at + 8) {
        let size = u32::from_le_bytes([s[0], s[1], s[2], s[3]]) as usize;
        if size < 8 { break; }
        (at, n) = (at + size, n + 1);
    }
    n
}
#[cfg(target_arch = "x86_64")]
#[allow(unused_unsafe)] // the call is safe in newer Rust
fn cpuid(leaf: u32) -> std::arch::x86_64::CpuidResult {
    // SAFETY: every x86-64 processor has CPUID.
    unsafe { std::arch::x86_64::__cpuid(leaf) }
}
#[cfg(target_arch = "x86_64")]
fn is_intel() -> bool { cpuid(0).ebx == u32::from_le_bytes(*b"Genu") }
/// Highest turbo clock as the processor itself reports it (Intel).
#[cfg(target_arch = "x86_64")]
pub fn cpuid_max_mhz() -> Option<u32> {
    (is_intel() && cpuid(0).eax >= 0x16).then(|| cpuid(0x16).ebx & 0xFFFF).filter(|m| *m > 0)
}
#[cfg(target_arch = "x86_64")]
fn hypervisor_runs() -> bool { cpuid(1).ecx >> 31 == 1 }
#[cfg(not(target_arch = "x86_64"))]
pub fn cpuid_max_mhz() -> Option<u32> { None }
#[cfg(not(target_arch = "x86_64"))]
fn hypervisor_runs() -> bool { false }
/// On in the firmware. While Hyper-V runs, Windows no longer reports the firmware bit.
// SAFETY: no pointers.
pub fn virtualization() -> bool { hypervisor_runs() || unsafe { IsProcessorFeaturePresent(PF_VIRT_FIRMWARE_ENABLED) }.as_bool() }

#[derive(Clone, Copy)]
pub struct CpuTimes { idle: u64, all: u64 }
pub fn cpu_times() -> Option<CpuTimes> {
    let (mut i, mut k, mut u) = Default::default();
    // SAFETY: valid out pointers.
    unsafe { GetSystemTimes(Some(&mut i), Some(&mut k), Some(&mut u)) }.ok()?;
    let n = |f: FILETIME| (u64::from(f.dwHighDateTime) << 32) | u64::from(f.dwLowDateTime);
    Some(CpuTimes { idle: n(i), all: n(k) + n(u) }) // kernel time contains idle time
}
impl CpuTimes {
    pub fn busy_pct_since(&self, old: &Self) -> Option<f32> {
        let all = self.all.checked_sub(old.all).filter(|v| *v > 0)?;
        Some((100.0 * (1.0 - self.idle.saturating_sub(old.idle) as f64 / all as f64)) as f32)
    }
}

// ---- memory, firmware ----
#[derive(Clone, Copy)]
pub struct Amount { pub total: u64, pub free: u64 }
pub fn ram() -> Option<Amount> {
    let mut m = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    // SAFETY: dwLength is set as Windows asks.
    unsafe { GlobalMemoryStatusEx(&mut m) }.ok()?;
    Some(Amount { total: m.ullTotalPhys, free: m.ullAvailPhys })
}
pub fn smbios() -> Vec<u8> {
    // SAFETY: first call asks for the size, second fills the buffer of that size.
    unsafe {
        let mut b = vec![0; GetSystemFirmwareTable(RSMB, 0, None) as usize];
        let n = GetSystemFirmwareTable(RSMB, 0, Some(&mut b)) as usize;
        b.truncate(n);
        b
    }
}
pub fn system_dir() -> Option<PathBuf> {
    let mut b = [0u16; 260];
    // SAFETY: the slice carries its length.
    let n = unsafe { GetSystemDirectoryW(Some(&mut b)) } as usize;
    (n > 0 && n < b.len()).then(|| std::ffi::OsString::from_wide(&b[..n]).into())
}
/// For example `C:\`.
pub fn system_drive() -> PathBuf {
    system_dir().and_then(|d| d.ancestors().last().map(Path::to_path_buf)).unwrap_or_else(|| PathBuf::from("C:\\"))
}

// ---- graphics ----
pub struct Gpu { pub name: String, pub vram: u64, pub nvidia: bool, /** As in counter names. */ pub luid: String }
/// The card with the most own memory. Programs that only play a card are left out.
pub fn main_gpu() -> Option<Gpu> {
    // SAFETY: COM calls through the safe-counting wrappers of the `windows` crate.
    unsafe {
        let f: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
        (0..16).map_while(|i| f.EnumAdapters1(i).ok()).filter_map(|a| a.GetDesc1().ok())
            .filter(|d| d.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 == 0)
            .reduce(|best, d| if d.DedicatedVideoMemory > best.DedicatedVideoMemory { d } else { best })
            .map(|d| Gpu { name: text(&d.Description), vram: d.DedicatedVideoMemory as u64, nvidia: d.VendorId == 0x10DE,
                luid: format!("luid_0x{:08x}_0x{:08x}_", d.AdapterLuid.HighPart, d.AdapterLuid.LowPart) })
    }
}

// ---- disk ----
pub fn disk_space(folder: &Path) -> Option<Amount> {
    let (mut free, mut total) = (0, 0);
    // SAFETY: valid text and out pointers.
    unsafe { GetDiskFreeSpaceExW(&HSTRING::from(folder), Some(&mut free), Some(&mut total), None) }.ok()?;
    Some(Amount { total, free })
}
/// How the drive is connected (STORAGE_BUS_TYPE), and if it spins. Opens it without read or write rights,
/// so no administrator is needed.
fn storage(drive: &Path) -> Option<(u8, Option<bool>)> {
    let name = format!(r"\\.\{}", drive.to_string_lossy().trim_end_matches('\\'));
    // SAFETY: valid text; the handle is closed below.
    let h = unsafe { CreateFileW(&HSTRING::from(name), 0, FILE_SHARE_READ | FILE_SHARE_WRITE, None, OPEN_EXISTING, FILE_FLAGS_AND_ATTRIBUTES(0), None) }.ok()?;
    let ask = |property: u32| -> Option<[u8; 1024]> {
        let query = [property, 0, 0]; // STORAGE_PROPERTY_QUERY: id, standard query, no more parameters
        let (mut out, mut n) = ([0u8; 1024], 0);
        // SAFETY: both buffers live during the call and their true sizes are given.
        unsafe { DeviceIoControl(h, IOCTL_STORAGE_QUERY_PROPERTY, Some(query.as_ptr().cast::<c_void>()), 12, Some(out.as_mut_ptr().cast()), 1024, Some(&mut n), None) }.ok()?;
        (n > 8).then_some(out)
    };
    // STORAGE_DEVICE_DESCRIPTOR.BusType at byte 28; DEVICE_SEEK_PENALTY_DESCRIPTOR.IncursSeekPenalty at byte 8.
    let bus = ask(0).map_or(0, |d| d[28]);
    let spins = ask(7).map(|d| d[8] != 0);
    // SAFETY: our own handle, closed once.
    let _ = unsafe { CloseHandle(h) };
    Some((bus, spins))
}
/// "NVMe SSD", "SSD" or "HDD".
pub fn disk_kind(drive: &Path) -> Option<String> {
    match storage(drive)? { (17, _) => Some("NVMe SSD".into()), (_, Some(true)) => Some("HDD".into()), (_, Some(false)) => Some("SSD".into()), _ => None }
}
/// SCSI, ATA, RAID, SAS, SATA, Storage Spaces, NVMe, UFS. Not USB, memory cards, network or disk files:
/// they come and go.
const BUILT_IN: [u8; 8] = [1, 3, 8, 10, 11, 16, 17, 19];
/// Name of the volume, if this is a built-in disk of Windows' own kind. A locked disk is left out.
pub fn built_in(drive: &Path) -> Option<String> {
    let root = HSTRING::from(drive);
    let (mut name, mut kind) = ([0u16; 261], [0u16; 32]);
    // SAFETY: valid text ending with 0, and buffers with their true sizes.
    unsafe {
        if GetDriveTypeW(&root) != 3 { return None; } // DRIVE_FIXED
        GetVolumeInformationW(&root, Some(&mut name), None, None, None, Some(&mut kind)).ok()?;
    }
    (matches!(text(&kind).as_str(), "NTFS" | "ReFS") && BUILT_IN.contains(&storage(drive)?.0)).then(|| text(&name))
}
/// `C:\`, `D:\` ...
pub fn drives() -> Vec<PathBuf> {
    // SAFETY: no pointers.
    let bits = unsafe { GetLogicalDrives() };
    (0..26u8).filter(|i| bits >> i & 1 == 1).map(|i| PathBuf::from(format!("{}:\\", (b'A' + i) as char))).collect()
}

// ---- network ----
pub struct Net { pub kind: &'static str, pub link_mbit: Option<u32> }
struct Row { luid: u64, index: u32, kind: u32, link: u64, down: u64, up: u64 }
/// Bytes per physical adapter. Per adapter, so one that comes or goes makes no false peak.
pub struct NetTotals(Vec<(u64, u64, u64)>);
fn adapters() -> Option<Vec<Row>> {
    let mut t = std::ptr::null_mut();
    // SAFETY: Windows gives a table that we free below.
    if unsafe { GetIfTable2(&mut t) } != ERROR_SUCCESS || t.is_null() { return None; }
    // SAFETY: the table has NumEntries rows.
    let rows = unsafe { std::slice::from_raw_parts((*t).Table.as_ptr(), (*t).NumEntries as usize) };
    // Bit 0 = real hardware, bit 1 = a filter layer that shows the same adapter again.
    let v = rows.iter().filter(|r| r.InterfaceAndOperStatusFlags._bitfield & 3 == 1 && r.OperStatus == IfOperStatusUp).map(|r| Row {
        // SAFETY: both views of the union are plain numbers.
        luid: unsafe { r.InterfaceLuid.Value }, index: r.InterfaceIndex, kind: r.Type, link: r.ReceiveLinkSpeed, down: r.InOctets, up: r.OutOctets,
    }).collect();
    // SAFETY: from GetIfTable2, freed once, `rows` is no longer used.
    unsafe { FreeMibTable(t.cast()) };
    Some(v)
}
pub fn net_totals() -> Option<NetTotals> { adapters().map(|v| NetTotals(v.into_iter().map(|r| (r.luid, r.down, r.up)).collect())) }
impl NetTotals {
    pub fn mbit_since(&self, old: &Self, secs: f32) -> (f32, f32) {
        if secs < 0.05 { return (0.0, 0.0); }
        let (mut down, mut up) = (0, 0);
        for (id, d, u) in &self.0 {
            if let Some((_, od, ou)) = old.0.iter().find(|o| o.0 == *id) { down += d.saturating_sub(*od); up += u.saturating_sub(*ou); }
        }
        let mbit = |b: u64| (b as f64 * 8.0 / 1e6) as f32 / secs;
        (mbit(down), mbit(up))
    }
}
/// The adapter that the internet uses; behind a VPN the fastest real one.
pub fn main_net() -> Option<Net> {
    let mut best = 0;
    let to = SOCKADDR_IN { sin_family: AF_INET, sin_addr: IN_ADDR { S_un: IN_ADDR_0 { S_addr: u32::from_ne_bytes([1, 1, 1, 1]) } }, ..Default::default() };
    // SAFETY: a full IPv4 address; Windows only looks into its route table and sends nothing.
    unsafe { GetBestInterfaceEx(std::ptr::from_ref(&to).cast(), &mut best) };
    let r = adapters()?.into_iter().max_by_key(|r| (r.index == best, if r.link == u64::MAX { 0 } else { r.link }))?;
    Some(Net {
        kind: match r.kind { IF_TYPE_IEEE80211 => "Wi-Fi", IF_TYPE_ETHERNET_CSMACD => "Ethernet", 243 | 244 => "Mobile", _ => "Other" },
        link_mbit: (r.link != 0 && r.link != u64::MAX).then_some((r.link / 1_000_000) as u32),
    })
}

// ---- power, owner ----
#[derive(Default)]
pub struct Battery { pub pct: Option<u8>, pub on_battery: bool }
pub fn battery() -> Battery {
    let mut s = SYSTEM_POWER_STATUS::default();
    // SAFETY: valid out pointer.
    if unsafe { GetSystemPowerStatus(&mut s) }.is_err() { return Battery::default(); }
    let has = s.BatteryFlag != 255 && s.BatteryFlag & 128 == 0;
    Battery { pct: (has && s.BatteryLifePercent <= 100).then_some(s.BatteryLifePercent), on_battery: s.ACLineStatus == 0 }
}
pub fn idle_ms() -> u64 {
    let mut i = LASTINPUTINFO { cbSize: size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
    // SAFETY: cbSize is set. Both clocks have 32 bits and start again after 49 days: wrapping difference.
    unsafe { if GetLastInputInfo(&mut i).as_bool() { u64::from(GetTickCount().wrapping_sub(i.dwTime)) } else { 0 } }
}
