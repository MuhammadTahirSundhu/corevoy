//! Careful file access: links are never followed, files that are open elsewhere are tried again.
use crate::path;
use ps_core::types::{PsError, Result};
use std::{
    fs::{self, File, Metadata},
    io::{self, Read},
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const PATIENCE: Duration = Duration::from_millis(2500);

pub fn unix_secs() -> u64 { SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs()) }
pub fn mtime_ns(m: &Metadata) -> u64 { m.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| u64::try_from(d.as_nanos()).unwrap_or(u64::MAX)) }

/// Another program holds the file. Windows only: denied (5), sharing (32), lock (33), mapped (1224).
pub fn busy(e: &io::Error) -> bool { cfg!(windows) && matches!(e.raw_os_error(), Some(5 | 32 | 33 | 1224)) }
/// Runs `f` again for a moment while another program (editor, virus scanner) holds the file.
pub fn retry<T>(mut f: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    let start = Instant::now();
    let mut wait = Duration::from_millis(10);
    loop {
        match f() {
            Err(e) if busy(&e) && start.elapsed() < PATIENCE => { std::thread::sleep(wait); wait = (wait * 2).min(Duration::from_millis(250)); }
            r => return r,
        }
    }
}
/// An error text with the name the user knows, never a full path.
pub fn say(name: &str) -> impl Fn(io::Error) -> PsError + '_ {
    move |e| match e.kind() {
        _ if busy(&e) => PsError::NotReady(format!("{name} is open in another program or protected. Close it there and try again")),
        io::ErrorKind::NotFound => PsError::NotFound(format!("{name} is not there any more")),
        io::ErrorKind::StorageFull => PsError::NoRoom("The disk is full".into()),
        _ => PsError::Internal(format!("{name}: {e}")),
    }
}

/// None = nothing there.
pub fn look(p: &Path) -> io::Result<Option<Metadata>> {
    match fs::symlink_metadata(p) {
        Ok(m) => Ok(Some(m)),
        // On Linux a file in place of a folder gives NotADirectory.
        Err(e) if matches!(e.kind(), io::ErrorKind::NotFound | io::ErrorKind::NotADirectory) => Ok(None),
        Err(e) => Err(e),
    }
}
/// The place of `rel` in the project. Err if a part of the way is a link or a file.
/// With `make` missing folders are made.
pub fn place(root: &Path, rel: &str, make: bool) -> Result<PathBuf> {
    path::check(rel)?;
    let mut p = root.to_path_buf();
    let mut parts = rel.split('/').peekable();
    while let Some(c) = parts.next() {
        p.push(c);
        if parts.peek().is_none() { break; }
        match look(&p).map_err(say(rel))? {
            Some(m) if m.file_type().is_symlink() => return Err(PsError::NotAllowed(format!("{rel} is behind a link. Links are not followed"))),
            Some(m) if !m.is_dir() => return Err(PsError::BadInput(format!("{rel}: a file is where a folder should be"))),
            Some(_) => {}
            None if make => match fs::create_dir(&p) { Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(say(rel)(e)), _ => {} },
            None => {}
        }
    }
    Ok(p)
}

/// Reads to the end in pieces; gives hash, size and the first bytes.
pub fn read_all(mut f: impl Read, mut sink: impl FnMut(&[u8]) -> io::Result<()>) -> io::Result<([u8; 32], u64, Vec<u8>)> {
    let (mut h, mut size, mut head) = (blake3::Hasher::new(), 0u64, Vec::new());
    let mut buf = vec![0u8; 128 << 10];
    loop {
        let n = match f.read(&mut buf) { Ok(0) => break, Ok(n) => n, Err(e) if e.kind() == io::ErrorKind::Interrupted => continue, Err(e) => return Err(e) };
        if size == 0 { head = buf[..n.min(4096)].to_vec(); }
        h.update(&buf[..n]);
        sink(&buf[..n])?;
        size += n as u64;
    }
    Ok((*h.finalize().as_bytes(), size, head))
}
pub fn hash_file(p: &Path) -> io::Result<([u8; 32], u64, Vec<u8>)> { retry(|| read_all(File::open(p)?, |_| Ok(()))) }

/// Moves `from` over `to` in one step, also over a read-only file.
pub fn replace(from: &Path, to: &Path) -> io::Result<()> { let _ = writable(to); retry(|| fs::rename(from, to)) }
pub fn remove(p: &Path) -> io::Result<()> { let _ = writable(p); retry(|| fs::remove_file(p)) }
#[cfg(windows)]
#[allow(clippy::permissions_set_readonly_false)] // Windows only: this is just the read-only mark.
fn writable(p: &Path) -> io::Result<()> {
    let Some(m) = look(p)? else { return Ok(()) };
    let mut perm = m.permissions();
    if m.is_file() && perm.readonly() { perm.set_readonly(false); fs::set_permissions(p, perm)?; }
    Ok(())
}
#[cfg(not(windows))]
fn writable(_: &Path) -> io::Result<()> { Ok(()) }

/// Fails if the file cannot be replaced now, without changing it.
#[cfg(windows)]
pub fn probe(p: &Path) -> io::Result<()> {
    use std::os::windows::fs::OpenOptionsExt;
    const DELETE: u32 = 0x0001_0000;
    retry(|| match fs::OpenOptions::new().access_mode(DELETE).open(p) { Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()), r => r.map(|_| ()) })
}
#[cfg(not(windows))]
pub fn probe(_: &Path) -> io::Result<()> { Ok(()) }

#[cfg(unix)]
pub fn set_exec(p: &Path, exec: bool) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(p, fs::Permissions::from_mode(if exec { 0o755 } else { 0o644 }))
}
#[cfg(not(unix))]
pub fn set_exec(_: &Path, _: bool) -> io::Result<()> { Ok(()) }

/// Runs `f` for every item with a few threads; the results keep the order.
pub fn each<T: Sync, R: Send>(items: &[T], f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    use std::sync::{atomic::{AtomicUsize, Ordering}, Mutex, PoisonError};
    let threads = std::thread::available_parallelism().map_or(4, usize::from).min(8).min(items.len() / 8 + 1);
    if threads < 2 { return items.iter().map(f).collect(); }
    let (next, done) = (AtomicUsize::new(0), Mutex::new(Vec::with_capacity(items.len())));
    std::thread::scope(|s| for _ in 0..threads {
        s.spawn(|| {
            let mut mine = vec![];
            loop { let i = next.fetch_add(1, Ordering::Relaxed); let Some(x) = items.get(i) else { break }; mine.push((i, f(x))); }
            done.lock().unwrap_or_else(PoisonError::into_inner).extend(mine);
        });
    });
    let mut all = done.into_inner().unwrap_or_else(PoisonError::into_inner);
    all.sort_unstable_by_key(|x| x.0);
    all.into_iter().map(|x| x.1).collect()
}
