use crate::disk::{self, say};
use ps_core::types::{PsError, Result};
use std::{
    collections::BTreeSet,
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

/// File contents by blake3 hash. Safe to use from many threads.
#[derive(Clone, Debug)]
pub struct BlobStore { dir: PathBuf }
const NAME: &str = "Stored file";
/// `prune` leaves newer blobs alone: they may belong to a job that is just starting.
const YOUNG: Duration = Duration::from_secs(600);

impl BlobStore {
    pub fn open(dir: impl AsRef<Path>) -> Result<Self> {
        let dir = dir.as_ref().to_path_buf();
        fs::create_dir_all(&dir).map_err(say("Folder for stored files"))?;
        Ok(Self { dir })
    }
    fn file(&self, hash: &[u8; 32]) -> PathBuf { let h = hex::encode(hash); self.dir.join(&h[..2]).join(&h[2..]) }
    pub fn has(&self, hash: &[u8; 32]) -> bool { self.len_of(hash).is_some() }
    pub fn len_of(&self, hash: &[u8; 32]) -> Option<u64> { fs::metadata(self.file(hash)).ok().filter(fs::Metadata::is_file).map(|m| m.len()) }
    pub fn put(&self, bytes: &[u8]) -> Result<[u8; 32]> {
        let hash = *blake3::hash(bytes).as_bytes();
        if self.keep(&hash, bytes.len() as u64) { return Ok(hash); }
        let mut t = self.temp()?;
        t.write_all(bytes).map_err(say(NAME))?;
        self.finish(t, &hash, bytes.len() as u64)?;
        Ok(hash)
    }
    /// For bytes from another PC: refuses them if the hash is wrong.
    pub fn put_checked(&self, hash: &[u8; 32], bytes: &[u8]) -> Result<()> {
        if blake3::hash(bytes) != blake3::Hash::from_bytes(*hash) { return Err(PsError::BadInput("The content of a file does not match its hash".into())); }
        self.put(bytes).map(|_| ())
    }
    /// Stores a file from disk without holding it in memory. Gives the hash of what was read.
    pub fn put_file(&self, from: &Path) -> Result<[u8; 32]> {
        let f = disk::retry(|| File::open(from)).map_err(say(NAME))?;
        let mut t = self.temp()?;
        let (hash, size, _) = disk::read_all(f, |b| t.write_all(b)).map_err(say(NAME))?;
        if !self.keep(&hash, size) { self.finish(t, &hash, size)?; }
        Ok(hash)
    }
    /// Checks the hash again, so a damaged disk or a changed store never reaches a project.
    pub fn get(&self, hash: &[u8; 32]) -> Result<Vec<u8>> {
        let b = disk::retry(|| fs::read(self.file(hash))).map_err(Self::missing)?;
        if blake3::hash(&b) != blake3::Hash::from_bytes(*hash) { return Err(self.damaged(hash)); }
        Ok(b)
    }
    /// Writes a blob to a new file, checking the hash on the way.
    pub(crate) fn copy_to(&self, hash: &[u8; 32], to: &Path, sync: bool) -> Result<()> {
        let from = disk::retry(|| File::open(self.file(hash))).map_err(Self::missing)?;
        let mut out = File::create_new(to).map_err(say(NAME))?;
        let (got, _, _) = disk::read_all(from, |b| out.write_all(b)).map_err(say(NAME))?;
        if got != *hash { return Err(self.damaged(hash)); }
        if sync { out.sync_all().map_err(say(NAME))?; }
        Ok(())
    }
    /// The first 64 KiB, not checked: only to judge what kind of file it is.
    pub(crate) fn head(&self, hash: &[u8; 32]) -> Result<Vec<u8>> {
        let mut b = vec![];
        File::open(self.file(hash)).and_then(|f| f.take(64 << 10).read_to_end(&mut b)).map_err(Self::missing)?;
        Ok(b)
    }
    /// Takes over a content from another store on the same disk without copying it, if possible.
    pub(crate) fn link_from(&self, hash: &[u8; 32], from: &BlobStore) -> Result<()> {
        if self.has(hash) { return Ok(()); }
        let to = self.file(hash);
        if let Some(d) = to.parent() { fs::create_dir_all(d).map_err(say(NAME))?; }
        if fs::hard_link(from.file(hash), &to).is_ok() || self.has(hash) { return Ok(()); }
        self.put_checked(hash, &from.get(hash)?)
    }
    fn missing(e: std::io::Error) -> PsError { if e.kind() == std::io::ErrorKind::NotFound { PsError::NotFound("The content of a file is missing".into()) } else { say(NAME)(e) } }
    fn damaged(&self, hash: &[u8; 32]) -> PsError {
        // Removed, so that it can be fetched again.
        let _ = disk::remove(&self.file(hash));
        PsError::Internal("A stored file is damaged".into())
    }
    fn temp(&self) -> Result<tempfile::NamedTempFile> { tempfile::Builder::new().prefix("new-").tempfile_in(&self.dir).map_err(say(NAME)) }
    /// True if it is there already; marks it as just used.
    fn keep(&self, hash: &[u8; 32], size: u64) -> bool {
        if self.len_of(hash) != Some(size) { return false; }
        if let Ok(f) = File::options().write(true).open(self.file(hash)) { let _ = f.set_modified(SystemTime::now()); }
        true
    }
    fn finish(&self, t: tempfile::NamedTempFile, hash: &[u8; 32], size: u64) -> Result<()> {
        let to = self.file(hash);
        if let Some(d) = to.parent() { fs::create_dir_all(d).map_err(say(NAME))?; }
        let from = t.into_temp_path();
        // Two threads may store the same content at once: either result is right.
        match disk::replace(&from, &to) { Err(_) if self.len_of(hash) == Some(size) => Ok(()), r => r.map_err(say(NAME)) }
    }
    fn each(&self, mut f: impl FnMut(&Path, Option<[u8; 32]>, &fs::Metadata)) {
        for d in fs::read_dir(&self.dir).into_iter().flatten().flatten() {
            let Ok(m) = d.metadata() else { continue };
            // Left over from a stop in the middle of writing.
            if m.is_file() { f(&d.path(), None, &m); continue; }
            for e in fs::read_dir(d.path()).into_iter().flatten().flatten() {
                let mut h = [0u8; 32];
                let name = format!("{}{}", d.file_name().to_string_lossy(), e.file_name().to_string_lossy());
                if let (Ok(()), Ok(m)) = (hex::decode_to_slice(name, &mut h), e.metadata()) { f(&e.path(), Some(h), &m); }
            }
        }
    }
    /// Bytes of everything stored.
    pub fn size(&self) -> u64 { let mut n = 0; self.each(|_, _, m| n += m.len()); n }
    /// Deletes what is not in `keep` and older than ten minutes. Gives the freed bytes.
    pub fn prune(&self, keep: &BTreeSet<[u8; 32]>) -> Result<u64> { Ok(self.prune_older(keep, YOUNG)) }
    pub(crate) fn prune_older(&self, keep: &BTreeSet<[u8; 32]>, age: Duration) -> u64 {
        let mut freed = 0;
        self.each(|p, h, m| {
            let old = m.modified().ok().and_then(|t| t.elapsed().ok()).is_some_and(|e| e >= age);
            if old && h.is_none_or(|h| !keep.contains(&h)) && fs::remove_file(p).is_ok() { freed += m.len(); }
        });
        freed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn store() {
        let d = tempfile::tempdir().unwrap();
        let b = BlobStore::open(d.path().join("x/y")).unwrap();
        let h = b.put(b"hello").unwrap();
        assert_eq!((h, b.get(&h).unwrap(), b.has(&h), b.len_of(&h)), (*blake3::hash(b"hello").as_bytes(), b"hello".to_vec(), true, Some(5)));
        assert_eq!(b.put(b"hello").unwrap(), h);
        assert!(b.put_checked(&h, b"other").is_err());
        assert!(matches!(b.get(&[0; 32]), Err(PsError::NotFound(_))));
        let e = b.put(b"").unwrap();
        assert_eq!(b.get(&e).unwrap(), b"");
        let f = d.path().join("f");
        fs::write(&f, vec![7u8; 300_000]).unwrap();
        let big = b.put_file(&f).unwrap();
        assert_eq!((b.get(&big).unwrap().len(), b.size()), (300_000, 300_005));
        assert_eq!(b.prune(&BTreeSet::new()).unwrap(), 0); // all young
        assert_eq!(b.prune_older(&BTreeSet::from([h]), Duration::ZERO), 300_000);
        assert!(b.has(&h) && !b.has(&big));
        // Damaged on disk: never given out.
        fs::write(b.file(&h), b"hellx").unwrap();
        assert!(matches!(b.get(&h), Err(PsError::Internal(_))));
        assert!(!b.has(&h));
    }
    #[test]
    fn many_threads_same_content() {
        let d = tempfile::tempdir().unwrap();
        let b = BlobStore::open(d.path()).unwrap();
        std::thread::scope(|s| for t in 0..8u8 { let b = &b; s.spawn(move || for i in 0..30u8 { let v = vec![i; 1000]; let h = if t % 2 == 0 { b.put(&v).unwrap() } else { let h = *blake3::hash(&v).as_bytes(); b.put_checked(&h, &v).unwrap(); h }; assert_eq!(b.get(&h).unwrap(), v); }); });
        assert_eq!(b.size(), 30_000);
    }
}
