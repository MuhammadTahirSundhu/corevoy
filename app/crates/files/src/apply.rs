//! Bringing the result of a job into the project. Every changed file is decided on its own, then
//! all new contents are written beside the project, and only then moved in place one by one. An
//! error on the way puts back what was already moved.
use crate::{
    disk::{self, say},
    join, path, scan::Rules, versions::Open, BlobStore, FileMeta, Manifest, Versions,
};
use ps_core::{api::{ChangeKind, Choice, Conflict, FileChange}, types::*};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io,
    path::{Path, PathBuf},
    sync::{atomic::{AtomicUsize, Ordering}, Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

#[derive(Clone, Debug, Default)]
pub struct Applied { pub changes: Vec<FileChange>, pub conflicts: Vec<Conflict>, pub review: Vec<String> }

/// Texts up to this size are shown in a conflict.
const MAX_SHOW: u64 = 1 << 20;
/// Files up to this size are joined and searched.
const MAX_READ: u64 = 8 << 20;
/// With more files than this, single files are not forced to the disk one by one.
const MAX_SYNC: usize = 200;

/// One at a time: two jobs of one project may end together.
static LOCK: Mutex<()> = Mutex::new(());
fn lock() -> MutexGuard<'static, ()> { LOCK.lock().unwrap_or_else(PoisonError::into_inner) }

/// What is on this PC now.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Local { None, File([u8; 32], u64), /** A folder, a link, or behind a link. */ Other }
/// Size and time of a file: tells quickly if someone wrote to it since it was read.
type Mark = Option<(u64, u64)>;
fn mark(p: &Path) -> io::Result<Mark> { Ok(disk::look(p)?.map(|m| if m.is_file() { (m.len(), disk::mtime_ns(&m)) } else { (u64::MAX, 0) })) }
/// Also gives the content if the file is small.
fn read_local(root: &Path, rel: &str) -> Result<(Local, Mark, Option<Vec<u8>>)> {
    let Ok(p) = disk::place(root, rel, false) else { path::check(rel)?; return Ok((Local::Other, None, None)) };
    let m = mark(&p).map_err(say(rel))?;
    let r = match m {
        None => return Ok((Local::None, None, None)),
        Some((u64::MAX, _)) => return Ok((Local::Other, m, None)),
        Some((size, _)) if size <= MAX_READ => disk::retry(|| fs::read(&p)).map(|b| (Local::File(*blake3::hash(&b).as_bytes(), b.len() as u64), m, Some(b))),
        Some(_) => disk::hash_file(&p).map(|(h, size, _)| (Local::File(h, size), m, None)),
    };
    match r { Err(e) if e.kind() == io::ErrorKind::NotFound => Ok((Local::None, None, None)), r => r.map_err(say(rel)) }
}
fn local(root: &Path, rel: &str) -> Result<Local> { read_local(root, rel).map(|x| x.0) }
/// Is there a file with exactly this name? Windows also finds it with other capital letters.
fn has_name(root: &Path, rel: &str) -> bool {
    let Ok(p) = disk::place(root, rel, false) else { return false };
    p.parent().and_then(|d| fs::read_dir(d).ok()).is_some_and(|l| l.flatten().any(|e| Some(e.file_name().as_os_str()) == p.file_name()))
}

/// Half-written files, on the same disk as the project. Removed at the end.
struct Stage { dir: PathBuf, n: AtomicUsize }
impl Stage {
    fn new(root: &Path) -> Result<Self> {
        let top = root.join(path::TMP);
        match disk::look(&top).map_err(say(path::TMP))? {
            Some(m) if m.file_type().is_symlink() || !m.is_dir() => return Err(PsError::NotAllowed(format!("{} in the project is not a normal folder", path::TMP))),
            Some(_) => for e in fs::read_dir(&top).into_iter().flatten().flatten() {
                // Left over from a stop in the middle.
                if e.metadata().ok().and_then(|m| m.modified().ok()).and_then(|t| t.elapsed().ok()).is_some_and(|a| a > Duration::from_secs(3600)) { let _ = fs::remove_dir_all(e.path()); }
            },
            None => fs::create_dir(&top).map_err(say(path::TMP))?,
        }
        let dir = top.join(hex::encode(rand::random::<[u8; 8]>()));
        fs::create_dir(&dir).map_err(say(path::TMP))?;
        Ok(Self { dir, n: AtomicUsize::new(0) })
    }
    /// A new name, and whether to force this file to the disk.
    fn next(&self) -> (PathBuf, bool) { let n = self.n.fetch_add(1, Ordering::Relaxed); (self.dir.join(n.to_string()), n < MAX_SYNC) }
    fn bytes(&self, b: &[u8]) -> Result<PathBuf> {
        let (p, sync) = self.next();
        fs::write(&p, b).map_err(say("A new file"))?;
        if sync { fs::File::options().write(true).open(&p).and_then(|f| f.sync_all()).map_err(say("A new file"))?; }
        Ok(p)
    }
    fn blob(&self, hash: &[u8; 32], from: &BlobStore) -> Result<PathBuf> { let (p, sync) = self.next(); from.copy_to(hash, &p, sync)?; Ok(p) }
}
impl Drop for Stage {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
        if let Some(top) = self.dir.parent() { let _ = fs::remove_dir(top); } // only if empty
    }
}

