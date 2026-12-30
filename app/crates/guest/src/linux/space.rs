//! One space per user PC: Linux user, disk file, limits, container.
use super::{fw::{self, Firewall}, sys::*};
use ps_core::types::*;
use ps_guest::{check, mux::Mux, proto::{Limits, Req, Use}};
use serde::{Deserialize, Serialize};
use std::{collections::{BTreeMap, BTreeSet, HashMap}, fs, net::IpAddr, path::{Path, PathBuf}, sync::Arc, time::{Duration, Instant}};
use tokio::sync::Mutex;

/// Our user numbers. Far above what Ubuntu, systemd, containers and other tools hand out, because
/// the owner's own Ubuntu shares the kernel and the network with ours. One number per user,
/// then 65,536 more for each one's container.
pub const UID0: u32 = 1_900_000_000;
const SUB0: u32 = 1_901_000_000;
pub const UID_END: u32 = 2_147_000_000;
const MAX_USERS: u32 = 3000;
const MIB: u64 = 1 << 20;
/// A space without work gives its memory back after this time. It comes back when needed.
const REST: Duration = Duration::from_secs(600);

#[derive(Clone, Debug, Serialize, Deserialize)]
struct User { peer: PeerId, idx: u32, limits: Limits }
type Users = BTreeMap<String, User>;
fn users_file() -> PathBuf { Path::new(VAR).join("users.json") }

#[derive(Clone, Debug)]
pub struct Space { pub short: String, pub idx: u32 }
impl Space {
    pub fn find(short: &str) -> Result<Self> {
        let u: Users = load_json(&users_file())?.unwrap_or_default();
        u.get(short).map(|u| Self { short: short.into(), idx: u.idx }).ok_or_else(|| PsError::NotFound("This user has no space here.".into()))
    }
    pub fn uid(&self) -> u32 { UID0 + self.idx }
    fn sub(&self) -> u32 { SUB0 + self.idx * 65_536 }
    pub fn name(&self) -> String { format!("ps-{}", self.short) }
    fn dir(&self) -> PathBuf { Path::new(VAR).join("spaces").join(&self.short) }
    pub fn mnt(&self) -> PathBuf { self.dir().join("mnt") }
    fn image(&self) -> PathBuf { self.dir().join("disk.img") }
    /// Where podman keeps what it needs while the space runs. On a Linux PC this is the place that
    /// systemd means for programs of this user: the AppArmor rule of pasta (Ubuntu 26.04) allows
    /// no other. The number of the user may be wrong for `leftovers`, so the short name is in it too.
    pub fn run_dir(&self) -> PathBuf {
        let old = self.old_run_dir();
        // A space that was started by 0.1.5 or older keeps its place until it ends.
        if !super::host::is_host() || old.exists() { old } else { self.user_dir().join(&self.short) }
    }
    fn old_run_dir(&self) -> PathBuf { Path::new(RUN).join(&self.short) }
    fn user_dir(&self) -> PathBuf { Path::new("/run/user").join(self.uid().to_string()) }
    /// Deletes what podman kept. Only when nothing of the space runs.
    fn clear_run(&self) -> Result<()> {
        gone(&self.old_run_dir())?;
        gone(&self.user_dir().join(&self.short))?;
        // Goes only when it is empty.
        let _ = fs::remove_dir(self.user_dir());
        Ok(())
    }
    pub fn jobs(&self) -> PathBuf { Path::new(VAR).join("jobs").join(&self.short) }
    pub fn slice(&self) -> String { format!("corevoy-{}.slice", self.short) }
    pub fn cgroup(&self) -> PathBuf { Path::new("/sys/fs/cgroup/corevoy.slice").join(self.slice()) }
    pub fn box_unit(&self) -> String { format!("corevoy-box-{}.service", self.short) }
    /// Podman with everything it keeps on a temporary file system: nothing old after a restart.
    pub fn podman(&self) -> Vec<String> {
        let r = self.run_dir();
        let r = r.display();
        ["--root", &format!("{r}/root"), "--runroot", &format!("{r}/rr"), "--tmpdir", &format!("{r}/tmp"), "--storage-driver", "vfs", "--cgroup-manager", "cgroupfs", "--events-backend", "none", "--log-level", "error"].map(String::from).to_vec()
    }
    /// The first program inside the container, seen from outside.
    pub fn init(&self) -> Result<i32> {
        let ours = fs::read_link("/proc/self/ns/pid").map_err(int)?;
        let list = fs::read_to_string(self.cgroup().join(self.box_unit()).join("cgroup.procs")).unwrap_or_default();
        list.lines().filter_map(|l| l.parse::<i32>().ok()).find(|p| fs::read_link(format!("/proc/{p}/ns/pid")).is_ok_and(|n| n != ours))
            .ok_or_else(|| PsError::NotReady("The space is not running.".into()))
    }
    fn mounted(&self) -> bool {
        use std::os::unix::fs::MetadataExt;
        let d = |p: &Path| fs::metadata(p).map(|m| m.dev()).ok();
        d(&self.mnt()).is_some() && d(&self.mnt()) != d(&self.dir())
    }
}

