//! File work in a space. A separate process that locks itself into the disk of that space
//! (chroot), gives up root, and has no network, before it reads its first request. A link that a
//! job planted can therefore never lead to anything outside; and links are not followed at all
//! on the way to files we write.
//!
//! On that disk: `home` and `tmp` are seen by the container; `blobs`, `state` and `trash` are not.
use super::{space, sys::*};
use ps_core::types::*;
use ps_files::{path, BlobStore, Manifest, ScanCache};
use ps_guest::{mux::{Mux, Stream}, proto::{Hash, Msg, Req, Resp, MAX_BLOB, MAX_HASHES, MAX_MANIFEST}};
use rustix::{fs::{self as rfs, AtFlags, Mode, OFlags, ResolveFlags}, io::Errno};
use std::{collections::{BTreeSet, HashSet}, fs::{self, File}, io::{self, Read, Write}, os::fd::{AsFd, OwnedFd}, path::{Path, PathBuf}, sync::{atomic::{AtomicU64, Ordering}, Arc, Mutex, PoisonError}, time::{Duration, SystemTime, UNIX_EPOCH}};

const SMALL: u64 = 1 << 20;
/// Relative to the home folder: sign-ins and keys.
const SECRETS: &[&str] = &[".claude", ".claude.json", ".claude.json.backup", ".codex", ".anthropic", ".openai", ".gemini", ".ssh", ".gnupg", ".git-credentials", ".netrc", ".npmrc", ".yarnrc.yml", ".pypirc",
    ".docker", ".aws", ".azure", ".kube", ".bash_history", ".python_history", ".node_repl_history", ".local/share/keyrings", ".local/state/claude",
    ".cargo/credentials", ".cargo/credentials.toml", ".config/claude", ".config/claude-code", ".config/anthropic", ".config/codex", ".config/openai", ".config/git/credentials", ".config/gh", ".config/glab-cli", ".config/gcloud",
    ".config/op", ".config/hub", ".config/configstore", ".config/github-copilot", ".config/containers/auth.json"];

pub fn run(short: &str) -> Result<()> {
    lock_in(short)?;
    small_runtime()?.block_on(async {
        let (mux, mut reqs) = Mux::start(tokio::io::stdin(), tokio::io::stdout());
        let work = Arc::new(Files::open()?);
        loop {
            let next = tokio::select! { r = reqs.recv() => r, () = mux.ended() => None };
            let Some((req, st)) = next else { return Ok(()) };
            let w = work.clone();
            tokio::spawn(async move {
                let mut st = st;
                if let Err(e) = w.answer(req, &mut st).await { let _ = st.tx.reply(Err(e)).await; }
            });
        }
    })
}

#[allow(unsafe_code)] // One call that Rust cannot check; see the reason below.
fn lock_in(short: &str) -> Result<()> {
    use rustix::thread::UnshareFlags;
    let s = space::Space::find(short)?;
    // When the space has no RAM left, a job ends before this helper does.
    let _ = fs::write("/proc/self/oom_score_adj", "-900");
    rustix::process::set_parent_process_death_signal(Some(rustix::process::Signal::KILL)).map_err(int)?;
    // SAFETY: only one thread exists, and no open file table is taken apart (no FILES flag).
    unsafe { rustix::thread::unshare_unsafe(UnshareFlags::NEWNET | UnshareFlags::NEWIPC | UnshareFlags::NEWUTS) }.map_err(int)?;
    std::env::set_current_dir(s.mnt()).map_err(int)?;
    rustix::process::chroot(".").map_err(int)?;
    std::env::set_current_dir("/").map_err(int)?;
    become_user(s.uid())?;
    rustix::thread::set_no_new_privs(true).map_err(int)?;
    let _ = rustix::process::umask(Mode::from_raw_mode(0o022));
    Ok(())
}

