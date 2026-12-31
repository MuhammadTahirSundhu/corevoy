//! The numbers from Linux: `/proc` and `/sys`, readable for everyone. The Windows twin is `pc_windows.rs`.
use crate::SETUP_DISK_MB;
use ps_core::{api::SetupCheck, types::*};
use std::{collections::BTreeSet, fs, path::{Path, PathBuf}, process::{Child, Command, Stdio}, time::Instant};

const MIB: u64 = 1 << 20;
const MB: u64 = 1_000_000;

fn text(p: impl AsRef<Path>) -> Option<String> { fs::read_to_string(p).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) }
fn number(p: impl AsRef<Path>) -> Option<u64> { text(p)?.parse().ok() }
/// What is in a folder, in a fixed order.
fn list(p: impl AsRef<Path>) -> Vec<PathBuf> {
    let mut v: Vec<_> = fs::read_dir(p).into_iter().flatten().flatten().map(|e| e.path()).collect();
    v.sort();
    v
}
fn name(p: &Path) -> String { p.file_name().unwrap_or_default().to_string_lossy().into_owned() }
fn home() -> PathBuf { ps_core::pc::home().unwrap_or_else(|| "/".into()) }

/// Fixed facts. Takes some milliseconds. Call it again when the network changes.
pub fn facts() -> PcFacts {
    let info = text("/proc/cpuinfo").unwrap_or_default();
    let field = |k: &str| info.lines().filter_map(|l| l.split_once(':')).find(|(n, _)| n.trim() == k).map(|(_, v)| v.trim().to_string());
    let cpus: Vec<_> = list("/sys/devices/system/cpu").into_iter().filter(|p| name(p).strip_prefix("cpu").is_some_and(|n| n.parse::<u32>().is_ok())).collect();
    let cores: BTreeSet<_> = cpus.iter().filter_map(|c| Some((number(c.join("topology/physical_package_id"))?, number(c.join("topology/core_id"))?))).collect();
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get() as u32);
    let gpu = main_gpu();
    let net = main_net();
    let kind = net.as_deref().map(net_kind);
    PcFacts {
        cpu_name: field("model name").unwrap_or_else(|| "Processor".into()),
        cores: (cores.len() as u32).clamp(1, threads),
        threads,
        cpu_max_mhz: cpus.iter().filter_map(|c| number(c.join("cpufreq/cpuinfo_max_freq"))).max().map(|k| (k / 1000) as u32),
        ram_mib: ram().0 / MIB,
        // Only the administrator can read the speed of the RAM.
        ram_mts: None,
        vram_mib: gpu.as_ref().and_then(|g| g.vram_mib),
        gpu_name: gpu.map(|g| g.name),
        disk_total_mb: space(&home()).map_or(0, |(all, _)| all / MB),
        disk_kind: disk_kind(),
        net_link_mbit: net.as_ref().filter(|_| kind == Some("Ethernet")).and_then(|n| number(n.join("speed"))).filter(|s| (1..1_000_000).contains(s)).map(|s| s as u32),
        net_kind: kind.map(String::from),
        // 8 Portable, 9 Laptop, 10 Notebook, 14 Sub Notebook, 30 Tablet, 31 Convertible, 32 Detachable
        is_laptop: number("/sys/class/dmi/id/chassis_type").map_or_else(|| battery().0.is_some(), |c| [8, 9, 10, 14, 30, 31, 32].contains(&c)),
    }
}
/// All bytes and the free ones for this user.
fn space(p: &Path) -> Option<(u64, u64)> {
    let s = rustix::fs::statvfs(p).ok()?;
    Some((s.f_blocks * s.f_frsize, s.f_bavail * s.f_frsize))
}
/// All bytes and the ones that programs can still get.
fn ram() -> (u64, u64) {
    let t = text("/proc/meminfo").unwrap_or_default();
    let get = |k: &str| t.lines().find_map(|l| l.strip_prefix(k)?.trim().trim_end_matches("kB").trim().parse::<u64>().ok()).unwrap_or(0) * 1024;
    (get("MemTotal:"), get("MemAvailable:"))
}
/// Real drives, not partitions, loops or drives made of others.
fn drives() -> Vec<PathBuf> { list("/sys/block").into_iter().filter(|b| b.join("device").exists()).collect() }
/// The drive of the home folder. With encryption or volumes in between: only if there is one drive.
fn disk_kind() -> Option<String> {
    use std::os::unix::fs::MetadataExt;
    let all = drives();
    let dev = fs::metadata(home()).ok()?.dev();
    let real = fs::canonicalize(format!("/sys/dev/block/{}:{}", rustix::fs::major(dev), rustix::fs::minor(dev))).ok();
    let d = all.iter().find(|d| real.as_ref().zip(fs::canonicalize(d).ok()).is_some_and(|(r, d)| r.starts_with(d))).or_else(|| (all.len() == 1).then(|| &all[0]))?;
    Some(if name(d).starts_with("nvme") { "NVMe SSD" } else if number(d.join("queue/rotational"))? == 1 { "HDD" } else { "SSD" }.into())
}
/// The connection that leads to other networks.
fn main_net() -> Option<PathBuf> {
    let t = text("/proc/net/route")?;
    let best = t.lines().skip(1).filter_map(|l| {
        let f: Vec<_> = l.split_whitespace().collect();
        (f.get(1) == Some(&"00000000")).then(|| Some((f.get(6)?.parse::<u32>().ok()?, f[0].to_string())))?
    }).min()?;
    Some(Path::new("/sys/class/net").join(best.1))
}
fn net_kind(n: &Path) -> &'static str {
    if n.join("wireless").exists() || n.join("phy80211").exists() { "Wi-Fi" } else if name(n).starts_with("ww") { "Mobile" } else if number(n.join("type")) == Some(1) { "Ethernet" } else { "Other" }
}
/// Bytes received and sent through real network cards.
fn net_totals() -> (u64, u64) {
    let get = |n: &Path, f: &str| number(n.join("statistics").join(f)).unwrap_or(0);
    list("/sys/class/net").iter().filter(|n| n.join("device").exists()).fold((0, 0), |a, n| (a.0 + get(n, "rx_bytes"), a.1 + get(n, "tx_bytes")))
}
/// Bytes read from and written to the real drives.
fn disk_totals() -> (u64, u64) {
    drives().iter().filter_map(|d| text(d.join("stat"))).fold((0, 0), |a, s| {
        // Always in units of 512 bytes, whatever the drive uses.
        let f: Vec<u64> = s.split_whitespace().map(|n| n.parse().unwrap_or(0)).collect();
        (a.0 + f.get(2).unwrap_or(&0) * 512, a.1 + f.get(6).unwrap_or(&0) * 512)
    })
}
/// Percent, and whether the PC runs on it.
fn battery() -> (Option<u8>, bool) {
    let all = list("/sys/class/power_supply");
    let is = |p: &Path, f: &str, v: &str| text(p.join(f)).as_deref() == Some(v);
    // "Device" = the battery of a mouse or keyboard.
    let own: Vec<_> = all.iter().filter(|p| is(p, "type", "Battery") && !is(p, "scope", "Device")).collect();
    let pct = own.iter().filter_map(|p| number(p.join("capacity"))).collect::<Vec<_>>();
    let pct = (!pct.is_empty()).then(|| (pct.iter().sum::<u64>() / pct.len() as u64).min(100) as u8);
    let plugged = all.iter().any(|p| !is(p, "type", "Battery") && is(p, "online", "1"));
    (pct, pct.is_some() && !plugged && own.iter().any(|p| is(p, "status", "Discharging")))
}
/// The sensor of the processor itself.
fn cpu_sensor() -> Option<PathBuf> {
    list("/sys/class/hwmon").into_iter().find(|h| text(h.join("name")).is_some_and(|n| ["coretemp", "k10temp", "zenpower", "cpu_thermal"].contains(&n.as_str()))).map(|h| h.join("temp1_input")).filter(|p| p.exists())
}