/// One file to change. `new` None = delete.
struct Step { path: String, /** On Windows the same file, with other capital letters. */ old_name: Option<String>, mine: Local, mark: Mark, /** The old content is in `Versions` already. */ saved: bool, new: Option<(PathBuf, [u8; 32])>, exec: bool, change: FileChange }
enum Decision { Nothing, Do(Box<Step>), Conflict(Box<Conflict>, Open), Review(FileChange) }

struct Job<'a> { root: &'a Path, base: &'a Manifest, theirs: &'a Manifest, blobs: &'a BlobStore, versions: &'a Versions, job: &'a JobId, rules: BTreeMap<String, Arc<Rules>>,
    /** The job deleted so much that the user is asked. */ ask_deletes: bool, /** Folders (folded) that would be a Git folder. */ git: BTreeSet<String> }
/// More deleted files than this, and more than a quarter of what was sent: the user is asked.
const MANY_DELETES: usize = 20;
/// Folders that would work as a Git folder after this result, with what is on the disk already.
/// Git reads the settings of such a folder and runs the programs named there, even on `git status`.
fn git_folders<'a>(root: &Path, theirs: &'a Manifest, changed: impl Iterator<Item = &'a String>) -> BTreeSet<String> {
    let dirs: BTreeMap<String, &str> = changed.flat_map(|p| path::git_places(p)).map(|(d, _)| (path::fold(d), d)).collect();
    if dirs.is_empty() { return BTreeSet::new(); }
    let sent: BTreeSet<(String, String)> = theirs.files.keys().flat_map(|p| path::git_places(p)).map(|(d, n)| (path::fold(d), n)).filter(|(d, _)| dirs.contains_key(d)).collect();
    dirs.into_iter().filter(|(key, dir)| {
        let has = |name: &str| sent.contains(&(key.clone(), path::fold(name)))
            // What cannot be looked at counts as there.
            || disk::place(root, &if dir.is_empty() { name.to_string() } else { format!("{dir}/{name}") }, false).map_or(true, |p| !matches!(disk::look(&p), Ok(None)));
        // `commondir` names another folder for objects, refs and settings.
        has("HEAD") && (has("commondir") || (has("objects") && has("refs")))
    }).map(|(key, _)| key).collect()
}
impl Job<'_> {
    /// Files that the job only started to ignore are not deleted here.
    fn ignored(&self, p: &str) -> bool {
        // Any folder above, or the file itself. The deepest rule that says something wins.
        let ends: Vec<usize> = p.match_indices('/').map(|(i, _)| i).chain([p.len()]).collect();
        ends.iter().any(|&e| {
            let dirs = (0..=e).rev().filter(|&i| i == 0 || (i < e && p.as_bytes()[i] == b'/')).map(|i| &p[..i]);
            dirs.filter_map(|d| self.rules.get(d)).find_map(|r| r.says(&p[..e], e < p.len())) == Some(true)
        })
    }
    /// Not in the result, but that does not mean that the job deleted it.
    fn not_deleted(&self, p: &str) -> bool { self.theirs.left_out.contains(p) || path::secret(p) || p.split('/').any(path::skipped_dir) || self.ignored(p) }
    fn small(&self, f: &FileMeta) -> Result<Option<Vec<u8>>> { if f.size <= MAX_READ { self.blobs.get(&f.hash).map(Some) } else { Ok(None) } }

    fn decide(&self, p: &str, old_name: Option<&str>, stage: &Stage) -> Result<Decision> {
        let (b, t) = (self.base.files.get(old_name.unwrap_or(p)), self.theirs.files.get(p));
        let here = match old_name { Some(o) if !has_name(self.root, p) && local(self.root, o)? != Local::None => o, _ => p };
        let (mine, mark, old) = read_local(self.root, here)?;
        let change = |kind, needs_review, lines: Option<(u32, u32)>| FileChange { path: p.into(), kind, needs_review, added: lines.map(|l| l.0), removed: lines.map(|l| l.1) };
        let conflict = || -> Result<Decision> {
            let show = |b: Vec<u8>| join::text(&b).map(str::to_string);
            let my_text = match mine { Local::File(_, size) if size <= MAX_SHOW => old.clone().and_then(show), _ => None };
            let their_text = match t { Some(t) if t.size <= MAX_SHOW => show(self.blobs.get(&t.hash)?), _ => None };
            // The same conflict found again has the same id.
            let mut h = blake3::Hasher::new();
            for x in [self.versions.project().0.as_bytes(), self.job.0.as_bytes(), p.as_bytes(), t.map_or(&[][..], |t| &t.hash)] { h.update(&(x.len() as u64).to_le_bytes()); h.update(x); }
            let at = disk::unix_secs();
            let c = Conflict { id: h.finalize().to_hex()[..32].to_string(), job: self.job.clone(), project: self.versions.project().clone(), path: p.into(), mine: my_text, theirs: their_text, at };
            Ok(Decision::Conflict(Box::new(c), Open { path: p.into(), job: self.job.clone(), at, theirs: t.map(|t| t.hash), exec: t.is_some_and(|t| t.exec) }))
        };
        let same = |f: Option<&FileMeta>| match (f, mine) { (None, Local::None) => true, (Some(f), Local::File(h, _)) => f.hash == h, _ => false };
        if same(t) && (here == p || t.is_none()) { return Ok(Decision::Nothing); }

        let Some(t) = t else {
            if self.not_deleted(p) { return Ok(Decision::Nothing); }
            if !same(b) { return conflict(); }
            let lines = old.as_deref().and_then(|o| join::count(o, b""));
            if self.ask_deletes || path::needs_review_path(p) { return Ok(Decision::Review(change(ChangeKind::Deleted, true, lines))); }
            return Ok(Decision::Do(Box::new(Step { path: p.into(), old_name: None, mine, mark, saved: false, new: None, exec: false, change: change(ChangeKind::Deleted, false, lines) })));
        };

        // Only big files are judged by their start.
        let new = self.small(t)?;
        let head = match &new { Some(n) => n.clone(), None => self.blobs.head(&t.hash)? };
        let script = t.exec && !b.is_some_and(|b| b.exec) && head.starts_with(b"#!");
        let review = script || if path::is_package_json(p) && !path::needs_review_path(p) {
            // Scripts that were there before are the user's own.
            let own = path::own_scripts(&head);
            // Too big to read whole: nobody writes such a file, so let the user look at it.
            new.is_none() || own.is_none_or(|own| !own.is_empty() && old.as_deref().and_then(path::own_scripts) != Some(own))
        } else { path::needs_review(p, &head) } || p.split('/').any(path::skipped_dir)
            || (!self.git.is_empty() && path::git_places(p).any(|(d, _)| self.git.contains(&path::fold(d))));
        let kind = if mine == Local::None { ChangeKind::Added } else { ChangeKind::Changed };
        let empty: &[u8] = b"";
        let before = if mine == Local::None { Some(empty) } else { old.as_deref() };
        let lines = |n: Option<&[u8]>| before.zip(n).and_then(|(o, n)| join::count(o, n));
        if review { return Ok(Decision::Review(change(kind, true, lines(new.as_deref())))); }

        let step = |new, kind, lines| Ok(Decision::Do(Box::new(Step { path: p.into(), old_name: (here != p).then(|| here.into()), mine, mark, saved: false, new: Some(new), exec: t.exec, change: change(kind, false, lines) })));
        if same(b) { let file = stage.blob(&t.hash, self.blobs)?; return step((file, t.hash), kind, lines(new.as_deref())); }
        // Both changed it.
        if let (Some(b), Some(m), Some(n), Local::File(my_hash, _)) = (b.filter(|b| b.size <= MAX_READ), &old, &new, mine) {
            let base = match self.blobs.get(&b.hash) { Ok(x) => Some(x), Err(PsError::NotFound(_)) => None, Err(e) => return Err(e) };
            if let Some(joined) = base.and_then(|x| join::join(&x, m, n)) {
                let hash = *blake3::hash(&joined).as_bytes();
                if hash == my_hash && here == p { return Ok(Decision::Nothing); }
                // Two harmless sides can make a script together.
                if path::is_package_json(p) && path::own_scripts(&joined).is_none_or(|own| !own.is_empty() && path::own_scripts(m) != Some(own)) { return conflict(); }
                let l = join::count(m, &joined);
                return step((stage.bytes(&joined)?, hash), ChangeKind::Merged, l);
            }
        }
        conflict()
    }
}

