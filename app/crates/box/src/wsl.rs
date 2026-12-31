//! Our own Ubuntu in WSL: a separate distribution named `Corevoy`. No other distribution, no
//! `.wslconfig` and no `wsl --shutdown` here, ever: every call names our distribution.
use crate::{client::{hello, wipe, Link, Progress}, disk};
use ps_core::{pc::{disk_of, place_file, space_dir}, types::*};
use ps_guest::{mux::Mux, proto::*};
use std::{path::{Path, PathBuf}, process::Stdio, time::Duration};
use tokio::{io::{AsyncBufReadExt, AsyncWriteExt, BufReader}, process::Command, sync::Mutex, time::{sleep, timeout}};

const DISTRO: &str = "Corevoy";
/// The name of our distribution. Only test builds can use another one, next to the real one.
pub fn distro() -> &'static str {
    #[cfg(feature = "fake")]
    {
        static NAME: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
        if let Some(n) = NAME.get_or_init(|| std::env::var("COREVOY_TEST_DISTRO").ok()) { return n; }
    }
    DISTRO
}
const IMAGE: &str = "ubuntu-24.04.5.wsl";
const GUEST: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/ps-guest"));
const GUEST_PATH: &str = "/opt/corevoy/ps-guest";
const IMAGE_URL: &str = "https://releases.ubuntu.com/24.04.5/ubuntu-24.04.5-wsl-amd64.wsl";
const IMAGE_SHA256: &str = "bb415d824822c4b878125729af451a5d18fb13d1cf5cbed9a7393ad64ac6039e";
const IMAGE_BYTES: u64 = 388_975_696;
const WSL_CONF: &str = "# Written by Corevoy. This Ubuntu holds the closed spaces of other people's PCs.
[boot]
systemd=true
[automount]
enabled=false
mountFsTab=false
[interop]
enabled=false
appendWindowsPath=false
[user]
default=root
[network]
hostname=corevoy
[gpu]
enabled=false
";

fn int(e: impl std::fmt::Display) -> PsError { PsError::Internal(e.to_string()) }
pub fn missing() -> PsError { PsError::NotFound("The private Ubuntu is not installed.".into()) }

/// A program of Windows by its full path, without a window. Ends when we do.
fn system(name: &str) -> Command {
    let root = std::env::var_os("SystemRoot").map(PathBuf::from).unwrap_or_else(|| "C:\\Windows".into());
    let mut c = Command::new(root.join("System32").join(name));
    c.env("WSL_UTF8", "1").env_remove("WSLENV").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    #[cfg(windows)]
    c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    c
}
/// Text of wsl.exe: UTF-8 when it knows `WSL_UTF8`, else UTF-16.
fn text(b: &[u8]) -> String {
    let s = if b.len() >= 2 && b[1] == 0 { String::from_utf16_lossy(&b.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes([c[0], c[1]])).collect::<Vec<_>>()) } else { String::from_utf8_lossy(b).into_owned() };
    s.replace(['\0', '\u{feff}'], "").replace('\r', "")
}
async fn wsl(args: &[&str], secs: u64) -> Result<String> {
    let o = timeout(Duration::from_secs(secs), system("wsl.exe").args(args).output()).await.map_err(|_| PsError::NotReady("WSL did not answer in time.".into()))?
        .map_err(|_| PsError::NotFound("Windows Subsystem for Linux is not installed.".into()))?;
    let (out, err) = (text(&o.stdout), text(&o.stderr));
    if o.status.success() { Ok(out) } else { Err(int(format!("WSL: {}", format!("{out} {err}").trim().chars().take(600).collect::<String>()))) }
}
/// Runs a fixed program in our Ubuntu as root.
async fn inside(args: &[&str], input: Option<&[u8]>, secs: u64) -> Result<String> {
    let work = async {
        let mut c = system("wsl.exe");
        c.args(["-d", distro(), "--user", "root", "--cd", "/", "--exec"]).args(args);
        if input.is_some() { c.stdin(Stdio::piped()); }
        let mut p = c.spawn().map_err(int)?;
        if let (Some(b), Some(mut i)) = (input, p.stdin.take()) { i.write_all(b).await.map_err(int)?; i.shutdown().await.map_err(int)?; }
        p.wait_with_output().await.map_err(int)
    };
    let o = timeout(Duration::from_secs(secs), work).await.map_err(|_| PsError::NotReady("The private Ubuntu did not answer in time.".into()))??;
    if o.status.success() { Ok(text(&o.stdout)) } else { Err(int(format!("{} failed: {} {}", args[0], text(&o.stderr).trim(), text(&o.stdout).trim()))) }
}
/// Starts our Ubuntu if needed. On a very busy PC, WSL itself gives up after about a minute.
async fn awake() -> Result<()> {
    for _ in 0..2 { if inside(&["/usr/bin/true"], None, 120).await.is_ok() { return Ok(()); } }
    Err(PsError::NotReady("The private Ubuntu does not start right now. The PC may be very busy. Try again in a minute.".into()))
}
/// Is the place there at all?
pub async fn registered() -> Result<bool> {
    // With no distribution at all, wsl.exe answers with an error code.
    match wsl(&["--list", "--quiet"], 30).await { Ok(s) => Ok(s.lines().any(|l| l.trim() == distro())), Err(e @ (PsError::NotFound(_) | PsError::NotReady(_))) => Err(e), Err(_) => Ok(false) }
}
/// The folder of our Ubuntu next to our own data. Used if no other disk was chosen.
fn home() -> Result<PathBuf> { ps_core::pc::data_root().map(|d| d.join("wsl")).ok_or_else(|| int("LOCALAPPDATA is not set")) }
/// The folder of our Ubuntu.
fn place() -> Result<PathBuf> { space_dir().ok_or_else(|| int("LOCALAPPDATA is not set")) }
const DISK_FILE: &str = "ext4.vhdx";