struct Gpu { name: String, vram_mib: Option<u64>, dir: PathBuf }
/// The card with the most memory of its own.
fn main_gpu() -> Option<Gpu> {
    let cards = list("/sys/class/drm").into_iter().filter(|p| name(p).strip_prefix("card").is_some_and(|n| n.parse::<u32>().is_ok())).map(|p| p.join("device"));
    let all = cards.filter_map(|dir| {
        let vendor = text(dir.join("vendor"))?;
        if !["0x8086", "0x1002", "0x10de"].contains(&vendor.as_str()) { return None; }
        let (mut title, mut vram) = (None, number(dir.join("mem_info_vram_total")).map(|v| v / MIB));
        if vendor == "0x10de" { if let Some((n, v)) = nvidia() { (title, vram) = (Some(n), Some(v)); } }
        let title = title.or_else(|| pci_name(&vendor, &text(dir.join("device"))?)).unwrap_or_else(|| match vendor.as_str() { "0x8086" => "Intel graphics", "0x1002" => "AMD graphics", _ => "NVIDIA graphics" }.into());
        Some(Gpu { name: title, vram_mib: vram, dir })
    });
    all.max_by_key(|g| g.vram_mib)
}
/// NVIDIA's own tool, asked once at the start: it is there with the driver.
fn nvidia() -> Option<(String, u64)> {
    let o = Command::new("/usr/bin/nvidia-smi").args(["--query-gpu=name,memory.total", "--format=csv,noheader,nounits"]).stdin(Stdio::null()).stderr(Stdio::null()).output().ok().filter(|o| o.status.success())?;
    let t = String::from_utf8_lossy(&o.stdout).into_owned();
    let (n, m) = t.lines().next()?.rsplit_once(',')?;
    Some((n.trim().into(), m.trim().parse().ok()?))
}
/// The name in the list of PCI devices that most systems have.
fn pci_name(vendor: &str, device: &str) -> Option<String> {
    let t = ["/usr/share/misc/pci.ids", "/usr/share/hwdata/pci.ids"].iter().find_map(|p| fs::read(p).ok())?;
    name_in(&String::from_utf8_lossy(&t), vendor.strip_prefix("0x")?, device.strip_prefix("0x")?)
}
fn name_in(ids: &str, vendor: &str, device: &str) -> Option<String> {
    let mut l = ids.lines().skip_while(|l| !l.starts_with(vendor));
    let maker = l.next()?.split_whitespace().nth(1)?.to_string();
    let n = l.take_while(|l| l.starts_with(['\t', '#'])).find_map(|l| l.strip_prefix('\t')?.strip_prefix(device))?.trim();
    // "TigerLake-LP GT2 [Iris Xe Graphics]": the name in brackets is the one people know.
    let n = n.rsplit_once('[').and_then(|(_, n)| n.strip_suffix(']')).unwrap_or(n);
    Some(if maker == "Advanced" { format!("AMD {n}") } else { format!("{maker} {n}") })
}

