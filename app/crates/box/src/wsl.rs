//! Our own Ubuntu in WSL: a separate distribution named `Corevoy`. No other distribution, no
//! `.wslconfig` and no `wsl --shutdown` here, ever: every call names our distribution.
use crate::{client::{hello, wipe, Link, Progress}, disk};
use ps_core::types::*;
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
fn home() -> Result<PathBuf> { std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join("Corevoy")).ok_or_else(|| int("LOCALAPPDATA is not set")) }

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
        if size(&part) < IMAGE_BYTES {
            let mut c = system("curl.exe").args(["--fail", "--silent", "--show-error", "--location", "--proto", "=https", "--proto-redir", "=https", "--retry", "5", "--retry-delay", "3", "--connect-timeout", "30", "--speed-limit", "1000", "--speed-time", "60",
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
            if !st.success() { return Err(PsError::NotReachable("Ubuntu could not be downloaded. Check the internet connection and try again; it continues where it stopped.".into())); }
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
pub async fn install(data: &Path, progress: Progress) -> Result<()> {
    let Ok(_one) = SETUP.try_lock() else { return Err(PsError::NotReady("The setup is running already.".into())) };
    let say = async |t: &str, p: u8| { let _ = progress.send((t.to_string(), p)).await; };
    if GUEST.is_empty() { return Err(PsError::NotReady("This build does not contain the Linux helper.".into())); }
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
        let dir = home()?.join("wsl");
        // A disk without a registration is left over from an import that was cut off.
        let _ = std::fs::remove_file(dir.join("ext4.vhdx"));
        std::fs::create_dir_all(&dir).map_err(int)?;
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
fn ours(home: &Path) -> bool {
    let low = |p: &Path| p.to_string_lossy().to_lowercase();
    disk::place_of(distro()).is_some_and(|p| low(&p) == low(&home.join("wsl")))
}
/// Deletes our Ubuntu with all spaces in it, and what was downloaded for it.
pub async fn remove(data: &Path) -> Result<()> {
    let Ok(_one) = SETUP.try_lock() else { return Err(PsError::NotReady("The setup is running.".into())) };
    let home = home()?;
    if ours(&home) {
        let _ = wsl(&["--terminate", distro()], 60).await;
        let first = wsl(&["--unregister", distro()], 300).await;
        if ours(&home) {
            tracing::warn!("removing the Ubuntu again: {first:?}");
            sleep(Duration::from_secs(5)).await;
            wsl(&["--unregister", distro()], 300).await?;
        }
    }
    // WSL makes a folder in the start menu for each distribution and forgets it. Goes only if empty.
    if let Some(d) = std::env::var_os("APPDATA") {
        let _ = std::fs::remove_dir(Path::new(&d).join("Microsoft/Windows/Start Menu/Programs").join(distro()));
    }
    wipe(&home.join("wsl")).await?;
    wipe(&data.join("download")).await
}

/// The disk file grows by itself but never gets smaller by itself. Is it worth a short stop of our
/// Ubuntu to give space back? Not while another Ubuntu runs: then Windows keeps the file in use.
pub async fn wasteful() -> Result<bool> {
    let running = wsl(&["--list", "--running", "--quiet"], 30).await?;
    if running.lines().map(str::trim).any(|l| !l.is_empty() && l != distro()) || !ours(&home()?) { return Ok(false); }
    let used = inside(&["/usr/bin/df", "--output=used", "--block-size=1M", "/"], None, 60).await?;
    let used: u64 = used.lines().last().and_then(|l| l.trim().parse().ok()).ok_or_else(|| int("df gave no number"))?;
    let file = std::fs::metadata(home()?.join("wsl").join("ext4.vhdx")).map_err(int)?.len() / 1_048_576;
    Ok(file.saturating_sub(used) >= 2048)
}
pub async fn rest() -> Result<bool> {
    let Ok(_one) = SETUP.try_lock() else { return Ok(false) };
    if !ours(&home()?) { return Ok(true); }
    // Without this the file system does not tell which parts are empty.
    inside(&["/usr/sbin/fstrim", "/"], None, 300).await?;
    wsl(&["--terminate", distro()], 60).await?;
    shrink().await
}
pub async fn shrink() -> Result<bool> {
    let f = home()?.join("wsl").join("ext4.vhdx");
    if !f.exists() { return Ok(true); }
    tokio::task::spawn_blocking(move || disk::compact(&f)).await.map_err(int)?
}

/// The connection to the helper, which is put in place again if it is old or broken.
pub async fn link() -> Result<Link> {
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