/// `a.b` numbers of a control group file such as cpu.stat.
pub fn stat(p: &Path, key: &str) -> u64 { fs::read_to_string(p).unwrap_or_default().lines().find_map(|l| l.strip_prefix(key)?.trim().parse().ok()).unwrap_or(0) }
fn number(p: &Path) -> u64 { fs::read_to_string(p).ok().and_then(|s| s.trim().parse().ok()).unwrap_or(0) }
/// RAM that cannot be given back by simply forgetting cached files.
fn ram_used(cg: &Path) -> u64 {
    let s = cg.join("memory.stat");
    number(&cg.join("memory.current")).saturating_sub(stat(&s, "inactive_file ") + stat(&s, "active_file "))
}
/// A smaller limit must never end a running job: then the limit is what is used now, plus a little.
fn ram_limit(cg: &Path, want: u64) -> u64 {
    let used = ram_used(cg);
    if used + 32 * MIB > want { used + 64 * MIB } else { want }
}

/// What was said when a space did not start the last time: from the last error of podman on, or
/// all of it (pasta writes without "Error"), without the lines of systemd.
fn why(log: &str) -> Option<String> {
    let log = &log[log.rfind("Starting corevoy-box-").unwrap_or(0)..];
    let last = &log[log.rfind("Error: ").map_or(0, |i| i + 7)..];
    let text: Vec<&str> = last.lines().map(str::trim).filter(|l| !l.is_empty() && !l.contains(".service: ") && !l.contains(".service - ") && !["Starting ", "Failed to start "].iter().any(|x| l.starts_with(x))).collect();
    let text: String = text.join(" ").chars().take(500).collect();
    (!text.is_empty()).then_some(text)
}
fn gone(d: &Path) -> Result<()> { match fs::remove_dir_all(d) { Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(int(e)), _ => Ok(()) } }
/// The jobs of a space that run now.
fn busy(s: &Space) -> Vec<JobId> { super::jobs::all(s).into_iter().filter(|j| j.state().map_or(true, |s| !s.ended())).map(|j| j.id).collect() }

struct Worker { mux: Mux, used: std::sync::Mutex<Instant>, _child: tokio::process::Child }
pub struct Spaces {
    users: Mutex<Users>, fw: Mutex<Firewall>, block: Mutex<BTreeSet<IpAddr>>,
    one: std::sync::Mutex<HashMap<String, Arc<Mutex<()>>>>,
    workers: Mutex<HashMap<String, Arc<Worker>>>,
    /// When a space was last asked for.
    used: std::sync::Mutex<HashMap<String, Instant>>,
}

