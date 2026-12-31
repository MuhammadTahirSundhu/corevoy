//! The numbers from Windows. The Linux twin is `pc_linux.rs`.
//! `unsafe` is allowed only in the small wrappers `sys`, `pdh`, `nvml` and `awake`.
pub use crate::awake::KeepAwake;
use crate::{nvml, pdh::{Counter, Query}, smbios, sys, SETUP_DISK_MB};
use ps_core::{api::{DiskChoice, SetupCheck}, pc::{disk_of, space_dir}, types::*};
use std::{path::{Path, PathBuf}, time::Instant};

const MIB: u64 = 1 << 20;
const MB: u64 = 1_000_000;

/// The disk with the private Ubuntu: its free space and speed count for others.
fn space_drive() -> PathBuf {
    space_dir().and_then(|d| d.ancestors().last().map(Path::to_path_buf)).filter(|d| d.is_absolute()).unwrap_or_else(sys::system_drive)
}
/// Fixed facts. Takes some milliseconds. Call it again when the network changes.
pub fn facts() -> PcFacts {
    let bios = smbios::read();
    let gpu = sys::main_gpu();
    let net = sys::main_net();
    let drive = space_drive();
    PcFacts {
        cpu_name: sys::cpu_name(),
        cores: sys::cores(),
        threads: sys::threads(),
        // While Hyper-V runs the processor hides its own number; then the firmware's one counts.
        cpu_max_mhz: sys::cpuid_max_mhz().or(bios.cpu_max_mhz),
        ram_mib: sys::ram().map_or(0, |r| r.total / MIB),
        ram_mts: bios.ram_mts,
        vram_mib: gpu.as_ref().map(|g| g.vram / MIB),
        gpu_name: gpu.map(|g| g.name),
        disk_total_mb: sys::disk_space(&drive).map_or(0, |d| d.total / MB),
        disk_kind: sys::disk_kind(&drive),
        net_link_mbit: net.as_ref().and_then(|n| n.link_mbit),
        net_kind: net.map(|n| n.kind.to_string()),
        is_laptop: bios.laptop.unwrap_or_else(|| sys::battery().pct.is_some()),
    }
}

/// Reads the live numbers. Rates are the average since the read before.
pub struct Meter {
    q: Option<Query>,
    utility: Option<Counter>, clock: Option<Counter>, perf: Option<Counter>, freq: Option<Counter>,
    gpu: Option<Counter>, vram: Option<Counter>, energy: Option<Counter>,
    read: Option<Counter>, write: Option<Counter>,
    gpu_id: Option<sys::Gpu>, nv: Option<nvml::Nvml>,
    drive: PathBuf, there: bool, cpu: Option<sys::CpuTimes>, net: Option<(Instant, sys::NetTotals)>,
}
impl Default for Meter { fn default() -> Self { Self::new() } }
impl Meter {
    /// Takes the first sample, so the first `read` about one second later has real rates.
    pub fn new() -> Self {
        let q = Query::open();
        let add = |path: &str| q.as_ref().and_then(|q| q.add(path));
        let drive = space_drive();
        let there = sys::disk_space(&drive).is_some();
        let disk = drive.to_string_lossy().trim_end_matches('\\').to_string();
        let gpu_id = sys::main_gpu();
        let nv = gpu_id.as_ref().filter(|g| g.nvidia).and_then(|g| nvml::Nvml::open(&g.name));
        // Task Manager: newer Windows 11 shows busy time, older Windows shows "Processor Utility".
        let old_view = sys::windows_build() < 26_100;
        let m = Self {
            utility: if old_view { add(r"\Processor Information(_Total)\% Processor Utility") } else { None },
            clock: add(r"\Processor Information(_Total)\Actual Frequency"),
            // Only for older Windows without the counter above. Too low while Windows limits the clock.
            perf: add(r"\Processor Information(_Total)\% Processor Performance"),
            freq: add(r"\Processor Information(_Total)\Processor Frequency"),
            gpu: gpu_id.as_ref().and_then(|_| add(r"\GPU Engine(*)\Utilization Percentage")),
            vram: gpu_id.as_ref().and_then(|_| add(r"\GPU Adapter Memory(*)\Dedicated Usage")),
            energy: add(r"\Energy Meter(*)\Power"),
            read: add(&format!(r"\LogicalDisk({disk})\Disk Read Bytes/sec")),
            write: add(&format!(r"\LogicalDisk({disk})\Disk Write Bytes/sec")),
            gpu_id, nv, drive, there, cpu: sys::cpu_times(), net: sys::net_totals().map(|n| (Instant::now(), n)), q,
        };
        if let Some(q) = &m.q { q.collect(); }
        m
    }