/// The folder for a new Ubuntu. On another disk it is a new folder in the root that only this user
/// can open, and we remember it before anything is put there.
fn choose(disk: Option<&str>) -> Result<PathBuf> {
    let (home, now) = (home()?, place()?);
    let here = disk_of(&home);
    let want = match disk {
        Some(d) => Some(d.to_ascii_uppercase()),
        // A disk from an earlier try that is gone now: nothing of ours is needed from it.
        None if now.ancestors().last().is_some_and(Path::exists) => disk_of(&now),
        None => here.clone(),
    };
    if want == disk_of(&now) {
        if now == home { std::fs::create_dir_all(&now).map_err(int)?; } else { disk::private_folder(&now)?; }
        return Ok(now);
    }
    if now != home { let _ = clear(&now); }
    let record = place_file().ok_or_else(|| int("LOCALAPPDATA is not set"))?;
    if want == here {
        forget(&record)?;
        std::fs::create_dir_all(&home).map_err(int)?;
        return Ok(home);
    }
    let letter = want.filter(|w| w.len() == 2 && disk_of(Path::new(w)).as_ref() == Some(w)).ok_or_else(|| PsError::BadInput("This is not a disk of this PC.".into()))?;
    for n in 1..100 {
        let p = PathBuf::from(if n == 1 { format!("{letter}\\Corevoy") } else { format!("{letter}\\Corevoy-{n}") });
        if !disk::private_folder(&p)? { continue; }
        let new = record.with_extension("new");
        let written = std::fs::write(&new, p.to_string_lossy().as_bytes()).and_then(|()| std::fs::rename(&new, &record));
        if let Err(e) = written { let _ = std::fs::remove_dir(&p); return Err(int(e)); }
        return Ok(p);
    }
    Err(PsError::NotAllowed(format!("There are too many folders named Corevoy on {letter}")))
}
fn forget(file: &Path) -> Result<()> {
    match std::fs::remove_file(file) { Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(int(e)), _ => Ok(()) }
}
/// Deletes what WSL puts into our folder on another disk. Anything else that is there stays, with the folder.
fn clear(dir: &Path) -> Result<()> {
    forget(&dir.join(DISK_FILE))?;
    forget(&dir.join("shortcut.ico"))?;
    let _ = std::fs::remove_dir(dir);
    Ok(())
}
/// The letter of the disk with our Ubuntu, if the Ubuntu is not there now: not connected, or locked.
pub fn away() -> Option<String> {
    let p = place().ok()?;
    (p != home().ok()? && ours() && !p.join(DISK_FILE).exists()).then(|| disk_of(&p))?
}
fn gone(disk: &str) -> PsError {
    PsError::NotReady(format!("Disk {disk} with the private Ubuntu is not here. Connect or unlock it. Until then others cannot use this PC. Nothing is deleted."))
}