impl Spaces {
    pub async fn open() -> Result<Arc<Self>> {
        for (d, m) in [(VAR.to_string(), 0o711), (format!("{VAR}/spaces"), 0o711), (format!("{VAR}/jobs"), 0o700), (RUN.into(), 0o711), (PRIVATE.into(), 0o700)] { dir(d, m)?; }
        let s = Arc::new(Self { users: Mutex::new(load_json(&users_file())?.unwrap_or_default()), fw: Mutex::default(), block: Mutex::new(fw::load_block()), one: Default::default(), workers: Default::default(), used: Default::default() });
        s.leftovers().await;
        super::setup::tidy().await;
        s.walls().await?;
        Ok(s)
    }
    /// Parts of spaces that are not in our list: a deletion or a setup was cut off.
    async fn leftovers(&self) {
        let known: BTreeSet<String> = self.users.lock().await.keys().cloned().collect();
        let ours = |n: &str| n.len() == 12 && n.bytes().all(|b| b.is_ascii_hexdigit()) && !known.contains(n);
        let mut old: BTreeSet<String> = [format!("{VAR}/spaces"), format!("{VAR}/jobs"), RUN.into()].iter().flat_map(|d| fs::read_dir(d).into_iter().flatten().flatten())
            .filter_map(|e| e.file_name().into_string().ok()).filter(|n| ours(n)).collect();
        old.extend(fs::read_to_string("/etc/passwd").unwrap_or_default().lines().filter(|l| l.contains(":Corevoy space:")).filter_map(|l| l.split(':').next()?.strip_prefix("ps-")).filter(|n| ours(n)).map(String::from));
        let users = fs::read_to_string("/etc/passwd").unwrap_or_default();
        for short in old {
            // Without a user the number is not known any more, and then nothing here needs it.
            let uid = users.lines().find_map(|l| l.strip_prefix(&format!("ps-{short}:x:"))?.split(':').next()?.parse::<u32>().ok());
            let s = Space { short, idx: uid.and_then(|u| u.checked_sub(UID0)).unwrap_or(0) };
            if let Err(e) = self.erase(&s).await { eprintln!("the rest of an old space could not be deleted: {e}"); }
        }
    }
    pub async fn block(&self, ips: Vec<IpAddr>) -> Result<()> {
        let ips: BTreeSet<IpAddr> = ips.into_iter().take(64).collect();
        { let mut b = self.block.lock().await; if ips.is_subset(&b) { return Ok(()); } b.extend(ips); fw::save_block(&b)?; }
        self.walls().await
    }
    /// Checks the firewall and repairs it.
    pub async fn walls(&self) -> Result<()> {
        let no_net = self.users.lock().await.values().filter(|u| !u.limits.internet).flat_map(|u| [UID0 + u.idx]).collect();
        let block = self.block.lock().await.clone();
        self.fw.lock().await.apply(&block, &no_net).await
    }
    fn one(&self, short: &str) -> Arc<Mutex<()>> { self.one.lock().unwrap_or_else(std::sync::PoisonError::into_inner).entry(short.into()).or_default().clone() }

    pub async fn get(&self, p: &PeerId) -> Result<Space> {
        let short = check::short(p)?;
        let u = self.users.lock().await;
        match u.get(&short) { Some(u) if u.peer == *p => Ok(Space { short, idx: u.idx }), _ => Err(PsError::NotFound("This user has no space here.".into())) }
    }
    /// The entry in our list. The Linux user comes from it.
    async fn note(&self, p: &PeerId, limits: Limits, make: bool) -> Result<Space> {
        let short = check::short(p)?;
        let mut all = self.users.lock().await;
        if let Some(u) = all.get(&short) { if u.peer != *p { return Err(int("Two PCs have the same short name.")); } }
        let idx = match all.get(&short) {
            Some(u) => u.idx,
            None if !make => return Err(PsError::NotFound("This user has no space here.".into())),
            None => (0..MAX_USERS).find(|i| all.values().all(|u| u.idx != *i)).ok_or_else(|| PsError::NoRoom("There are too many spaces on this PC.".into()))?,
        };
        if all.get(&short).is_none_or(|u| u.limits != limits) {
            all.insert(short.clone(), User { peer: p.clone(), idx, limits });
            save_json(&users_file(), &*all)?;
        }
        Ok(Space { short, idx })
    }