/// A step that is done, and how to take it back.
struct Undo { path: String, old_name: Option<String>, old: Option<[u8; 32]>, new: Option<[u8; 32]>, exec: bool }

/// Does one step. Ok(None) = the file changed since the decision: nothing was done, decide again.
fn commit(root: &Path, s: &Step, versions: &Versions, job: Option<&JobId>) -> Result<Option<Undo>> {
    let here = s.old_name.as_deref().unwrap_or(&s.path);
    let from = match disk::place(root, here, false) { Ok(p) => p, Err(_) if s.mine != Local::Other => return Ok(None), Err(e) => return Err(e) };
    let old = match s.mine {
        Local::File(h, _) => Some(h),
        Local::None => None,
        Local::Other => return Err(PsError::NotAllowed(format!("{} is a folder or a link here", s.path))),
    };
    if let (Some(h), false) = (&old, s.saved) {
        // Not kept yet: read it once more, and be sure that it is what was decided on.
        if versions.content().put_file(&from)? != *h { return Ok(None); }
        versions.save_known(vec![(here.into(), *h, exec_now(&from))], versions.content(), job)?;
    }
    if mark(&from).map_err(say(here))? != s.mark { return Ok(None); }
    let to = disk::place(root, &s.path, s.new.is_some())?;
    let undo = Undo { path: s.path.clone(), old_name: s.old_name.clone(), old, new: s.new.as_ref().map(|n| n.1), exec: exec_now(&from) };
    match &s.new {
        Some((file, _)) => {
            if from != to { disk::replace(&from, &to).map_err(say(&s.path))?; }
            let r = disk::set_exec(file, s.exec).and_then(|()| disk::replace(file, &to));
            if let Err(e) = r { if from != to { let _ = disk::replace(&to, &from); } return Err(say(&s.path)(e)); }
        }
        None => disk::remove(&from).map_err(say(&s.path))?,
    }
    Ok(Some(undo))
}
#[cfg(unix)]
fn exec_now(p: &Path) -> bool { use std::os::unix::fs::PermissionsExt; fs::metadata(p).is_ok_and(|m| m.permissions().mode() & 0o111 != 0) }
#[cfg(not(unix))]
fn exec_now(_: &Path) -> bool { false }