#[derive(Clone, Copy)]
struct Cpu { all: u64, idle: u64 }
fn cpu_times() -> Option<Cpu> { cpu_line(text("/proc/stat")?.lines().next()?) }
fn cpu_line(l: &str) -> Option<Cpu> {
    // user nice system idle iowait irq softirq steal; the guest numbers after them are inside "user".
    let v: Vec<u64> = l.strip_prefix("cpu ")?.split_whitespace().take(8).filter_map(|n| n.parse().ok()).collect();
    (v.len() >= 5).then(|| Cpu { all: v.iter().sum(), idle: v[3] + v[4] })
}

/// Reads the live numbers. Rates are the average since the read before.
pub struct Meter { cpu: Option<Cpu>, last: (Instant, (u64, u64), (u64, u64)), sensor: Option<PathBuf>, gpu: Option<PathBuf> }
impl Default for Meter { fn default() -> Self { Self::new() } }
impl Meter {
    /// Takes the first sample, so the first `read` about one second later has real rates.
    pub fn new() -> Self { Self { cpu: cpu_times(), last: (Instant::now(), disk_totals(), net_totals()), sensor: cpu_sensor(), gpu: main_gpu().map(|g| g.dir) } }
    /// Call it about once a second. `cpu_shared_pct`, `ram_shared_mib` and `delay_ms` are filled by the daemon.
    pub fn read(&mut self) -> PcMetrics {
        let cpu = cpu_times();
        let busy = self.cpu.zip(cpu).map_or(0.0, |(a, b)| {
            let all = b.all.saturating_sub(a.all) as f32;
            if all > 0.0 { 100.0 * (1.0 - b.idle.saturating_sub(a.idle) as f32 / all) } else { 0.0 }
        });
        if cpu.is_some() { self.cpu = cpu; }
        let now = (Instant::now(), disk_totals(), net_totals());
        let secs = now.0.duration_since(self.last.0).as_secs_f32().max(0.001);
        let rate = |a: u64, b: u64, unit: f32| b.saturating_sub(a) as f32 / unit / secs;
        let (d, n) = (self.last.1, self.last.2);
        let (total, free) = ram();
        let (battery_pct, on_battery) = battery();
        let clocks: Vec<u64> = list("/sys/devices/system/cpu").iter().filter_map(|c| number(c.join("cpufreq/scaling_cur_freq"))).collect();
        let gpu = |f: &str| self.gpu.as_ref().and_then(|g| number(g.join(f)));
        let m = PcMetrics {
            at: std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs()),
            cpu_pct: busy.clamp(0.0, 100.0),
            cpu_shared_pct: 0.0,
            cpu_mhz: (!clocks.is_empty()).then(|| (clocks.iter().sum::<u64>() / clocks.len() as u64 / 1000) as u32).filter(|m| *m > 0),
            cpu_c: self.sensor.as_ref().and_then(number).map(|t| t as f32 / 1000.0),
            ram_used_mib: total.saturating_sub(free) / MIB,
            ram_shared_mib: 0,
            // AMD's driver tells these to everyone; the others do not.
            gpu_pct: gpu("gpu_busy_percent").map(|p| p.min(100) as f32),
            vram_used_mib: gpu("mem_info_vram_used").map(|v| v / MIB),
            gpu_c: None,
            disk_free_mb: free_mb(&home()),
            disk_read_mbs: rate(d.0, now.1.0, MB as f32),
            disk_write_mbs: rate(d.1, now.1.1, MB as f32),
            net_down_mbit: rate(n.0, now.2.0, MB as f32 / 8.0),
            net_up_mbit: rate(n.1, now.2.1, MB as f32 / 8.0),
            delay_ms: None,
            power_w: None,
            battery_pct, on_battery,
        };
        self.last = now;
        m
    }
}

