//! Fixed facts and live metrics of this PC. See docs/ARCHITECTURE.md.
//! Everything here works for a normal user. What cannot be measured is `None`, never a guess.
#[cfg(windows)]
mod awake;
#[cfg(windows)]
mod nvml;
#[cfg(windows)]
mod pdh;
#[cfg(windows)]
mod smbios;
#[cfg(windows)]
mod sys;
#[cfg_attr(windows, path = "pc_windows.rs")]
#[cfg_attr(unix, path = "pc_linux.rs")]
mod pc;
pub use pc::*;

/// Free space that the first installation of the closed spaces needs.
pub const SETUP_DISK_MB: u64 = 15_000;

#[cfg(test)]
#[allow(clippy::unwrap_used)] // a failing test may panic
mod tests {
    use super::*;
    #[test]
    fn real_pc_numbers_are_possible() {
        let f = facts();
        assert!(!f.cpu_name.is_empty() && f.cores > 0 && f.threads >= f.cores && f.ram_mib > 1024 && f.disk_total_mb > 10_000, "{f:?}");
        let mut m = Meter::new();
        std::thread::sleep(std::time::Duration::from_millis(1100));
        let r = m.read();
        assert!(r.ram_used_mib > 0 && r.ram_used_mib < f.ram_mib && r.disk_free_mb < f.disk_total_mb && r.disk_free_mb > 0, "{r:?}");
        assert!((0.0..=100.0).contains(&r.cpu_pct) && r.cpu_mhz.is_none_or(|m| (100..10_000).contains(&m)), "{r:?}");
    }
    #[test]
    fn free_space_of_a_folder_that_does_not_exist_yet() {
        assert!(free_mb(&std::env::temp_dir().join("no such folder").join("x")) > 0);
    }
    #[test]
    fn keep_awake_starts_and_ends() { drop(KeepAwake::new("Corevoy test").unwrap()); }
}
