use crate::{disk::{self, say}, BlobStore};
use ps_core::{api::FileVersion, types::*};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::{collections::{BTreeMap, BTreeSet}, fs, io::Write, path::{Path, PathBuf}, sync::{Mutex, MutexGuard, PoisonError}, time::Duration};

/// Old contents of files, kept before every overwrite or delete. `open(dir).of(&project)` belongs
/// to one project: give that one to `apply`, `resolve` and `accept_review`.
#[derive(Clone, Debug)]
pub struct Versions { dir: PathBuf, project: ProjectId, blobs: BlobStore }
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Saved { id: String, project: ProjectId, path: String, at: Time, size: u64, job: Option<JobId>, hash: [u8; 32], exec: bool }
/// What `resolve` needs to know about a conflict.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Open { pub path: String, pub job: JobId, pub at: Time, /** None = deleted. */ pub theirs: Option<[u8; 32]>, pub exec: bool }

/// Saving and pruning must not cross: a content could go just before its entry is written.
static LOCK: Mutex<()> = Mutex::new(());
fn lock() -> MutexGuard<'static, ()> { LOCK.lock().unwrap_or_else(PoisonError::into_inner) }
const NAME: &str = "List of old versions";
fn good_id(id: &str) -> bool { id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit()) }
/// Versions saved together are in one file; the first part of their ids is its name.
const BATCH: usize = 24;
fn write_json(to: &Path, v: &impl Serialize) -> Result<()> {
    let dir = to.parent().unwrap_or(to);
    fs::create_dir_all(dir).map_err(say(NAME))?;
    let mut t = tempfile::NamedTempFile::new_in(dir).map_err(say(NAME))?;
    let b = serde_json::to_vec(v).map_err(|e| PsError::Internal(format!("{NAME}: {e}")))?;
    t.write_all(&b).and_then(|()| t.as_file().sync_data()).map_err(say(NAME))?;
    disk::replace(&t.into_temp_path(), to).map_err(say(NAME))
}
fn read_json<T: DeserializeOwned>(p: &Path) -> Option<T> { serde_json::from_slice(&disk::retry(|| fs::read(p)).ok()?).ok() }
fn all<T: DeserializeOwned>(dir: &Path) -> Vec<T> {
    fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "json")).filter_map(|p| read_json(&p)).collect()
}

impl Versions {
    pub fn open(dir: impl AsRef<Path>) -> Result<Self> {
        let dir = dir.as_ref().to_path_buf();
        Ok(Self { blobs: BlobStore::open(dir.join("content"))?, dir, project: ProjectId(String::new()) })
    }
    pub fn of(&self, project: &ProjectId) -> Self { Self { project: project.clone(), ..self.clone() } }
    pub(crate) fn project(&self) -> &ProjectId { &self.project }
    pub(crate) fn content(&self) -> &BlobStore { &self.blobs }
    /// The project id is not trusted as a folder name.
    fn list_dir(&self, p: &ProjectId) -> PathBuf { self.dir.join("list").join(&blake3::hash(p.0.as_bytes()).to_hex()[..32]) }

