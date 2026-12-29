use crate::{disk, path, FileMeta, Manifest, MAX_FILES, MAX_FILE_BYTES, MAX_TOTAL_BYTES};
use ignore::gitignore::{Gitignore, GitignoreBuilder};
use ps_core::types::{PsError, Result};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Clone, Debug, Default)]
pub struct Scan {
    pub manifest: Manifest,
    pub total_bytes: u64,
    /// The project has password files (also if they were left out).
    pub has_env: bool,
    /// "path: reason", to show; at most 1000.
    pub skipped: Vec<String>,
    /// When the scan started, for the cache (nanoseconds since 1970).
    pub at: u64,
    /// Every file was searched for private keys, for the cache.
    pub no_keys: bool,
}
/// Files whose size and time did not change since the last scan are not read again.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ScanCache { files: BTreeMap<String, FileMeta>, at: u64, #[serde(default)] no_keys: bool }
impl ScanCache {
    /// `at` = `Scan::at` of the scan that made this manifest. It does not tell if private keys were
    /// left out, so a scan without password files reads all files again: use `from(&Scan)` there.
    pub fn new(m: &Manifest, at: u64) -> Self { Self { files: m.files.clone(), at, no_keys: false } }
    fn get(&self, p: &str, size: u64, mtime: u64) -> Option<&FileMeta> {
        // A file written just before or during the last scan may have changed again within the
        // same tick of the clock: read it.
        self.files.get(p).filter(|f| f.size == size && f.mtime == mtime && mtime != 0 && mtime.saturating_add(2_000_000_000) < self.at)
    }
}
impl From<&Scan> for ScanCache { fn from(s: &Scan) -> Self { Self { no_keys: s.no_keys, ..Self::new(&s.manifest, s.at) } } }

/// Ignore rules of a folder and those above it. The deepest rule that says something wins.
pub(crate) struct Rules { here: Gitignore, up: Option<Arc<Rules>> }
impl Rules {
    pub(crate) fn new(dir: &str, text: &[u8], up: Option<Arc<Rules>>) -> Option<Arc<Self>> {
        let mut b = GitignoreBuilder::new(dir);
        let text = String::from_utf8_lossy(text);
        for l in text.trim_start_matches('\u{feff}').lines() { let _ = b.add_line(None, l); }
        // Rules that cannot be read are left out, as Git does.
        b.build().ok().map(|here| Arc::new(Self { here, up }))
    }
    pub(crate) fn says(&self, rel: &str, dir: bool) -> Option<bool> {
        match self.here.matched(rel, dir) {
            ignore::Match::Ignore(_) => Some(true),
            ignore::Match::Whitelist(_) => Some(false),
            ignore::Match::None => self.up.as_ref().and_then(|u| u.says(rel, dir)),
        }
    }
}
fn ignored(r: Option<&Arc<Rules>>, rel: &str, dir: bool) -> bool { r.and_then(|r| r.says(rel, dir)).unwrap_or(false) }

#[cfg(unix)]
fn exec(m: &fs::Metadata, _: &[u8]) -> bool { use std::os::unix::fs::PermissionsExt; m.permissions().mode() & 0o111 != 0 }
#[cfg(not(unix))]
fn exec(_: &fs::Metadata, head: &[u8]) -> bool { head.starts_with(b"#!") || head.starts_with(b"\x7fELF") }

struct Found { rel: String, full: PathBuf, meta: fs::Metadata }