fn take_back(root: &Path, done: &[Undo], versions: &Versions, stage: &Stage) -> Vec<String> {
    let mut failed = vec![];
    for u in done.iter().rev() {
        let now = match local(root, &u.path) { Ok(Local::File(h, _)) => Some(h), _ => None };
        if now != u.new { continue; } // changed again by the user: his now
        let back = || -> Result<()> {
            let to = disk::place(root, &u.path, true)?;
            match &u.old {
                Some(h) => {
                    let f = stage.blob(h, versions.content())?;
                    disk::set_exec(&f, u.exec).and_then(|()| disk::replace(&f, &to)).map_err(say(&u.path))?;
                    if let Some(o) = &u.old_name { disk::replace(&to, &disk::place(root, o, true)?).map_err(say(o))?; }
                    Ok(())
                }
                None => disk::remove(&to).map_err(say(&u.path)),
            }
        };
        if back().is_err() { failed.push(u.path.clone()); }
    }
    failed
}
/// Removes the folders above these files if they are empty now.
fn tidy(root: &Path, paths: impl Iterator<Item = String>) {
    let dirs: BTreeSet<String> = paths.flat_map(|p| p.match_indices('/').map(|(i, _)| p[..i].to_string()).collect::<Vec<_>>()).collect();
    for d in dirs.iter().rev() { if let Ok(p) = disk::place(root, d, false) { if disk::look(&p).is_ok_and(|m| m.is_some_and(|m| m.is_dir())) { let _ = fs::remove_dir(p); } } }
}

