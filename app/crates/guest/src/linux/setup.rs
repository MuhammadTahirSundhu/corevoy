//! Prepares the place for spaces (our Ubuntu in Windows, or a Linux PC): packages, the shared base system, rules. Can be run again at any time;
//! finished steps are skipped. Prints `P <percent> <text>` lines for the window.
use super::sys::*;
use ps_core::types::*;
use ps_guest::proto::{OLDEST_SETUP, SETUP_VERSION};
use serde_json::{json, Value};
use std::{fs, os::unix::fs::PermissionsExt, path::Path};

const CONTAINERFILE: &str = include_str!("../../assets/Containerfile");
const TOOL: &str = include_str!("../../assets/ps-tool");
const WITH_DB: &str = include_str!("../../assets/with-db");
const PACKAGES: &[&str] = &["podman", "uidmap", "nftables", "passt", "crun", "catatonit", "netavark", "golang-github-containers-common", "ca-certificates", "e2fsprogs", "util-linux", "iproute2"];
/// Services that a machine for closed boxes does not need. Security updates stay on.
const OFF: &[&str] = &["podman.socket", "podman.service", "podman-restart.service", "podman-auto-update.timer", "podman-auto-update.service", "podman-clean-transient.service", "snapd.socket", "snapd.service", "snapd.seeded.service",
    "snapd.apparmor.service", "snapd.autoimport.service", "snapd.core-fixup.service", "snapd.snap-repair.timer", "landscape-client.service", "wsl-pro.service", "apport.service", "apport-autoreport.path", "apport-forward.socket",
    "motd-news.timer", "ua-timer.timer", "ubuntu-advantage.service", "cloud-init-hotplugd.socket", "man-db.timer", "e2scrub_all.timer", "fstrim.timer"];

pub fn version() -> u32 { fs::read_to_string(SETUP).ok().and_then(|s| s.trim().parse().ok()).unwrap_or(0) }
fn say(pct: u8, text: &str) { println!("P {pct} {text}"); }

pub async fn run() -> Result<()> {
    if !rustix::process::geteuid().is_root() { return Err(PsError::NotAllowed("Only root can run this.".into())); }
    use super::sys::run;
    dir(OPT, 0o755)?;
    let Some(_one) = lock(&Path::new(OPT).join("setup.lock"), false)? else { return Err(PsError::NotReady("The setup is running already.".into())) };
    if version() == SETUP_VERSION && Path::new(BASE).join("usr/local/bin/node").exists() { say(100, "Ready"); return Ok(()); }
    // One that still works stays in use until the new one is complete.
    if version() < OLDEST_SETUP { let _ = fs::remove_file(SETUP); }

    // On a Linux PC everything outside of our folders belongs to the owner and stays as it is.
    let ours = !super::host::is_host();
    if ours { say(5, "Switching off services that are not needed"); }
    for u in OFF.iter().filter(|_| ours) { let _ = run("/usr/bin/systemctl", &["mask", "--now", u], None, 60).await; }
    say(8, "Installing programs from Ubuntu");
    let apt = |a: &[&str]| { let mut v = vec!["-o", "DPkg::Lock::Timeout=300", "-o", "Acquire::Retries=3", "-y", "-q"]; v.extend(a); v.into_iter().map(String::from).collect::<Vec<_>>() };
    run("/usr/bin/apt-get", &apt(&["update"]), None, 900).await?;
    let mut i = apt(&["install", "--no-install-recommends", "--no-upgrade"]);
    i.extend(PACKAGES.iter().map(ToString::to_string));
    run("/usr/bin/apt-get", &i, None, 1800).await?;
    // The package brought these; they were masked before, make sure nothing listens.
    for u in OFF[..6].iter().filter(|_| ours) { let _ = run("/usr/bin/systemctl", &["mask", "--now", u], None, 60).await; }
    // Only root needs these; a space never sees them anyway.
    for f in ["/etc/wsl.conf", "/etc/cloud/cloud-init.disabled"].iter().filter(|_| ours) { let _ = fs::set_permissions(f, fs::Permissions::from_mode(0o644)); }

    say(30, "Making the rules for programs in a space");
    save(Path::new(SECCOMP), &serde_json::to_vec(&seccomp(&fs::read("/usr/share/containers/seccomp.json").map_err(int)?)?).map_err(int)?)?;
    // Podman reads it as the user of the space.
    fs::set_permissions(SECCOMP, fs::Permissions::from_mode(0o644)).map_err(int)?;

    let tag = &blake3::hash(format!("{CONTAINERFILE}{TOOL}{WITH_DB}{SETUP_VERSION}").as_bytes()).to_hex()[..12];
    let base = Path::new(OPT).join("base");
    dir(&base, 0o755)?;
    if !base.join(tag).is_dir() {
        say(35, "Building the shared base system. This takes some minutes");
        build(&base, tag).await?;
    }
    say(92, "Finishing");
    let link = base.join("current.new");
    let _ = fs::remove_file(&link);
    std::os::unix::fs::symlink(tag, &link).map_err(int)?;
    fs::rename(&link, BASE).map_err(int)?;
    tidy().await;
    if ours { let _ = run("/usr/bin/apt-get", &["clean"], None, 60).await; }
    save(Path::new(SETUP), SETUP_VERSION.to_string().as_bytes())?;
    say(100, "Ready");
    Ok(())
}