/// Lists a project. Reads `.gitignore` files; leaves out big folders that can be made again,
/// links, and (unless `copy_env`) password files. Changes nothing, also not in the `BlobStore`:
/// put the content there with `BlobStore::put_file` before the job starts, `apply` needs it.
pub fn scan(root: &Path, copy_env: bool, cache: Option<&ScanCache>) -> Result<Scan> {
    let mut out = Scan { at: SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| u64::try_from(d.as_nanos()).unwrap_or(0)), no_keys: !copy_env, ..Default::default() };
    // A file that was allowed before may be a private key, and only its content tells.
    let cache = cache.filter(|c| copy_env || c.no_keys);
    if !fs::metadata(root).is_ok_and(|m| m.is_dir()) { return Err(PsError::NotFound("The project folder is not there".into())); }
    let mut read: Vec<Found> = vec![];
    let mut dirs: Vec<(PathBuf, String, Option<Arc<Rules>>)> = vec![(root.to_path_buf(), String::new(), None)];
    while let Some((full, rel, up)) = dirs.pop() {
        let list = match fs::read_dir(&full).and_then(Iterator::collect::<std::io::Result<Vec<_>>>) {
            Ok(l) => l,
            Err(e) if rel.is_empty() => return Err(disk::say("The project folder")(e)),
            // Its files must not look deleted: without them the answer would be wrong.
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(disk::say(&rel)(e)),
            Err(_) => continue,
        };
        let mut rules = up;
        if list.iter().any(|e| e.file_name() == ".gitignore" && e.file_type().is_ok_and(|t| t.is_file()) && e.metadata().is_ok_and(|m| m.len() < 1 << 20)) {
            if let Ok(text) = fs::read(full.join(".gitignore")) { rules = Rules::new(&rel, &text, rules.clone()).or(rules); }
        }
        let mut names: Vec<(String, fs::DirEntry)> = vec![];
        for e in list {
            match e.file_name().into_string() { Ok(n) => names.push((n, e)), Err(n) => out.skip(&join(&rel, &n.to_string_lossy()), "the name is not normal text") }
        }
        names.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        let mut twins = HashSet::with_capacity(names.len());
        for (name, e) in names {
            let p = join(&rel, &name);
            let Ok(meta) = e.metadata() else { continue }; // just deleted
            let kind = meta.file_type();
            if kind.is_dir() && path::skipped_dir(&name) { continue; }
            if let Err(e) = path::check(&p) { if !ignored(rules.as_ref(), &p, kind.is_dir()) { out.skip(&p, &e.to_string()); } continue; }
            if !twins.insert(path::fold(&name)) { out.leave(p, "another file has the same name with other capital letters"); continue; }
            if kind.is_symlink() { if !ignored(rules.as_ref(), &p, false) { out.leave(p, "it is a link"); } continue; }
            if kind.is_dir() { if !ignored(rules.as_ref(), &p, true) { dirs.push((e.path(), p, rules.clone())); } continue; }
            if !kind.is_file() { continue; }
            if path::secret(&p) {
                out.has_env = true;
                if !copy_env { out.leave(p, "it may hold passwords"); continue; }
            } else if ignored(rules.as_ref(), &p, false) { continue; }
            if meta.len() > MAX_FILE_BYTES { out.leave(p, "it is bigger than 2 GB"); continue; }
            if !copy_env && path::maybe_secret(&p) && meta.len() < 1 << 20 && fs::read(e.path()).map_or(true, |b| path::holds_token(&b)) {
                out.has_env = true;
                out.leave(p, "it may hold passwords");
                continue;
            }
            out.total_bytes += meta.len();
            if read.len() + out.manifest.files.len() >= MAX_FILES { return Err(PsError::BadInput("The project has more than 200,000 files. Add big folders to .gitignore".into())); }
            if out.total_bytes > MAX_TOTAL_BYTES { return Err(PsError::BadInput("The project is bigger than 20 GB. Add big folders to .gitignore".into())); }
            match cache.and_then(|c| c.get(&p, meta.len(), disk::mtime_ns(&meta))) {
                Some(f) => { let mut f = f.clone(); if cfg!(unix) { f.exec = exec(&meta, &[]); } out.manifest.files.insert(p, f); }
                None => read.push(Found { rel: p, full: e.path(), meta }),
            }
        }
    }

    // Read the changed files with a few threads.
    let results = disk::each(&read, |f| disk::hash_file(&f.full));
    for (f, r) in read.iter().zip(results) {
        match r {
            Ok((_, _, head)) if !copy_env && path::is_private_key(&head) => { out.has_env = true; out.total_bytes -= f.meta.len(); out.leave(f.rel.clone(), "it holds a private key"); }
            Ok((_, size, _)) if size > MAX_FILE_BYTES => { out.total_bytes -= f.meta.len(); out.leave(f.rel.clone(), "it is bigger than 2 GB"); }
            Ok((hash, size, head)) => {
                out.total_bytes = out.total_bytes - f.meta.len() + size;
                // Changed while it was read: an old time makes the next scan read it again.
                let mtime = if size == f.meta.len() { disk::mtime_ns(&f.meta) } else { 0 };
                out.manifest.files.insert(f.rel.clone(), FileMeta { hash, size, exec: exec(&f.meta, &head), mtime });
            }
            Err(e) => {
                out.total_bytes -= f.meta.len();
                if e.kind() != std::io::ErrorKind::NotFound { out.leave(f.rel.clone(), "it cannot be read, perhaps it is open in another program"); }
            }
        }
    }
    out.skipped.sort_unstable();
    Ok(out)
}
fn join(dir: &str, name: &str) -> String { if dir.is_empty() { name.to_string() } else { format!("{dir}/{name}") } }
impl Scan {
    fn skip(&mut self, p: &str, why: &str) { if self.skipped.len() < 1000 { self.skipped.push(format!("{p}: {why}")); } }
    fn leave(&mut self, p: String, why: &str) { self.skip(&p, why); self.manifest.left_out.insert(p); }
}