    pub async fn ensure(&self, p: &PeerId, limits: Limits) -> Result<()> {
        let short = check::short(p)?;
        let one = self.one(&short);
        let _g = one.lock().await;
        self.touch(&short);
        let s = self.note(p, limits, true).await?;
        self.up(&s, &limits).await
    }
    /// After a restart of our Ubuntu: brings a known space back with its last limits.
    pub async fn ready(&self, p: &PeerId) -> Result<Space> {
        let s = self.get(p).await?;
        let one = self.one(&s.short);
        let _g = one.lock().await;
        self.touch(&s.short);
        if !s.mounted() || s.init().is_err() {
            let limits = self.users.lock().await.get(&s.short).map(|u| u.limits).ok_or_else(|| PsError::NotFound("This user has no space here.".into()))?;
            self.up(&s, &limits).await?;
        }
        Ok(s)
    }
    async fn up(&self, s: &Space, limits: &Limits) -> Result<()> {
        self.linux_user(s).await?;
        self.disk(s, limits.power.disk_mib).await?;
        self.slice(s, limits).await?;
        self.walls().await?;
        self.container(s).await
    }
    async fn linux_user(&self, s: &Space) -> Result<()> {
        let (name, uid) = (s.name(), s.uid().to_string());
        let line = format!("{name}:x:{uid}:{uid}:");
        if !fs::read_to_string("/etc/passwd").map_err(int)?.lines().any(|l| l.starts_with(&line)) {
            run("/usr/sbin/groupadd", &["-f", "-g", &uid, &name], None, 20).await?;
            run("/usr/sbin/useradd", &["-l", "-u", &uid, "-g", &uid, "-M", "-N", "-d", "/nonexistent", "-s", "/usr/sbin/nologin", "-c", "Corevoy space", &name], None, 20).await?;
        }
        let want = format!("{name}:{}:65536", s.sub());
        for (f, add) in [("/etc/subuid", "--add-subuids"), ("/etc/subgid", "--add-subgids")] {
            if !fs::read_to_string(f).unwrap_or_default().lines().any(|l| l == want) { run("/usr/sbin/usermod", &[add, &format!("{}-{}", s.sub(), s.sub() + 65_535), &name], None, 20).await?; }
        }
        Ok(())
    }
    /// The space's own disk: a file with ext4. Grows live; a smaller limit takes free space away.
    async fn disk(&self, s: &Space, mib: u64) -> Result<()> {
        let mib = mib.clamp(256, 4 << 20);
        dir(s.dir(), 0o711)?;
        let (img, mnt) = (s.image(), s.mnt());
        dir(&mnt, 0o711)?;
        let (i, m) = (img.display().to_string(), mnt.display().to_string());
        if !s.mounted() {
            if !img.exists() {
                let t = img.with_extension("new");
                let _ = fs::remove_file(&t);
                fs::File::create_new(&t).and_then(|f| f.set_len(mib * MIB)).map_err(int)?;
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&t, fs::Permissions::from_mode(0o600)).map_err(int)?;
                run("/usr/sbin/mkfs.ext4", &["-q", "-m", "0", "-i", "8192", "-E", "lazy_itable_init=1,lazy_journal_init=1,root_owner=0:0", &t.display().to_string()], None, 60).await?;
                fs::rename(&t, &img).map_err(int)?;
            }
            let opts = "loop,nosuid,nodev,noatime,errors=remount-ro";
            if run("/usr/bin/mount", &["-t", "ext4", "-o", opts, &i, &m], None, 30).await.is_err() {
                // After a hard stop of WSL the file system may need a repair.
                let _ = run("/usr/sbin/e2fsck", &["-p", "-f", &i], None, 300).await;
                run("/usr/bin/mount", &["-t", "ext4", "-o", opts, &i, &m], None, 30).await?;
            }
        }
        if fs::metadata(&img).map_err(int)?.len() < mib * MIB {
            fs::OpenOptions::new().write(true).open(&img).and_then(|f| f.set_len(mib * MIB)).map_err(int)?;
            let l = self.loop_dev(&m).await?;
            run("/usr/sbin/losetup", &["-c", &l], None, 20).await?;
            run("/usr/sbin/resize2fs", &[&l], None, 300).await?;
        }
        // Blocks that no one can take: this makes the disk as small as the limit, live.
        let l = self.loop_dev(&m).await?;
        let st = rustix::fs::statvfs(&mnt).map_err(int)?;
        let all = fs::metadata(&img).map_err(int)?.len() / st.f_frsize;
        let keep = all.saturating_sub(mib * MIB / st.f_frsize).max(256).min(st.f_blocks.saturating_sub(1));
        let f = Path::new("/sys/fs/ext4").join(l.trim_start_matches("/dev/")).join("reserved_clusters");
        fs::write(&f, keep.to_string()).map_err(|e| int(format!("The disk limit could not be set: {e}")))?;
        for d in ["home", "tmp", "blobs", "state", "trash"] {
            let d = mnt.join(d);
            dir(&d, 0o700)?;
            std::os::unix::fs::chown(&d, Some(s.uid()), Some(s.uid())).map_err(int)?;
        }
        Ok(())
    }
    async fn loop_dev(&self, mnt: &str) -> Result<String> {
        let d = run("/usr/bin/findmnt", &["-n", "-o", "SOURCE", "-M", mnt], None, 10).await?;
        let d = d.trim().to_string();
        if d.strip_prefix("/dev/loop").is_some_and(|n| n.parse::<u32>().is_ok()) { Ok(d) } else { Err(int("The disk of the space is not mounted.")) }
    }
    /// Processor, RAM, processes and network rules. Works while jobs run.
    async fn slice(&self, s: &Space, l: &Limits) -> Result<()> {
        let (cg, p) = (s.cgroup(), &l.power);
        let threads = p.threads.clamp(1, 1024);
        let mut a = vec!["set-property".to_string(), "--runtime".into(), s.slice(),
            format!("CPUWeight={}", u32::from(l.weight.clamp(1, 10)) * 20), format!("IOWeight={}", u32::from(l.weight.clamp(1, 10)) * 20), format!("CPUQuota={}%", threads * 100),
            format!("MemoryMax={}", ram_limit(&cg, p.ram_mib.max(128) * MIB)), "MemorySwapMax=0".into(), format!("TasksMax={}", (256 + 128 * threads).clamp(512, 4096))];
        a.extend(fw::slice_rules(l.internet));
        run("/usr/bin/systemctl", &a, None, 20).await.map(|_| ())
    }
    pub async fn set_limits(&self, p: &PeerId, l: Limits) -> Result<()> {
        let one = self.one(&check::short(p)?);
        let _g = one.lock().await;
        let s = self.note(p, l, false).await?;
        // Walls first: internet must be off before we say so.
        self.walls().await?;
        self.slice(&s, &l).await?;
        if s.mounted() { self.disk(&s, l.power.disk_mib).await?; }
        Ok(())
    }
    pub async fn set_total(&self, t: &Power) -> Result<()> {
        let cg = Path::new("/sys/fs/cgroup/corevoy.slice");
        run("/usr/bin/systemctl", &["set-property", "--runtime", "corevoy.slice", "CPUWeight=50", &format!("CPUQuota={}%", t.threads.clamp(1, 1024) * 100),
            &format!("MemoryMax={}", ram_limit(cg, t.ram_mib.max(128) * MIB)), "MemorySwapMax=0"], None, 20).await.map(|_| ())
    }

    async fn container(&self, s: &Space) -> Result<()> {
        if s.init().is_ok() { return Ok(()); }
        let (unit, uid) = (s.box_unit(), s.uid());
        let _ = run("/usr/bin/systemctl", &["stop", &unit], None, 30).await;
        let _ = run("/usr/bin/systemctl", &["reset-failed", &unit], None, 10).await;
        s.clear_run()?;
        let rd = s.run_dir();
        // The folder above stays with root, so that nobody can put a link in the way.
        if rd.starts_with("/run/user") { dir("/run/user", 0o755)?; dir(s.user_dir(), 0o711)?; }
        dir(&rd, 0o700)?;
        std::os::unix::fs::chown(&rd, Some(uid), Some(uid)).map_err(int)?;
        let (rd, mnt) = (rd.display().to_string(), s.mnt().display().to_string());
        let mut a: Vec<String> = ["--quiet".into(), format!("--unit={unit}"), format!("--slice={}", s.slice()), format!("--uid={uid}"), format!("--gid={uid}"), "--remain-after-exit".into(),
            "--property=Type=oneshot".into(), "--property=TimeoutStartSec=60".into(), "--property=TimeoutStopSec=5".into(), "--property=LimitCORE=0".into(), "--property=OOMScoreAdjust=-800".into(), "--property=UMask=0077".into(),
            "--property=StandardOutput=null".into(), format!("--setenv=XDG_RUNTIME_DIR={rd}"), format!("--setenv=HOME={rd}"), "--working-directory=/".into(), "/usr/bin/podman".into()].to_vec();
        a.extend(s.podman());
        a.extend(["run", "--detach", "--name", "box", "--read-only", "--read-only-tmpfs=false", "--cgroups=disabled", "--cgroupns=private", "--userns=keep-id:uid=1000,gid=1000", "--user", "1000:1000",
            "--cap-drop=all", "--security-opt=no-new-privileges", &format!("--security-opt=seccomp={SECCOMP}"), "--network=pasta:-t,none,-u,none,-T,none,-U,none", "--no-hosts", "--hostname", "space",
            "--ipc=private", "--uts=private", "--pid=private", "--tmpfs", "/dev/shm:rw,nosuid,nodev,noexec,size=256m,mode=1777", "--tmpfs", "/run:rw,nosuid,nodev,noexec,size=16m,mode=755", "--mount", &format!("type=bind,src={mnt}/home,dst=/home/dev,nosuid,nodev"),
            "--mount", &format!("type=bind,src={mnt}/tmp,dst=/tmp,nosuid,nodev"), "--ulimit=core=0:0", "--log-driver=none", "--init", "--rootfs", BASE, "sleep", "infinity"].map(String::from));
        if let Err(e) = run("/usr/bin/systemd-run", &a, None, 90).await {
            let log = run("/usr/bin/journalctl", &["-u", &unit, "-n", "40", "-o", "cat", "--no-pager"], None, 10).await.unwrap_or_default();
            return Err(PsError::NotReady(format!("{SPACE_FAULT}: {}", why(&log).unwrap_or_else(|| e.sentence()))));
        }
        s.init().map(|_| ())
    }

    /// The file helper of a space, started when needed.
    pub async fn files(&self, p: &PeerId) -> Result<Mux> {
        let s = self.ready(p).await?;
        let mut all = self.workers.lock().await;
        if let Some(w) = all.get(&s.short).filter(|w| !w.mux.is_dead()) {
            *w.used.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Instant::now();
            return Ok(w.mux.clone());
        }
        let mut child = tokio::process::Command::new("/usr/bin/systemd-run")
            .args(["--quiet", "--scope", "--collect", &format!("--slice={}", s.slice()), "--", SELF, "files", &s.short])
            .env_clear().env("PATH", "/usr/bin:/bin").current_dir("/").stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::inherit()).kill_on_drop(true).spawn().map_err(int)?;
        let (Some(o), Some(i)) = (child.stdout.take(), child.stdin.take()) else { return Err(int("The file helper has no pipes.")) };
        let (mux, _) = Mux::start(o, i);
        all.insert(s.short.clone(), Arc::new(Worker { mux: mux.clone(), used: std::sync::Mutex::new(Instant::now()), _child: child }));
        Ok(mux)
    }
    fn touch(&self, short: &str) { self.used.lock().unwrap_or_else(std::sync::PoisonError::into_inner).insert(short.into(), Instant::now()); }
    /// All jobs that run now.
    pub async fn running(&self) -> Vec<(PeerId, JobId)> {
        let all: Vec<(PeerId, Space)> = self.users.lock().await.iter().map(|(short, u)| (u.peer.clone(), Space { short: short.clone(), idx: u.idx })).collect();
        all.iter().flat_map(|(p, s)| busy(s).into_iter().map(|j| (p.clone(), j))).collect()
    }
    /// Ends file helpers that nobody used for a minute, then whole spaces without work.
    pub async fn rest(&self) {
        self.rest_files().await;
        let all: Vec<Space> = self.users.lock().await.iter().map(|(short, u)| Space { short: short.clone(), idx: u.idx }).collect();
        for s in all {
            let one = self.one(&s.short);
            // Someone is busy with it: then it is not at rest.
            let Ok(_g) = one.try_lock() else { continue };
            let idle = self.used.lock().unwrap_or_else(std::sync::PoisonError::into_inner).entry(s.short.clone()).or_insert_with(Instant::now).elapsed() > REST;
            if !idle || !s.mounted() || self.workers.lock().await.contains_key(&s.short) || !busy(&s).is_empty() { continue; }
            if let Err(e) = self.down(&s).await { eprintln!("a space could not go to rest: {e}"); }
        }
    }
    /// Ends every program of a space and takes its disk off. The files stay.
    async fn down(&self, s: &Space) -> Result<()> {
        let _ = fs::write(s.cgroup().join("cgroup.kill"), "1");
        let _ = run("/usr/bin/systemctl", &["stop", &s.box_unit(), &s.slice()], None, 60).await;
        let m = s.mnt().display().to_string();
        for _ in 0..20 {
            if !s.mounted() { break; }
            if run("/usr/bin/umount", &[&m], None, 30).await.is_err() { tokio::time::sleep(Duration::from_millis(250)).await; }
        }
        if s.mounted() { return Err(int("The disk of the space is still in use.")); }
        s.clear_run()
    }
    async fn erase(&self, s: &Space) -> Result<()> {
        self.down(s).await?;
        gone(&s.dir())?;
        gone(&s.jobs())?;
        let _ = run("/usr/bin/systemctl", &["revert", &s.slice()], None, 20).await;
        // Podman's locks are kept in memory until a restart.
        let _ = fs::remove_file(format!("/dev/shm/libpod_rootless_lock_{}", s.uid()));
        if fs::read_to_string("/etc/passwd").map_err(int)?.lines().any(|l| l.starts_with(&format!("{}:", s.name()))) { run("/usr/sbin/userdel", &[&s.name()], None, 20).await?; }
        Ok(())
    }
    async fn rest_files(&self) {
        self.workers.lock().await.retain(|_, w| {
            let idle = w.used.lock().unwrap_or_else(std::sync::PoisonError::into_inner).elapsed() > Duration::from_secs(60) && w.mux.open_streams() == 0;
            if idle { w.mux.close(); }
            !idle && !w.mux.is_dead()
        });
    }
    async fn end_worker(&self, short: &str) { if let Some(w) = self.workers.lock().await.remove(short) { w.mux.close(); } }

    pub async fn usage(&self) -> Vec<Use> {
        self.users.lock().await.iter().map(|(short, u)| {
            let s = Space { short: short.clone(), idx: u.idx };
            let cg = s.cgroup();
            let disk = if s.mounted() { rustix::fs::statvfs(s.mnt()).map_or(0, |v| (v.f_blocks - v.f_bfree) * v.f_frsize / MIB) } else { fs::metadata(s.image()).map_or(0, |m| { use std::os::unix::fs::MetadataExt; m.blocks() * 512 / MIB }) };
            Use { user: u.peer.clone(), cpu_secs: stat(&cg.join("cpu.stat"), "usage_usec ") as f64 / 1e6, ram_mib: ram_used(&cg) / MIB, disk_mib: disk, tasks: number(&cg.join("pids.current")) as u32 }
        }).collect()
    }
    pub async fn peers(&self) -> Vec<PeerId> { self.users.lock().await.values().map(|u| u.peer.clone()).collect() }
    /// Deletes everything of a user.
    pub async fn forget(&self, p: &PeerId) -> Result<()> {
        let short = check::short(p)?;
        let one = self.one(&short);
        let _g = one.lock().await;
        let Ok(s) = self.get(p).await else { return Ok(()) };
        self.end_worker(&short).await;
        self.erase(&s).await?;
        { let mut all = self.users.lock().await; all.remove(&short); save_json(&users_file(), &*all)?; }
        self.walls().await
    }
    pub async fn clean(&self) -> Result<u64> {
        let peers = self.peers().await;
        let mut freed = 0;
        for p in peers {
            let Ok(s) = self.get(&p).await else { continue };
            if !s.mounted() { continue; }
            if let Ok(m) = self.files(&p).await {
                if let Ok(mut st) = m.open(Req::Clean) { if let Ok(Some(ps_guest::proto::Msg::Reply(Ok(ps_guest::proto::Resp::Freed(n))))) = tokio::time::timeout(Duration::from_secs(300), st.rx.recv()).await { freed += n; } }
            }
            super::jobs::prune(&s);
            let _ = run("/usr/sbin/fstrim", &[&s.mnt().display().to_string()], None, 300).await;
        }
        if !super::host::is_host() { let _ = run("/usr/sbin/fstrim", &["/"], None, 300).await; }
        Ok(freed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn the_real_reason_is_shown() {
        let log = "Error: an older one\nError: pasta failed with exit code 1:\nCouldn't open network namespace /run/x: Permission denied\n\ncorevoy-box-1.service: Main process exited\nFailed to start corevoy-box-1.service\n";
        assert_eq!(why(log).as_deref(), Some("pasta failed with exit code 1: Couldn't open network namespace /run/x: Permission denied"));
        assert_eq!(why("corevoy-box-1.service: Main process exited"), None);
        let log = "Error: an older one\nFailed to start corevoy-box-1.service - podman run.\nStarting corevoy-box-1.service - podman run...\nCouldn't open network namespace /run/x: Permission denied\ncorevoy-box-1.service: Main process exited\n";
        assert_eq!(why(log).as_deref(), Some("Couldn't open network namespace /run/x: Permission denied"));
    }
}