    /// Newest first.
    pub fn list(&self, project: &ProjectId) -> Result<Vec<FileVersion>> {
        let mut v: Vec<Saved> = all::<Vec<Saved>>(&self.list_dir(project)).concat();
        v.sort_unstable_by(|a, b| b.id.cmp(&a.id));
        Ok(v.into_iter().map(|s| FileVersion { id: s.id, path: s.path, at: s.at, size: s.size, job: s.job }).collect())
    }
    /// Keeps the file as it is on disk now. None = there is no such file.
    pub fn save(&self, root: &Path, rel: &str, job: Option<&JobId>) -> Result<Option<String>> {
        let p = disk::place(root, rel, false)?;
        if !disk::look(&p).map_err(say(rel))?.is_some_and(|m| m.is_file()) { return Ok(None); }
        let _l = lock();
        let hash = self.blobs.put_file(&p)?;
        self.add(vec![(rel.into(), hash, false)], job).map(|mut v| v.pop())
    }
    /// Keeps contents that are in `from` or here already, all in one step.
    pub(crate) fn save_known(&self, files: Vec<(String, [u8; 32], bool)>, from: &BlobStore, job: Option<&JobId>) -> Result<()> {
        let _l = lock();
        for r in disk::each(&files, |f| self.blobs.link_from(&f.1, from)) { r?; }
        self.add(files, job).map(|_| ())
    }
    fn add(&self, files: Vec<(String, [u8; 32], bool)>, job: Option<&JobId>) -> Result<Vec<String>> {
        // Sorted by time; the counter keeps the order within one millisecond.
        static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        if files.is_empty() { return Ok(vec![]); }
        let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64);
        let batch = format!("{ms:012x}{:04x}{:08x}", N.fetch_add(1, std::sync::atomic::Ordering::Relaxed) & 0xffff, rand::random::<u32>());
        let list: Vec<Saved> = files.into_iter().enumerate().map(|(i, (path, hash, exec))| Saved {
            id: format!("{batch}{i:08x}"), project: self.project.clone(), path, at: ms / 1000, size: self.blobs.len_of(&hash).unwrap_or(0), job: job.cloned(), hash, exec,
        }).collect();
        write_json(&self.batch_file(&self.project, &batch), &list)?;
        Ok(list.into_iter().map(|s| s.id).collect())
    }
    fn batch_file(&self, p: &ProjectId, batch: &str) -> PathBuf { self.list_dir(p).join(format!("{batch}.json")) }
    /// Puts an old version back. What is there now is kept as a version first.
    pub fn restore(&self, id: &str, root: &Path) -> Result<()> {
        let gone = || PsError::NotFound("This version is not there any more".into());
        if !good_id(id) { return Err(gone()); }
        let s: Saved = fs::read_dir(self.dir.join("list")).into_iter().flatten().flatten()
            .find_map(|d| read_json::<Vec<Saved>>(&d.path().join(format!("{}.json", &id[..BATCH]))))
            .and_then(|l| l.into_iter().find(|s| s.id == id)).ok_or_else(gone)?;
        crate::apply::put_back(root, &s.path, &s.hash, s.exec, &self.of(&s.project))
    }

    fn conflict_file(&self, id: &str) -> PathBuf { self.dir.join("conflicts").join(format!("{id}.json")) }
    pub(crate) fn put_conflict(&self, id: &str, c: &Open, from: &BlobStore) -> Result<()> {
        let _l = lock();
        if let Some(h) = &c.theirs { self.blobs.link_from(h, from)?; }
        write_json(&self.conflict_file(id), c)
    }
    pub(crate) fn conflict(&self, id: &str) -> Option<Open> { if good_id(id) { read_json(&self.conflict_file(id)) } else { None } }
    pub(crate) fn drop_conflict(&self, id: &str) { if good_id(id) { let _ = disk::remove(&self.conflict_file(id)); } }

    /// Bytes of all old versions.
    pub fn size(&self) -> u64 { self.blobs.size() }
    /// Deletes versions older than `days`, then the oldest until at most `max_mb` (10^6 bytes) are
    /// left. The content of open conflicts stays, and versions of the jobs in `keep` are only deleted
    /// by age, never for their size. Gives the freed bytes.
    pub fn prune(&self, days: u32, max_mb: u64, keep: &BTreeSet<JobId>) -> Result<u64> {
        let _l = lock();
        let mut v: Vec<Saved> = fs::read_dir(self.dir.join("list")).into_iter().flatten().flatten().flat_map(|d| all::<Vec<Saved>>(&d.path())).flatten().collect();
        v.sort_unstable_by(|a, b| b.id.cmp(&a.id));
        let oldest = disk::unix_secs().saturating_sub(u64::from(days) * 86_400);
        let max = max_mb.saturating_mul(1_000_000);
        let mut hashes: BTreeSet<[u8; 32]> = all::<Open>(&self.dir.join("conflicts")).into_iter().filter_map(|c| c.theirs).collect();
        let (mut used, mut full) = (0u64, false);
        let mut batches: BTreeMap<(ProjectId, String), (Vec<Saved>, bool)> = BTreeMap::new();
        for s in v {
            let more = if hashes.contains(&s.hash) { 0 } else { s.size };
            full |= used.saturating_add(more) > max;
            let b = batches.entry((s.project.clone(), s.id[..BATCH.min(s.id.len())].to_string())).or_default();
            if s.at < oldest || (full && !s.job.as_ref().is_some_and(|j| keep.contains(j))) { b.1 = true; continue; }
            used += more;
            hashes.insert(s.hash);
            b.0.push(s);
        }
        for ((project, batch), (left, _)) in batches.into_iter().filter(|(_, b)| b.1) {
            let f = self.batch_file(&project, &batch);
            if left.is_empty() { disk::remove(&f).map_err(say(NAME))?; } else { write_json(&f, &left)?; }
        }
        Ok(self.blobs.prune_older(&hashes, Duration::ZERO))
    }
}