/// Free space for this user on the drive of `path` (which may not exist yet), in MB (10^6 bytes).
pub fn free_mb(path: &Path) -> u64 { path.ancestors().find_map(space).map_or(0, |(_, f)| f / MB) }
/// An installed update waits for a restart.
pub fn restart_planned() -> bool { Path::new("/run/reboot-required").exists() }
/// Can this PC hold closed spaces? The fields have the names of Windows: here `wsl` means that
/// systemd runs and control groups are the new kind, which the spaces need.
pub fn check_pc() -> SetupCheck {
    let known = Path::new("/usr/bin/apt-get").exists() && cfg!(target_arch = "x86_64");
    let base = Path::new("/run/systemd/system").is_dir() && Path::new("/sys/fs/cgroup/cgroup.controllers").exists();
    let disk_free_mb = free_mb(Path::new("/var/lib"));
    SetupCheck { windows_ok: known, wsl: base, virtualization: true, disk_free_mb, ready: known && base && disk_free_mb >= SETUP_DISK_MB, disks: vec![] }
}

/// The PC does not go to sleep by itself while this value is alive. Shown by `systemd-inhibit --list`.
/// `cat` waits for us: if our program ends in any way, its input closes and the request is over.
pub struct KeepAwake(Child);
impl KeepAwake {
    pub fn new(why: &str) -> Result<Self> {
        let c = Command::new("/usr/bin/systemd-inhibit").args(["--what=sleep:idle", "--who=Corevoy", &format!("--why={why}"), "--mode=block", "/usr/bin/cat"])
            .stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
        c.map(Self).map_err(|e| PsError::Internal(format!("cannot keep the PC awake: {e}")))
    }
}
impl Drop for KeepAwake {
    fn drop(&mut self) {
        drop(self.0.stdin.take());
        let _ = self.0.wait();
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)] // a failing test may panic
mod tests {
    use super::*;
    #[test]
    fn busy_time_without_the_guest_part() {
        let c = cpu_line("cpu  100 0 50 800 50 0 0 0 90 0").unwrap();
        assert_eq!((c.all, c.idle), (1000, 850));
        assert!(cpu_line("cpu0 1 2 3 4 5").is_none());
    }
    #[test]
    fn names_of_cards() {
        let t = "# list\n1002  Advanced Micro Devices, Inc. [AMD/ATI]\n\t73df  Navi 22 [Radeon RX 6700 XT]\n8086  Intel Corporation\n\t46a8  Alder Lake-UP3 GT2 [Iris Xe Graphics]\n\t\t103c 1  sub\n\t9999  Plain\n8087  Other\n";
        assert_eq!(name_in(t, "8086", "46a8").unwrap(), "Intel Iris Xe Graphics");
        assert_eq!(name_in(t, "8086", "9999").unwrap(), "Intel Plain");
        assert_eq!(name_in(t, "1002", "73df").unwrap(), "AMD Radeon RX 6700 XT");
        assert_eq!(name_in(t, "8086", "73df"), None);
    }
}