struct Files { blobs: BlobStore, home: OwnedFd, trash: OwnedFd, next: AtomicU64, busy: Mutex<HashSet<String>> }
type Io<T> = std::result::Result<T, Errno>;
const DIR: OFlags = OFlags::RDONLY.union(OFlags::DIRECTORY).union(OFlags::NOFOLLOW).union(OFlags::CLOEXEC);
fn dir_at(at: impl AsFd, name: &str) -> Io<OwnedFd> {
    match rfs::openat(&at, name, DIR, Mode::empty()) {
        // A job may take the rights of its own folder away.
        Err(Errno::ACCESS) => { rfs::chmodat(&at, name, Mode::RWXU, AtFlags::empty())?; rfs::openat(&at, name, DIR, Mode::empty()) }
        r => r,
    }
}
/// Opens below a folder; any link on the way is an error.
fn below(at: impl AsFd, p: &str, f: OFlags) -> Io<OwnedFd> {
    rfs::openat2(at, p, f | OFlags::CLOEXEC | OFlags::NOFOLLOW, Mode::empty(), ResolveFlags::BENEATH | ResolveFlags::NO_SYMLINKS | ResolveFlags::NO_MAGICLINKS)
}
fn ioe(e: Errno) -> io::Error { e.into() }
fn blob_path(h: &Hash) -> PathBuf { let h = hex::encode(h); Path::new("/blobs").join(&h[..2]).join(&h[2..]) }
fn no_project() -> PsError { PsError::NotFound("This project is not in the space.".into()) }

struct Busy<'a>(&'a Files, String);
impl Drop for Busy<'_> { fn drop(&mut self) { self.0.busy.lock().unwrap_or_else(PoisonError::into_inner).remove(&self.1); } }