    /// Call it about once a second. `cpu_shared_pct`, `ram_shared_mib` and `delay_ms` are filled by the daemon.
    pub fn read(&mut self) -> PcMetrics {
        // The Ubuntu got its place on another disk, or that disk came back: count that one.
        let (drive, there) = (space_drive(), sys::disk_space(&self.drive).is_some());
        if drive != self.drive || there && !self.there {
            let new = Self::new();
            let old = std::mem::replace(self, new);
            (self.cpu, self.net) = (old.cpu.or(self.cpu), old.net.or(self.net.take()));
        }
        self.there = there;
        if let Some(q) = &self.q { q.collect(); }
        let one = |c: &Option<Counter>| match (&self.q, c) { (Some(q), Some(c)) => q.value(c), _ => None };
        let many = |c: &Option<Counter>| match (&self.q, c) { (Some(q), Some(c)) => q.values(c), _ => vec![] };

        let times = sys::cpu_times();
        let busy = match (self.cpu, times) { (Some(a), Some(b)) => b.busy_pct_since(&a), _ => None };
        if times.is_some() { self.cpu = times; }
        let cpu_pct = one(&self.utility).map(|v| v as f32).or(busy).unwrap_or(0.0).clamp(0.0, 100.0);

        let (net_down_mbit, net_up_mbit) = match sys::net_totals() {
            Some(now) => {
                let at = Instant::now();
                let r = self.net.as_ref().map_or((0.0, 0.0), |(t, old)| now.mbit_since(old, at.duration_since(*t).as_secs_f32()));
                self.net = Some((at, now));
                r
            }
            None => (0.0, 0.0),
        };
        let luid = self.gpu_id.as_ref().map(|g| g.luid.as_str());
        let bat = sys::battery();
        let ram = sys::ram();
        PcMetrics {
            at: std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs()),
            cpu_pct,
            cpu_shared_pct: 0.0,
            cpu_mhz: one(&self.clock).or_else(|| one(&self.perf).zip(one(&self.freq)).map(|(p, f)| p * f / 100.0)).map(|m| m.round() as u32).filter(|m| *m > 0),
            // Windows has no processor temperature for normal users; its "thermal zones" are other places in the case.
            cpu_c: None,
            ram_used_mib: ram.map_or(0, |r| (r.total - r.free.min(r.total)) / MIB),
            ram_shared_mib: 0,
            gpu_pct: luid.and_then(|l| gpu_pct(&many(&self.gpu), l)),
            vram_used_mib: luid.and_then(|l| {
                let v: Vec<f64> = many(&self.vram).into_iter().filter(|(n, _)| n.contains(l)).map(|(_, v)| v).collect();
                (!v.is_empty()).then(|| (v.iter().sum::<f64>() / MIB as f64) as u64)
            }),
            // Asking the NVIDIA driver keeps the card awake: do not do it on battery.
            gpu_c: if bat.on_battery { None } else { self.nv.as_ref().and_then(|n| n.temperature()) },
            disk_free_mb: free_mb(&self.drive),
            disk_read_mbs: (one(&self.read).unwrap_or(0.0) / MB as f64) as f32,
            disk_write_mbs: (one(&self.write).unwrap_or(0.0) / MB as f64) as f32,
            net_down_mbit, net_up_mbit,
            delay_ms: None,
            power_w: package_watts(&many(&self.energy)),
            battery_pct: bat.pct,
            on_battery: bat.on_battery,
        }
    }
}

/// Like Task Manager: add all programs per engine, then take the busiest engine.
/// Names look like `pid_12_luid_0x00000000_0x0000abcd_phys_0_eng_3_engtype_3d`.
fn gpu_pct(items: &[(String, f64)], luid: &str) -> Option<f32> {
    let mut engines = std::collections::HashMap::<&str, f64>::new();
    for (name, v) in items {
        let Some(at) = name.find("luid_") else { continue };
        let engine = &name[at..];
        if engine.starts_with(luid) { *engines.entry(engine).or_default() += v; }
    }
    engines.into_values().reduce(f64::max).map(|v| v.clamp(0.0, 100.0) as f32)
}
/// Windows' energy meter gives milliwatts. `_pkg` = the whole processor chip, one per socket.
fn package_watts(items: &[(String, f64)]) -> Option<f32> {
    let v: Vec<f64> = items.iter().filter(|(n, _)| n.ends_with("_pkg")).map(|(_, v)| *v).collect();
    let w = v.iter().sum::<f64>() / 1000.0;
    (!v.is_empty() && w > 0.0).then_some(w as f32)
}