/// Deletes older base systems. Spaces that still stand on one are closed first (the next job opens
/// them again on the new one); while a job runs, nothing is touched and a later start does it.
pub async fn tidy() {
    use super::sys::run;
    let base = Path::new(OPT).join("base");
    let Ok(now) = fs::read_link(BASE) else { return };
    let old: Vec<_> = fs::read_dir(&base).into_iter().flatten().flatten().filter(|e| e.file_name() != "current" && e.file_name() != now.as_os_str()).collect();
    if old.is_empty() { return; }
    match run("/usr/bin/systemctl", &["list-units", "--plain", "--no-legend", "--state=active,activating,deactivating", "corevoy-job-*"], None, 20).await { Ok(s) if s.trim().is_empty() => {} _ => return }
    if run("/usr/bin/systemctl", &["stop", "corevoy-box-*"], None, 60).await.is_err() { return; }
    for e in old { let _ = fs::remove_dir_all(e.path()); }
}

const WORK: &str = "/var/lib/corevoy-build";
/// Removes the place where the base is built. A setup that was cut off leaves programs and mounts in it.
pub async fn clear_build() {
    if !Path::new(WORK).exists() { return; }
    let _ = super::sys::run("/usr/bin/pkill", &["-9", "-f", "/var/lib/corevoy-build/"], None, 10).await;
    // Programs of the build itself: their names say nothing, but their root folder is in there.
    for d in fs::read_dir("/proc").into_iter().flatten().flatten() {
        let Some(id) = d.file_name().to_str().and_then(|n| n.parse::<i32>().ok()).and_then(rustix::process::Pid::from_raw) else { continue };
        if ["root", "cwd"].iter().any(|l| fs::read_link(d.path().join(l)).is_ok_and(|p| p.starts_with(WORK))) { let _ = rustix::process::kill_process(id, rustix::process::Signal::KILL); }
    }
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    // The last mount goes first.
    for l in fs::read_to_string("/proc/mounts").unwrap_or_default().lines().rev() {
        if let Some(p) = l.split(' ').nth(1).filter(|p| p.starts_with("/var/lib/corevoy-build/")) { let _ = super::sys::run("/usr/bin/umount", &["-l", p], None, 20).await; }
    }
    for left in (0..10).rev() {
        match fs::remove_dir_all(WORK) {
            Err(e) if left == 0 => eprintln!("{WORK}: {e}"),
            Err(_) => tokio::time::sleep(std::time::Duration::from_millis(300)).await,
            Ok(()) => break,
        }
    }
}
async fn build(base: &Path, tag: &str) -> Result<()> {
    clear_build().await;
    let r = build_in(base, tag).await;
    clear_build().await;
    r
}
async fn build_in(base: &Path, tag: &str) -> Result<()> {
    use super::sys::run;
    let work = Path::new(WORK);
    dir(work, 0o700)?;
    dir(work.join("ctx"), 0o700)?;
    fs::write(work.join("ctx/Containerfile"), CONTAINERFILE).and_then(|()| fs::write(work.join("ctx/ps-tool"), TOOL)).and_then(|()| fs::write(work.join("ctx/with-db"), WITH_DB)).map_err(int)?;
    let store = ["--root", "/var/lib/corevoy-build/root", "--runroot", "/var/lib/corevoy-build/rr", "--events-backend", "none"];
    // Host network: no bridge and no firewall rules in the network that the owner's Ubuntu shares.
    run("/usr/bin/podman", &[&store[..], &["build", "--network", "host", "--isolation", "chroot", "--no-cache", "-q", "-t", "corevoy-base", "/var/lib/corevoy-build/ctx"]].concat(), None, 3600).await?;
    say(80, "Unpacking the shared base system");
    let id = run("/usr/bin/podman", &[&store[..], &["create", "--network", "none", "corevoy-base"]].concat(), None, 120).await?;
    let new = base.join(format!("{tag}.new"));
    let _ = fs::remove_dir_all(&new);
    dir(&new, 0o755)?;
    let tar = work.join("base.tar").display().to_string();
    run("/usr/bin/podman", &[&store[..], &["export", "-o", &tar, id.trim()]].concat(), None, 900).await?;
    run("/usr/bin/tar", &["-x", "--numeric-owner", "-p", "-C", &new.display().to_string(), "-f", &tar], None, 900).await?;
    // Mount points: the base is read-only when a container starts.
    let e = |e: std::io::Error| int(e);
    let _ = fs::remove_file(new.join("etc/mtab"));
    std::os::unix::fs::symlink("/proc/mounts", new.join("etc/mtab")).map_err(e)?;
    fs::write(new.join("etc/hosts"), "127.0.0.1 localhost space\n::1 localhost ip6-localhost ip6-loopback\n").map_err(e)?;
    fs::write(new.join("etc/hostname"), "space\n").map_err(e)?;
    let _ = fs::remove_file(new.join("etc/resolv.conf"));
    fs::write(new.join("etc/resolv.conf"), "").map_err(e)?;
    for d in ["home/dev", "tmp", "run", "proc", "sys", "dev"] { fs::create_dir_all(new.join(d)).map_err(e)?; }
    let _ = run("/usr/bin/podman", &[&store[..], &["rm", "-f", id.trim()]].concat(), None, 60).await;
    fs::rename(&new, base.join(tag)).map_err(e)
}