/// Brings the changes between `base` (what was sent) and `theirs` (after the job) into `root`.
///
/// `blobs` must hold the content of `base` (put there when it was sent) and all changed files of
/// `theirs`. A file that only the job changed is taken; if both sides changed it, the lines are
/// joined; what cannot be joined becomes a conflict and stays as it is here. Programs, hooks and
/// similar, and all deletes if there are very many, are only listed in `review` (see
/// `accept_review`). The old content goes to `versions` first. On an error nothing is changed. Doing it twice changes nothing the second time.
pub fn apply(root: &Path, base: &Manifest, theirs: &Manifest, blobs: &BlobStore, versions: &Versions, job: &JobId) -> Result<Applied> {
    base.check()?;
    theirs.check()?;
    let _l = lock();
    if !fs::metadata(root).is_ok_and(|m| m.is_dir()) { return Err(PsError::NotFound("The project folder is not there".into())); }

    let differs = |p: &String| base.files.get(p).map(|f| f.hash) != theirs.files.get(p).map(|f| f.hash);
    let gone: BTreeMap<String, &String> = base.files.keys().filter(|p| !theirs.files.contains_key(*p)).map(|p| (path::fold(p), p)).collect();
    // Same file with other capital letters: one step, not "delete" and "add".
    let renamed: BTreeMap<&String, &String> = if gone.is_empty() { BTreeMap::new() } else { theirs.files.keys().filter(|p| !base.files.contains_key(*p)).filter_map(|p| gone.get(&path::fold(p)).map(|old| (p, *old))).collect() };
    let old_names: BTreeSet<&String> = renamed.values().copied().collect();
    let todo: BTreeSet<&String> = base.files.keys().chain(theirs.files.keys()).filter(|p| differs(p) && !old_names.contains(p)).collect();
    // Everything must be here before anything changes.
    for p in &todo { if let Some(t) = theirs.files.get(*p) { if blobs.len_of(&t.hash) != Some(t.size) { return Err(PsError::NotFound(format!("The content of {p} has not arrived"))); } } }

    let mut rules: BTreeMap<String, Arc<Rules>> = BTreeMap::new();
    for (p, f) in theirs.files.iter().filter(|(p, f)| (*p == ".gitignore" || p.ends_with("/.gitignore")) && f.size < 1 << 20 && differs(p)) {
        let dir = p.strip_suffix(".gitignore").unwrap_or("").trim_end_matches('/');
        if let Some(r) = Rules::new(dir, &blobs.get(&f.hash)?, None) { rules.insert(dir.into(), r); }
    }
    let git = git_folders(root, theirs, todo.iter().copied().filter(|p| theirs.files.contains_key(*p)));
    let mut j = Job { root, base, theirs, blobs, versions, job, rules, ask_deletes: false, git };
    // Counted from the lists, not from the disk: doing it again after a few answers asks again.
    let deleted = gone.values().filter(|p| !old_names.contains(*p) && !j.not_deleted(p)).count();
    j.ask_deletes = deleted > MANY_DELETES && deleted * 4 > base.files.len();

    let mut out = Applied::default();
    if todo.is_empty() { return Ok(out); }
    let stage = Stage::new(root)?;
    let mut steps = vec![];
    let note = |d: Decision, out: &mut Applied| -> Result<Option<Box<Step>>> {
        match d {
            Decision::Nothing => {}
            Decision::Do(s) => return Ok(Some(s)),
            Decision::Review(c) => { out.review.push(c.path.clone()); out.changes.push(c); }
            Decision::Conflict(c, o) => {
                versions.put_conflict(&c.id, &o, blobs)?;
                out.changes.push(FileChange { path: c.path.clone(), kind: ChangeKind::Conflict, needs_review: false, added: None, removed: None });
                out.conflicts.push(*c);
            }
        }
        Ok(None)
    };
    let todo: Vec<&String> = todo.into_iter().collect();
    for d in disk::each(&todo, |p| j.decide(p, renamed.get(p).map(|s| s.as_str()), &stage)) { if let Some(s) = note(d?, &mut out)? { steps.push(s); } }
    // Deletes first: a new file may need the place of a folder, or the other way round.
    steps.sort_by_key(|s| s.new.is_some());
    // Find files that are open elsewhere before the first change.
    let here = |s: &Step| s.old_name.clone().unwrap_or_else(|| s.path.clone());
    for r in disk::each(&steps, |s| if s.mine == Local::None { Ok(()) } else { disk::probe(&disk::place(root, &here(s), false)?).map_err(say(&here(s))) }) { r?; }
    // Keep all old contents at once. What was sent is in `blobs` already and needs no reading.
    let mut keep = vec![];
    for s in &mut steps {
        if let Local::File(h, size) = s.mine { if blobs.len_of(&h) == Some(size) { s.saved = true; keep.push((here(s), h, exec_now(&root.join(here(s))))); } }
    }
    versions.save_known(keep, blobs, Some(job))?;

    let mut done: Vec<Undo> = vec![];
    let run = |done: &mut Vec<Undo>, stage: &Stage, out: &mut Applied| -> Result<()> {
        let mut tidied = false;
        for s in steps {
            if s.new.is_some() && !tidied { tidy(root, done.iter().map(|u| u.path.clone())); tidied = true; }
            let mut step = Some(s);
            let mut tries = 0;
            while let Some(s) = step {
                if let Some(u) = commit(root, &s, versions, Some(job))? { done.push(u); out.changes.push(s.change); break; }
                tries += 1;
                if tries > 5 { return Err(PsError::NotReady(format!("{} changes all the time. Try again later", s.path))); }
                step = note(j.decide(&s.path, renamed.get(&s.path).map(|s| s.as_str()), stage)?, out)?;
            }
        }
        Ok(())
    };
    if let Err(e) = run(&mut done, &stage, &mut out) {
        let failed = take_back(root, &done, versions, &stage);
        tidy(root, done.iter().map(|u| u.path.clone()));
        if failed.is_empty() { return Err(e); }
        return Err(PsError::Internal(format!("{e}. These files could not be put back, their old versions are kept: {}", failed.join(", "))));
    }
    tidy(root, done.iter().filter(|u| u.new.is_none()).map(|u| u.path.clone()));
    out.changes.sort_by(|a, b| a.path.cmp(&b.path));
    out.conflicts.sort_by(|a, b| a.path.cmp(&b.path));
    out.review.sort_unstable();
    Ok(out)
}