/// Free space for this user on the drive of `path` (which may not exist yet), in MB (10^6 bytes).
pub fn free_mb(path: &Path) -> u64 {
    path.ancestors().find_map(sys::disk_space).map_or(0, |d| d.free / MB)
}
/// Seconds since the owner last used keyboard, mouse or touch.
pub fn idle_secs() -> u64 { sys::idle_ms() / 1000 }
/// Windows has finished an update that waits for a restart.
pub fn restart_planned() -> bool {
    [r"SOFTWARE\Microsoft\Windows\CurrentVersion\WindowsUpdate\Auto Update\RebootRequired",
     r"SOFTWARE\Microsoft\Windows\CurrentVersion\Component Based Servicing\RebootPending"].iter().any(|k| sys::reg_key_exists(k))
}
/// Version of the WSL app (not the old one inside Windows), for example "2.6.1.0".
pub fn wsl_version() -> Option<String> {
    sys::reg_string(r"SOFTWARE\Microsoft\Windows\CurrentVersion\Lxss\MSI", "Version")
}
/// The disks the user can choose from: built-in ones and the one with our own data. Most room first.
fn disks(home: &Path) -> Vec<DiskChoice> {
    let here = disk_of(home);
    let mut v: Vec<_> = sys::drives().into_iter().filter_map(|d| {
        let letter = disk_of(&d)?;
        let is_here = here.as_ref() == Some(&letter);
        let name = sys::built_in(&d).or_else(|| is_here.then(String::new))?;
        let s = sys::disk_space(&d)?;
        Some(DiskChoice { letter, name, total_mb: s.total / MB, free_mb: s.free / MB, here: is_here })
    }).collect();
    v.sort_by_key(|d| std::cmp::Reverse(d.free_mb));
    v
}
/// Can this PC hold our Ubuntu? `ready` = everything needed is there, so InstallSpace can start now.
pub fn check_pc() -> SetupCheck {
    let home = std::env::var_os("LOCALAPPDATA").map_or_else(sys::system_drive, PathBuf::from);
    let wsl = wsl_version().and_then(|v| v.split('.').next()?.parse::<u32>().ok()).is_some_and(|v| v >= 2);
    let (windows_ok, virtualization, disk_free_mb) = (sys::windows_build() >= 19_041, sys::virtualization(), free_mb(&space_dir().unwrap_or_else(|| home.clone())));
    let disks = disks(&home);
    let room = disk_free_mb.max(disks.first().map_or(0, |d| d.free_mb));
    SetupCheck { windows_ok, wsl, virtualization, disk_free_mb, ready: windows_ok && wsl && virtualization && room >= SETUP_DISK_MB, disks }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)] // a failing test may panic
mod tests {
    use super::*;
    fn n(v: &[(&str, f64)]) -> Vec<(String, f64)> { v.iter().map(|(a, b)| (a.to_string(), *b)).collect() }

    #[test]
    fn gpu_takes_busiest_engine_of_our_card() {
        let v = n(&[("pid_1_luid_0x0_0xa_phys_0_eng_0_engtype_3d", 20.0), ("pid_2_luid_0x0_0xa_phys_0_eng_0_engtype_3d", 15.0),
            ("pid_1_luid_0x0_0xa_phys_0_eng_1_engtype_copy", 30.0), ("pid_1_luid_0x0_0xb_phys_0_eng_0_engtype_3d", 90.0)]);
        assert_eq!(gpu_pct(&v, "luid_0x0_0xa_"), Some(35.0));
        assert_eq!(gpu_pct(&v, "luid_0x0_0xc_"), None);
    }
    #[test]
    fn the_disk_of_the_app_is_a_choice() {
        let v = check_pc().disks;
        assert_eq!(v.iter().filter(|d| d.here).count(), 1, "{v:?}");
        assert!(v.iter().all(|d| d.letter.len() == 2 && d.free_mb <= d.total_mb) && v.is_sorted_by_key(|d| std::cmp::Reverse(d.free_mb)), "{v:?}");
        eprintln!("{v:?}, built in: {:?}", sys::built_in(&space_drive()));
    }
    #[test]
    fn watts_only_from_the_package() {
        assert_eq!(package_watts(&n(&[("rapl_package0_pkg", 13_000.0), ("rapl_package0_pp0", 7_000.0), ("_total", 0.0)])), Some(13.0));
        assert_eq!(package_watts(&[]), None);
    }
}