/// Podman's own rule list, made stricter. Out: everything for new namespaces and mounts (nested
/// containers), keys, io_uring, and all socket kinds except local, IPv4, IPv6 and route questions.
/// AF_VSOCK matters most: it is a direct line to Windows that no firewall sees.
fn seccomp(default: &[u8]) -> Result<Value> {
    const NO: &[&str] = &["unshare", "setns", "mount", "umount", "umount2", "mount_setattr", "move_mount", "open_tree", "open_tree_attr", "fsopen", "fsconfig", "fsmount", "fspick", "pivot_root", "chroot", "clone", "clone3", "socket", "socketcall",
        "keyctl", "add_key", "request_key", "io_uring_setup", "io_uring_enter", "io_uring_register", "bpf", "perf_event_open", "userfaultfd", "name_to_handle_at", "open_by_handle_at", "reboot", "syslog", "quotactl", "quotactl_fd",
        "fanotify_init", "fanotify_mark", "acct", "swapon", "swapoff", "kexec_load", "kexec_file_load", "init_module", "finit_module", "delete_module", "modify_ldt", "vhangup", "ioperm", "iopl", "lookup_dcookie", "statmount", "listmount"];
    /// All CLONE_NEW* flags.
    const NEW_NS: u64 = 0x7E02_0000;
    let mut p: Value = serde_json::from_slice(default).map_err(int)?;
    if p["defaultAction"] != "SCMP_ACT_ERRNO" { return Err(int("Podman's rule list looks different than expected.")); }
    let list = p["syscalls"].as_array_mut().filter(|l| l.len() > 5).ok_or_else(|| int("Podman's rule list is empty."))?;
    for r in list.iter_mut() { if let Some(n) = r["names"].as_array_mut() { n.retain(|n| n.as_str().is_some_and(|n| !NO.contains(&n))); } }
    list.retain(|r| r["names"].as_array().is_some_and(|n| !n.is_empty()));
    let eq = |i: u32, v: u64| json!({ "index": i, "value": v, "valueTwo": 0, "op": "SCMP_CMP_EQ" });
    let no: Vec<&&str> = NO.iter().filter(|n| !["clone", "clone3", "socket"].contains(n)).collect();
    list.push(json!({ "names": no, "action": "SCMP_ACT_ERRNO", "errnoRet": 1, "args": [] }));
    // "Not implemented": the C library then uses `clone`, whose flags can be checked.
    list.push(json!({ "names": ["clone3"], "action": "SCMP_ACT_ERRNO", "errnoRet": 38, "args": [] }));
    list.push(json!({ "names": ["clone"], "action": "SCMP_ACT_ALLOW", "args": [{ "index": 0, "value": NEW_NS, "valueTwo": 0, "op": "SCMP_CMP_MASKED_EQ" }] }));
    for family in [1, 2, 10] { list.push(json!({ "names": ["socket"], "action": "SCMP_ACT_ALLOW", "args": [eq(0, family)] })); }
    list.push(json!({ "names": ["socket"], "action": "SCMP_ACT_ALLOW", "args": [eq(0, 16), eq(2, 0)] }));
    // Only 64-bit programs: the 32-bit way to open sockets cannot be checked.
    p["archMap"] = json!([{ "architecture": "SCMP_ARCH_X86_64", "subArchitectures": [] }]);
    Ok(p)
}