/// The one safe writer for single files: keeps the old content, then replaces it in one step.
fn write_one(root: &Path, rel: &str, new: Option<([u8; 32], bool, &BlobStore)>, versions: &Versions, job: Option<&JobId>) -> Result<()> {
    let _l = lock();
    path::check(rel)?;
    let stage = Stage::new(root)?;
    let hash = new.as_ref().map(|n| n.0);
    let mut step = Step { path: rel.into(), old_name: None, mine: Local::None, mark: None, saved: false, exec: new.as_ref().is_some_and(|n| n.1), change: FileChange { path: rel.into(), kind: ChangeKind::Changed, needs_review: false, added: None, removed: None },
        new: match new { Some((h, _, from)) => Some((stage.blob(&h, from)?, h)), None => None } };
    for _ in 0..5 {
        (step.mine, step.mark, _) = read_local(root, rel)?;
        match step.mine { Local::File(h, _) if Some(h) == hash => return Ok(()), Local::None if hash.is_none() => return Ok(()), _ => {} }
        if commit(root, &step, versions, job)?.is_some() { if hash.is_none() { tidy(root, [rel.to_string()].into_iter()); } return Ok(()); }
    }
    Err(PsError::NotReady(format!("{rel} changes all the time. Try again later")))
}
pub(crate) fn put_back(root: &Path, rel: &str, hash: &[u8; 32], exec: bool, versions: &Versions) -> Result<()> { write_one(root, rel, Some((*hash, exec, versions.content())), versions, None) }