async fn upload() -> Result<()> {
    if GUEST.is_empty() { return Err(PsError::NotReady("This build does not contain the Linux helper.".into())); }
    inside(&["/usr/bin/mkdir", "-p", "/opt/corevoy"], None, 60).await?;
    let new = format!("{GUEST_PATH}.new");
    put(&new, GUEST).await?;
    let sum = inside(&["/usr/bin/sha256sum", &new], None, 30).await?;
    if sum.split_whitespace().next() != Some(sha(GUEST).as_str()) { return Err(int("The Linux helper was damaged on the way.")); }
    inside(&["/usr/bin/chmod", "0755", &new], None, 30).await?;
    // A rename: running helpers of jobs keep their old file.
    inside(&["/usr/bin/mv", "-f", &new, GUEST_PATH], None, 30).await.map(|_| ())
}
async fn put(path: &str, data: &[u8]) -> Result<()> {
    let of = format!("of={path}");
    inside(&["/usr/bin/dd", &of, "bs=64K", "status=none"], Some(data), 120).await.map(|_| ())
}
fn sha(b: &[u8]) -> String { use sha2::{Digest, Sha256}; Sha256::digest(b).iter().map(|b| format!("{b:02x}")).collect() }
async fn sha_file(p: &Path) -> Result<String> {
    let p = p.to_path_buf();
    tokio::task::spawn_blocking(move || {
        use sha2::{Digest, Sha256};
        let mut h = Sha256::new();
        std::io::copy(&mut std::fs::File::open(p).map_err(int)?, &mut h).map_err(int)?;
        Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
    }).await.map_err(int)?
}

/// Downloads with Windows' own curl; continues a download that was cut off.
async fn download(dir: &Path, progress: &Progress) -> Result<PathBuf> {
    tokio::fs::create_dir_all(dir).await.map_err(int)?;
    let (file, part) = (dir.join(IMAGE), dir.join(format!("{IMAGE}.part")));
    let size = |p: &Path| std::fs::metadata(p).map_or(0, |m| m.len());
    if size(&file) == IMAGE_BYTES && sha_file(&file).await? == IMAGE_SHA256 { return Ok(file); }
    for go in 0..2 {
        if size(&part) > IMAGE_BYTES { let _ = std::fs::remove_file(&part); }
        let mut idle = 0;
        while size(&part) < IMAGE_BYTES {
            let before = size(&part);
            // A connection that got very slow is ended: a new one is often fast again, and continues the file.
            let mut c = system("curl.exe").args(["--fail", "--silent", "--show-error", "--location", "--proto", "=https", "--proto-redir", "=https", "--connect-timeout", "30", "--speed-limit", "30000", "--speed-time", "30",
                "--max-filesize", &IMAGE_BYTES.to_string(), "--continue-at", "-", "--output"]).arg(&part).arg(IMAGE_URL).stdout(Stdio::null()).spawn().map_err(int)?;
            let st = loop {
                tokio::select! {
                    s = c.wait() => break s.map_err(int)?,
                    () = sleep(Duration::from_secs(1)) => {
                        let mb = size(&part) / 1_000_000;
                        let _ = progress.try_send((format!("Downloading Ubuntu: {mb} of {} MB", IMAGE_BYTES / 1_000_000), 5 + (size(&part) * 30 / IMAGE_BYTES).min(30) as u8));
                    }
                }
            };
            if st.success() { break; }
            idle = if size(&part) > before { 0 } else { idle + 1 };
            if idle < 5 { sleep(Duration::from_secs(3)).await; }
            else { return Err(PsError::NotReachable("Ubuntu could not be downloaded. Check the internet connection and try again; it continues where it stopped.".into())); }
        }
        let _ = progress.send(("Checking the download".into(), 36)).await;
        if sha_file(&part).await? == IMAGE_SHA256 { std::fs::rename(&part, &file).map_err(int)?; return Ok(file); }
        tracing::warn!(go, "the downloaded Ubuntu has a wrong checksum");
        let _ = std::fs::remove_file(&part);
    }
    Err(PsError::NotAllowed("The downloaded Ubuntu is not the official one (wrong checksum). It was deleted.".into()))
}

static SETUP: Mutex<()> = Mutex::const_new(());