impl Files {
    fn open() -> Result<Self> {
        let d = |p: &str| rfs::open(p, DIR, Mode::empty()).map_err(int);
        let f = Self { blobs: BlobStore::open("/blobs")?, home: d("/home")?, trash: d("/trash")?, next: AtomicU64::new(now_ns()), busy: Mutex::default() };
        f.empty_trash();
        Ok(f)
    }
    fn uniq(&self) -> String { format!("x{}", self.next.fetch_add(1, Ordering::Relaxed)) }
    /// Two changes of one project at the same time would mix.
    fn busy(&self, p: &ProjectId) -> Result<Busy<'_>> {
        if self.busy.lock().unwrap_or_else(PoisonError::into_inner).insert(p.0.clone()) { Ok(Busy(self, p.0.clone())) } else { Err(PsError::NotReady("This project is being copied right now. Try again.".into())) }
    }

    async fn answer(self: &Arc<Self>, req: Req, st: &mut Stream) -> Result<()> {
        let me = self.clone();
        let r = match req {
            Req::Missing { hashes, .. } => {
                if hashes.len() > MAX_HASHES { return Err(PsError::BadInput("Too many files at once.".into())); }
                block(move || Ok(Resp::Missing(hashes.into_iter().filter(|h| !me.blobs.has(h)).collect()))).await?
            }
            Req::PutBlob { hash, len, .. } => self.put(hash, len, st).await?,
            Req::GetBlob { hash, .. } => return self.get(hash, st).await,
            Req::Place { project, len, .. } => {
                if len > MAX_MANIFEST { return Err(PsError::BadInput("The list of files is too large.".into())); }
                let m = st.read_all(len).await?;
                block(move || me.place(&project, &m).map(|()| Resp::Ok)).await?
            }
            Req::Manifest { project, .. } => {
                let m = block(move || me.manifest(&project)).await?;
                st.tx.reply(Ok(Resp::Len(m.len() as u64))).await?;
                return st.tx.bytes(&m).await;
            }
            Req::WipeSecrets { .. } => block(move || me.wipe().map(|()| Resp::Ok)).await?,
            Req::Forget { project: Some(p), .. } => block(move || me.forget(&p).map(|()| Resp::Ok)).await?,
            Req::Folder { project, cwd, .. } => block(move || me.folder(&project, &cwd).map(|()| Resp::Ok)).await?,
            Req::Clean => block(move || me.clean().map(Resp::Freed)).await?,
            _ => return Err(PsError::BadInput("Not for this program.".into())),
        };
        st.tx.reply(Ok(r)).await
    }

    async fn put(self: &Arc<Self>, hash: Hash, len: u64, st: &mut Stream) -> Result<Resp> {
        if len > MAX_BLOB { return Err(PsError::BadInput("A file is larger than 2 GB.".into())); }
        if len <= SMALL {
            let (b, me) = (st.read_all(len).await?, self.clone());
            return block(move || me.blobs.put_checked(&hash, &b).map(|()| Resp::Ok)).await;
        }
        let part = PathBuf::from("/blobs").join(format!("up-{}", self.uniq()));
        let r = async {
            let mut f = File::create_new(&part).map_err(io("Stored file"))?;
            let (mut h, mut left) = (blake3::Hasher::new(), len);
            while left > 0 {
                let Some(Msg::Bytes(b)) = st.rx.recv().await else { return Err(PsError::NotReachable("The copy was cut off.".into())) };
                left = left.checked_sub(b.len() as u64).ok_or_else(|| PsError::BadInput("More data than announced.".into()))?;
                h.update(&b);
                f.write_all(&b).map_err(io("Stored file"))?;
            }
            if h.finalize() != blake3::Hash::from_bytes(hash) { return Err(PsError::BadInput("The content of a file does not match its hash.".into())); }
            let to = blob_path(&hash);
            if let Some(d) = to.parent() { fs::create_dir_all(d).map_err(io("Stored file"))?; }
            fs::rename(&part, &to).map_err(io("Stored file"))
        }.await;
        if r.is_err() { let _ = fs::remove_file(&part); }
        r.map(|()| Resp::Ok)
    }
    async fn get(&self, hash: Hash, st: &mut Stream) -> Result<()> {
        let mut f = File::open(blob_path(&hash)).map_err(|_| PsError::NotFound("The content of a file is missing.".into()))?;
        let mut left = f.metadata().map_err(int)?.len();
        st.tx.reply(Ok(Resp::Len(left))).await?;
        while left > 0 {
            let mut b = vec![0u8; left.min(64 << 10) as usize];
            f.read_exact(&mut b).map_err(int)?;
            left -= b.len() as u64;
            st.tx.send(Msg::Bytes(b)).await?;
        }
        Ok(())
    }

    /// Makes the folders of `rel` below `at`. Anything else in the way is deleted.
    fn dirs(&self, at: impl AsFd, rel: &str) -> Io<OwnedFd> {
        let mut d = at.as_fd().try_clone_to_owned().map_err(|_| Errno::MFILE)?;
        for c in rel.split('/').filter(|c| !c.is_empty()) {
            let mut tries = 0;
            d = loop {
                match dir_at(&d, c) {
                    Ok(n) => break n,
                    Err(Errno::NOENT) if tries < 3 => match rfs::mkdirat(&d, c, Mode::from_raw_mode(0o755)) { Ok(()) | Err(Errno::EXIST) => {} Err(e) => return Err(e) },
                    Err(Errno::NOTDIR | Errno::LOOP) if tries < 3 => self.remove(&d, c)?,
                    Err(e) => return Err(e),
                }
                tries += 1;
            };
        }
        Ok(d)
    }
    /// Deletes a file, a link itself, or a whole folder. Without recursion: every folder is first
    /// moved to `trash`, so no depth of folders can use up our stack or open files.
    fn remove(&self, at: impl AsFd, name: &str) -> Io<()> {
        match rfs::unlinkat(&at, name, AtFlags::empty()) { Ok(()) | Err(Errno::NOENT) => return Ok(()), Err(Errno::ISDIR | Errno::PERM | Errno::ACCESS) => {} Err(e) => return Err(e) }
        let t = self.uniq();
        let _ = rfs::chmodat(&at, name, Mode::RWXU, AtFlags::empty());
        rfs::renameat(&at, name, &self.trash, &t)?;
        self.burn(t)
    }
    fn burn(&self, first: String) -> Io<()> {
        let mut todo = vec![first];
        while let Some(t) = todo.pop() {
            let mut tries = 0;
            loop {
                let d = match dir_at(&self.trash, &t) {
                    Ok(d) => d,
                    Err(Errno::NOENT) => break,
                    Err(Errno::NOTDIR | Errno::LOOP) => { rfs::unlinkat(&self.trash, t.as_str(), AtFlags::empty())?; break; }
                    Err(e) => return Err(e),
                };
                let _ = rfs::fchmod(&d, Mode::RWXU);
                for e in rfs::Dir::read_from(&d)? {
                    let e = e?;
                    let n = e.file_name();
                    if matches!(n.to_bytes(), b"." | b"..") { continue; }
                    match rfs::unlinkat(&d, n, AtFlags::empty()) {
                        Ok(()) | Err(Errno::NOENT) => {}
                        Err(_) => {
                            let u = self.uniq();
                            let _ = rfs::chmodat(&d, n, Mode::RWXU, AtFlags::empty());
                            rfs::renameat(&d, n, &self.trash, &u)?;
                            todo.push(u);
                        }
                    }
                }
                match rfs::unlinkat(&self.trash, t.as_str(), AtFlags::REMOVEDIR) {
                    Ok(()) | Err(Errno::NOENT) => break,
                    // A job that still runs may add files meanwhile.
                    Err(Errno::NOTEMPTY | Errno::EXIST) if tries < 20 => tries += 1,
                    Err(e) => return Err(e),
                }
            }
        }
        Ok(())
    }
    fn empty_trash(&self) {
        let names: Vec<String> = rfs::Dir::read_from(&self.trash).into_iter().flatten().flatten().filter_map(|e| e.file_name().to_str().ok().map(str::to_string)).filter(|n| n != "." && n != "..").collect();
        for n in names { let _ = self.burn(n); }
    }

    fn state(p: &ProjectId) -> PathBuf { Path::new("/state").join(&p.0) }
    fn load(p: &ProjectId) -> Option<(u64, Manifest)> {
        let b = fs::read(Self::state(p)).ok()?;
        Some((u64::from_le_bytes(b.get(..8)?.try_into().ok()?), Manifest::decode(&b[8..]).ok()?))
    }
    fn store(p: &ProjectId, at: u64, m: &Manifest) -> Result<()> {
        let t = Self::state(p).with_extension("new");
        fs::write(&t, [&at.to_le_bytes()[..], &m.encode()?].concat()).and_then(|()| fs::rename(&t, Self::state(p))).map_err(io("Project"))
    }

    fn place(&self, project: &ProjectId, bytes: &[u8]) -> Result<()> {
        let e = |e: Errno| io("Copying the project")(ioe(e));
        let want = Manifest::decode(bytes)?;
        let _one = self.busy(project)?;
        // Look first, change after: nothing is touched when content is missing.
        for f in want.files.values() { if self.blobs.len_of(&f.hash) != Some(f.size) { return Err(PsError::NotFound("The content of a file is missing.".into())); } }
        let old = Self::load(project);
        let at = now_ns();
        // Slightly in the past, so the next scan can trust the times (see ScanCache).
        let mtime = at.saturating_sub(3_000_000_000);
        // Until this is written again at the end, a cut-off copy is read completely next time.
        let _ = fs::remove_file(Self::state(project));
        let root = self.dirs(&self.home, &format!("projects/{}", project.0)).map_err(e)?;

        let mut dirs: HashSet<&str> = HashSet::from([""]);
        for p in want.files.keys().chain(&want.left_out) { for (i, _) in p.match_indices('/') { dirs.insert(&p[..i]); } }
        let mut todo = vec![String::new()];
        while let Some(rel) = todo.pop() {
            let d = if rel.is_empty() { root.try_clone().map_err(int)? } else { self.dirs(&root, &rel).map_err(e)? };
            let _ = rfs::fchmod(&d, Mode::from_raw_mode(0o755));
            for x in rfs::Dir::read_from(&d).map_err(e)? {
                let x = x.map_err(e)?;
                let raw = x.file_name();
                if matches!(raw.to_bytes(), b"." | b"..") { continue; }
                let is_dir = match x.file_type() { rfs::FileType::Unknown => rfs::statat(&d, raw, AtFlags::SYMLINK_NOFOLLOW).is_ok_and(|s| rfs::FileType::from_raw_mode(s.st_mode).is_dir()), t => t.is_dir() };
                let Ok(name) = raw.to_str() else { self.remove_raw(&d, raw).map_err(e)?; continue };
                let p = if rel.is_empty() { name.to_string() } else { format!("{rel}/{name}") };
                if is_dir && (dirs.contains(p.as_str()) || path::skipped_dir(name)) { if dirs.contains(p.as_str()) { todo.push(p); } continue; }
                if !is_dir && (want.files.contains_key(&p) || want.left_out.contains(&p)) { continue; }
                self.remove(&d, name).map_err(e)?;
            }
        }

        let mut now = want.clone();
        let mut dir: Option<(&str, OwnedFd)> = None;
        for (p, f) in &want.files {
            let (parent, name) = p.rsplit_once('/').unwrap_or(("", p));
            if dir.as_ref().is_none_or(|(d, _)| *d != parent) { dir = Some((parent, self.dirs(&root, parent).map_err(e)?)); }
            let Some((_, d)) = &dir else { continue };
            let mode = Mode::from_raw_mode(if f.exec { 0o755 } else { 0o644 });
            if let Some(was) = old.as_ref().and_then(|(_, m)| m.files.get(p)).filter(|w| w.hash == f.hash) {
                // Unchanged since we last looked at it.
                if let Ok(s) = rfs::statat(d, name, AtFlags::SYMLINK_NOFOLLOW) {
                    let t = (s.st_mtime as u64).saturating_mul(1_000_000_000).saturating_add(s.st_mtime_nsec);
                    if rfs::FileType::from_raw_mode(s.st_mode).is_file() && s.st_size as u64 == was.size && t == was.mtime && was.mtime != 0 && s.st_nlink == 1 {
                        if (s.st_mode & 0o777) != mode.as_raw_mode() { if let Ok(x) = below(d, name, OFlags::RDONLY | OFlags::NONBLOCK) { let _ = rfs::fchmod(&x, mode); } }
                        if let Some(n) = now.files.get_mut(p) { n.mtime = t; }
                        continue;
                    }
                }
            }
            self.remove(d, name).map_err(e)?;
            let to = rfs::openat(d, name, OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC, mode).map_err(e)?;
            let (mut from, mut to) = (File::open(blob_path(&f.hash)).map_err(io("Stored file"))?, File::from(to));
            if io::copy(&mut from, &mut to).map_err(io("Copying the project"))? != f.size { return Err(int("A stored file is damaged.")); }
            to.set_modified(UNIX_EPOCH + Duration::from_nanos(mtime)).map_err(io("Copying the project"))?;
            if let Some(n) = now.files.get_mut(p) { n.mtime = mtime; }
        }
        Self::store(project, at, &now)
    }
    fn remove_raw(&self, d: &OwnedFd, n: &std::ffi::CStr) -> Io<()> {
        if rfs::unlinkat(d, n, AtFlags::empty()).is_ok() { return Ok(()); }
        let t = self.uniq();
        let _ = rfs::chmodat(d, n, Mode::RWXU, AtFlags::empty());
        rfs::renameat(d, n, &self.trash, &t)?;
        self.burn(t)
    }

    /// The folder of a project; a link in its place is refused.
    fn project(&self, p: &ProjectId) -> Result<OwnedFd> { dir_at(&self.home, "projects").and_then(|d| dir_at(d, &p.0)).map_err(|_| no_project()) }
    /// Makes the folder a job starts in. Unlike `dirs`, it deletes nothing that is in the way.
    fn folder(&self, project: &ProjectId, cwd: &str) -> Result<()> {
        ps_guest::check::project(project)?;
        let mut d = self.project(project)?;
        if cwd.is_empty() { return Ok(()); }
        path::check(cwd)?;
        for c in cwd.split('/') {
            let r = match dir_at(&d, c) {
                Err(Errno::NOENT) => match rfs::mkdirat(&d, c, Mode::from_raw_mode(0o755)) { Ok(()) | Err(Errno::EXIST) => dir_at(&d, c), Err(e) => Err(e) },
                r => r,
            };
            d = r.map_err(|e| match e {
                Errno::NOTDIR | Errno::LOOP => PsError::BadInput(format!("The job cannot start in \"{cwd}\": \"{c}\" is a link or a file, not a folder.")),
                e => io("The folder of the job")(ioe(e)),
            })?;
        }
        Ok(())
    }
    /// A job may have taken the rights of its own files away. Gives them back, so they can be read; tells if there were any.
    fn unlock(&self, root: &OwnedFd) -> Io<bool> {
        let mut any = false;
        let mut todo = vec![String::new()];
        while let Some(rel) = todo.pop() {
            let d = if rel.is_empty() { root.try_clone().map_err(|_| Errno::MFILE)? } else { match below(root, &rel, OFlags::RDONLY | OFlags::DIRECTORY) { Ok(d) => d, Err(_) => continue } };
            for x in rfs::Dir::read_from(&d)? {
                let x = x?;
                let Ok(name) = x.file_name().to_str() else { continue };
                if matches!(name, "." | "..") { continue; }
                let Ok(s) = rfs::statat(&d, name, AtFlags::SYMLINK_NOFOLLOW) else { continue };
                let (kind, need) = (rfs::FileType::from_raw_mode(s.st_mode), if rfs::FileType::from_raw_mode(s.st_mode).is_dir() { 0o700 } else { 0o600 });
                if !kind.is_dir() && !kind.is_file() { continue; }
                if s.st_mode & need != need { any |= rfs::chmodat(&d, name, Mode::from_raw_mode((s.st_mode & 0o777) | need), AtFlags::empty()).is_ok(); }
                let p = if rel.is_empty() { name.to_string() } else { format!("{rel}/{name}") };
                if kind.is_dir() && !path::skipped_dir(name) && path::check(&p).is_ok() { todo.push(p); }
            }
        }
        Ok(any)
    }

    fn manifest(&self, project: &ProjectId) -> Result<Vec<u8>> {
        let _one = self.busy(project)?;
        let rel = format!("projects/{}", project.0);
        let root = self.project(project)?;
        let dir = Path::new("/home").join(&rel);
        let cache = Self::load(project).map(|(at, m)| ScanCache::new(&m, at));
        let mut s = match ps_files::scan(&dir, true, cache.as_ref()) {
            Ok(s) if s.manifest.left_out.is_empty() => s,
            s => if self.unlock(&root).map_err(int)? { ps_files::scan(&dir, true, cache.as_ref())? } else { s? },
        };
        // Keep the content of what changed now, so that it can be sent as it was at this moment.
        let mut gone = vec![];
        for (p, f) in &mut s.manifest.files {
            if self.blobs.has(&f.hash) { continue; }
            match self.keep(&dir.join(p)) {
                Ok((hash, size)) => { if hash != f.hash { (f.hash, f.size, f.mtime) = (hash, size, 0); } }
                Err(PsError::NotFound(_)) => gone.push(p.clone()),
                Err(e) => return Err(e),
            }
        }
        for p in gone { s.manifest.files.remove(&p); }
        Self::store(project, s.at, &s.manifest)?;
        s.manifest.encode()
    }
    /// Like `BlobStore::put_file`, but never waits on a pipe that a job put there meanwhile.
    fn keep(&self, p: &Path) -> Result<(Hash, u64)> {
        let f = rfs::open(p, OFlags::RDONLY | OFlags::NONBLOCK | OFlags::NOFOLLOW | OFlags::CLOEXEC, Mode::empty()).map_err(|_| PsError::NotFound(String::new()))?;
        let f = File::from(f);
        if !f.metadata().map_err(int)?.is_file() { return Err(PsError::NotFound(String::new())); }
        let part = PathBuf::from("/blobs").join(format!("up-{}", self.uniq()));
        let r = (|| {
            let (mut f, mut to, mut h, mut n, mut b) = (f.take(MAX_BLOB), File::create_new(&part)?, blake3::Hasher::new(), 0u64, vec![0u8; 256 << 10]);
            loop { let k = f.read(&mut b)?; if k == 0 { break; } h.update(&b[..k]); to.write_all(&b[..k])?; n += k as u64; }
            let hash = *h.finalize().as_bytes();
            let to = blob_path(&hash);
            if let Some(d) = to.parent() { fs::create_dir_all(d)?; }
            fs::rename(&part, &to)?;
            Ok((hash, n))
        })();
        if r.is_err() { let _ = fs::remove_file(&part); }
        r.map_err(io("Stored file"))
    }

    fn wipe(&self) -> Result<()> {
        let mut bad = None;
        for s in SECRETS {
            let (parent, name) = s.rsplit_once('/').unwrap_or(("", s));
            let d = if parent.is_empty() { self.home.try_clone().map_err(|_| Errno::MFILE) } else { below(&self.home, parent, OFlags::RDONLY | OFlags::DIRECTORY) };
            match d {
                Ok(d) => if let Err(e) = self.remove(&d, name) { bad = Some(e); },
                Err(Errno::NOENT) => {}
                // A link or file where a folder should be: remove it, whatever it points to stays in this space.
                Err(_) => { let first = s.split('/').next().unwrap_or(s); if let Err(e) = self.remove(&self.home, first) { bad = Some(e); } }
            }
        }
        match bad { None => Ok(()), Some(e) => Err(int(format!("Some sign-ins could not be deleted: {e}"))) }
    }
    fn forget(&self, project: &ProjectId) -> Result<()> {
        let _one = self.busy(project)?;
        let _ = fs::remove_file(Self::state(project));
        match below(&self.home, "projects", OFlags::RDONLY | OFlags::DIRECTORY) {
            Ok(d) => self.remove(&d, &project.0).map_err(int),
            Err(Errno::NOENT) => Ok(()),
            Err(_) => self.remove(&self.home, "projects").map_err(int),
        }
    }
    /// Old file contents that no project lists, and temporary files older than three days.
    fn clean(&self) -> Result<u64> {
        let mut keep = BTreeSet::new();
        for e in fs::read_dir("/state").map_err(int)?.flatten() {
            let Some(id) = e.file_name().to_str().map(|s| ProjectId(s.to_string())) else { continue };
            if ps_guest::check::project(&id).is_err() { continue; }
            if let Some((_, m)) = Self::load(&id) { keep.extend(m.files.values().map(|f| f.hash)); }
        }
        let before = free("/");
        self.blobs.prune(&keep)?;
        let tmp = rfs::open("/tmp", DIR, Mode::empty()).map_err(int)?;
        let old = now().saturating_sub(3 * 86400);
        let names: Vec<_> = rfs::Dir::read_from(&tmp).map_err(int)?.flatten().filter(|e| !matches!(e.file_name().to_bytes(), b"." | b".."))
            .filter(|e| rfs::statat(&tmp, e.file_name(), AtFlags::SYMLINK_NOFOLLOW).is_ok_and(|s| (s.st_mtime as u64) < old)).map(|e| e.file_name().to_owned()).collect();
        for n in names { let _ = self.remove_raw(&tmp, &n); }
        self.empty_trash();
        Ok(free("/").saturating_sub(before))
    }
}
fn free(p: &str) -> u64 { rfs::statvfs(p).map_or(0, |s| s.f_bfree * s.f_frsize) }
fn now_ns() -> u64 { SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos() as u64) }
async fn block<T: Send + 'static>(f: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> { tokio::task::spawn_blocking(f).await.map_err(int)? }