/// The user looked at a file from `Applied::review` and wants it. `file` = its entry in `theirs`,
/// None = the job deleted it. The content here now is kept as an old version.
pub fn accept_review(root: &Path, rel: &str, file: Option<&FileMeta>, blobs: &BlobStore, versions: &Versions, job: &JobId) -> Result<()> {
    write_one(root, rel, file.map(|f| (f.hash, f.exec, blobs)), versions, Some(job))
}

/// Ends a conflict. Mine: the file here stays, the other one is kept as an old version. Theirs:
/// the other way round. Both: the other one is written beside it as "name (other PC).ext".
pub fn resolve(root: &Path, conflict: &Conflict, choice: Choice, blobs: &BlobStore, versions: &Versions) -> Result<()> {
    let versions = &versions.of(&conflict.project);
    let c = versions.conflict(&conflict.id).ok_or_else(|| PsError::NotFound("This conflict is not open any more".into()))?;
    let from = if c.theirs.is_some_and(|h| versions.content().has(&h)) { versions.content() } else { blobs };
    match (choice, c.theirs) {
        (Choice::Theirs, t) => write_one(root, &c.path, t.map(|h| (h, c.exec, from)), versions, Some(&c.job))?,
        (Choice::Mine, Some(h)) => { versions.save_known(vec![(c.path.clone(), h, c.exec)], from, Some(&c.job))?; }
        (Choice::Both, Some(h)) => {
            let to = free_name(root, &c.path)?;
            write_one(root, &to, Some((h, c.exec, from)), versions, Some(&c.job))?;
        }
        (_, None) => {}
    }
    versions.drop_conflict(&conflict.id);
    Ok(())
}
fn free_name(root: &Path, rel: &str) -> Result<String> {
    let (dir, name) = rel.rsplit_once('/').map_or(("", rel), |(d, n)| (&rel[..=d.len()], n));
    let (stem, ext) = match name.rfind('.') { Some(i) if i > 0 => name.split_at(i), _ => (name, "") };
    for n in 1..1000 {
        let p = if n == 1 { format!("{dir}{stem} (other PC){ext}") } else { format!("{dir}{stem} (other PC {n}){ext}") };
        if local(root, &p)? == Local::None { return Ok(p); }
    }
    Err(PsError::BadInput(format!("There are too many copies of {rel}")))
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