/// Installs or updates. Can be run again after any stop: finished steps are skipped.
pub async fn install(data: &Path, disk: Option<&str>, progress: Progress) -> Result<()> {
    let Ok(_one) = SETUP.try_lock() else { return Err(PsError::NotReady("The setup is running already.".into())) };
    let say = async |t: &str, p: u8| { let _ = progress.send((t.to_string(), p)).await; };
    if GUEST.is_empty() { return Err(PsError::NotReady("This build does not contain the Linux helper.".into())); }
    if let Some(d) = away() { return Err(gone(&d)); }
    say("Checking Windows", 1).await;
    if wsl(&["--version"], 60).await.is_err() {
        say("Windows asks for your approval to install WSL", 2).await;
        // The only step for which Windows itself may ask for an administrator.
        let _ = wsl(&["--install", "--no-distribution"], 1800).await;
        if wsl(&["--version"], 60).await.is_err() { return Err(PsError::NotReady("Windows installed its Linux part. Please restart the PC, then start the setup again.".into())); }
    }
    if !registered().await? {
        let image = download(&data.join("download"), &progress).await?;
        say("Creating the private Ubuntu", 40).await;
        let dir = choose(disk)?;
        // A disk without a registration is left over from an import that was cut off.
        let _ = std::fs::remove_file(dir.join(DISK_FILE));
        let (d, i) = (dir.to_string_lossy().into_owned(), image.to_string_lossy().into_owned());
        if let Err(e) = wsl(&["--import", distro(), &d, &i, "--version", "2"], 900).await {
            return Err(if e.to_string().contains("HYPERV") || e.to_string().contains("VIRTUAL") || e.to_string().contains("0x80370102") { PsError::NotReady("Virtualization is off. Switch it on in the PC's firmware (BIOS), restart the PC, then start the setup again.".into()) } else { e });
        }
    }
    // Also what an earlier try left.
    let _ = std::fs::remove_dir_all(data.join("download"));
    say("Closing the private Ubuntu off from Windows", 45).await;
    awake().await?;
    if inside(&["/usr/bin/cat", "/etc/wsl.conf"], None, 120).await.unwrap_or_default().trim() != WSL_CONF.trim() {
        put("/etc/wsl.conf", WSL_CONF.as_bytes()).await?;
        inside(&["/usr/bin/mkdir", "-p", "/etc/cloud"], None, 30).await?;
        inside(&["/usr/bin/touch", "/etc/cloud/cloud-init.disabled"], None, 30).await?;
        // The settings count from the next start.
        wsl(&["--terminate", distro()], 60).await?;
    }
    upload().await?;
    let mut c = system("wsl.exe").args(["-d", distro(), "--user", "root", "--cd", "/", "--exec", GUEST_PATH, "setup"]).spawn().map_err(int)?;
    let err = c.stderr.take();
    let err = tokio::spawn(async move { let mut last = String::new(); if let Some(e) = err { let mut l = BufReader::new(e).lines(); while let Ok(Some(x)) = l.next_line().await { last = x; } } last });
    if let Some(o) = c.stdout.take() {
        let mut l = BufReader::new(o).lines();
        while let Some(x) = timeout(Duration::from_secs(4000), l.next_line()).await.map_err(|_| PsError::NotReady("The setup took too long.".into()))?.map_err(int)? {
            if let Some((p, t)) = x.strip_prefix("P ").and_then(|x| x.split_once(' ')) { say(t, 48 + p.parse::<u8>().unwrap_or(0).min(100) / 2).await; }
        }
    }
    let ok = c.wait().await.map_err(int)?.success();
    if !ok { return Err(int(format!("The private Ubuntu could not be prepared: {}", err.await.unwrap_or_default()))); }
    say("Ready", 100).await;
    Ok(())
}
/// Is the distribution with our name really ours? Somebody could have made one with the same name.
fn ours() -> bool {
    let low = |p: PathBuf| p.to_string_lossy().to_lowercase();
    disk::place_of(distro()).map(low).is_some_and(|p| Some(p) == space_dir().map(low))
}
/// Deletes our Ubuntu with all spaces in it, and what was downloaded for it.
pub async fn remove(data: &Path) -> Result<()> {
    let Ok(_one) = SETUP.try_lock() else { return Err(PsError::NotReady("The setup is running.".into())) };
    if ours() {
        let _ = wsl(&["--terminate", distro()], 60).await;
        let first = wsl(&["--unregister", distro()], 300).await;
        if ours() {
            tracing::warn!("removing the Ubuntu again: {first:?}");
            sleep(Duration::from_secs(5)).await;
            wsl(&["--unregister", distro()], 300).await?;
        }
    }
    // WSL makes a folder in the start menu for each distribution and forgets it. Goes only if empty.
    if let Some(d) = std::env::var_os("APPDATA") {
        let _ = std::fs::remove_dir(Path::new(&d).join("Microsoft/Windows/Start Menu/Programs").join(distro()));
    }
    let (home, place) = (home()?, place()?);
    if place != home {
        // WSL lets go of the file a moment later.
        for _ in 0..20 { if clear(&place).is_ok() { break; } sleep(Duration::from_millis(500)).await; }
        clear(&place)?;
        if let Some(f) = place_file() { forget(&f)?; }
    }
    wipe(&home).await?;
    wipe(&data.join("download")).await
}

/// The disk file grows by itself but never gets smaller by itself. Is it worth a short stop of our
/// Ubuntu to give space back? Not while another Ubuntu runs: then Windows keeps the file in use.
pub async fn wasteful() -> Result<bool> {
    let running = wsl(&["--list", "--running", "--quiet"], 30).await?;
    if running.lines().map(str::trim).any(|l| !l.is_empty() && l != distro()) || !ours() { return Ok(false); }
    let used = inside(&["/usr/bin/df", "--output=used", "--block-size=1M", "/"], None, 60).await?;
    let used: u64 = used.lines().last().and_then(|l| l.trim().parse().ok()).ok_or_else(|| int("df gave no number"))?;
    let file = std::fs::metadata(place()?.join(DISK_FILE)).map_err(int)?.len() / 1_048_576;
    Ok(file.saturating_sub(used) >= 2048)
}
pub async fn rest() -> Result<bool> {
    let Ok(_one) = SETUP.try_lock() else { return Ok(false) };
    if !ours() { return Ok(true); }
    // Without this the file system does not tell which parts are empty.
    inside(&["/usr/sbin/fstrim", "/"], None, 300).await?;
    wsl(&["--terminate", distro()], 60).await?;
    shrink().await
}
pub async fn shrink() -> Result<bool> {
    let f = place()?.join(DISK_FILE);
    if !f.exists() { return Ok(true); }
    tokio::task::spawn_blocking(move || disk::compact(&f)).await.map_err(int)?
}

/// The connection to the helper, which is put in place again if it is old or broken.
pub async fn link() -> Result<Link> {
    if let Some(d) = away() { return Err(gone(&d)); }
    match dial().await {
        Ok((k, true)) => Ok(k),
        // An older helper: replace it. Running jobs keep their own.
        Ok((k, false)) => { drop(k); upload().await?; Ok(dial().await?.0) }
        Err(e) => {
            if !registered().await.unwrap_or(true) { return Err(missing()); }
            awake().await?;
            if let Ok((k, true)) = dial().await { return Ok(k); }
            // Perhaps the helper itself is missing or broken.
            let known = inside(&["/usr/bin/cat", "/opt/corevoy/setup"], None, 60).await.is_ok();
            if !known { return Err(PsError::NotReady("The private Ubuntu is not prepared. Run the setup again.".into())); }
            tracing::warn!("the helper did not start ({e}), putting it in place again");
            upload().await?;
            Ok(dial().await?.0)
        }
    }
}
/// true = the helper is the one from this build.
async fn dial() -> Result<(Link, bool)> {
    let mut c = system("wsl.exe").args(["-d", distro(), "--user", "root", "--cd", "/", "--exec", GUEST_PATH, "serve"]).stdin(Stdio::piped()).spawn().map_err(int)?;
    let (Some(i), Some(o), Some(e)) = (c.stdin.take(), c.stdout.take(), c.stderr.take()) else { return Err(int("no pipes")) };
    tokio::spawn(async move { let mut l = BufReader::new(e).lines(); while let Ok(Some(x)) = l.next_line().await { tracing::warn!("ubuntu: {}", x.replace('\0', "")); } });
    let (mux, _) = Mux::start(o, i);
    let k = Link { mux, _child: Some(c) };
    // The first start of a stopped Ubuntu takes some seconds.
    match hello(&k.mux, 60).await? {
        (VERSION, build, setup) => {
            if build != blake3::hash(GUEST).to_hex().to_string() && !GUEST.is_empty() { return Ok((k, false)); }
            if !(OLDEST_SETUP..=SETUP_VERSION).contains(&setup) { return Err(PsError::NotReady("The private Ubuntu needs an update. Run the setup again.".into())); }
            crate::client::OLD.store(setup != SETUP_VERSION, std::sync::atomic::Ordering::Relaxed);
            Ok((k, true))
        }
        _ => Ok((k, false)),
    }
}
