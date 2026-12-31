//! Files of this PC for direct use: looking into folders, and new files that never replace
//! another one unless the person said so.
use ps_core::{
    api::{DirectFolder, DirectItem},
    types::*,
};
use std::{
    io::ErrorKind,
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};
use tempfile::NamedTempFile;

/// An answer must fit into one message.
const MAX_LIST: usize = 600 * 1024;

pub fn home() -> Result<PathBuf> {
    let var = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    std::env::var_os(var).map(PathBuf::from).filter(|p| p.is_absolute()).ok_or_else(|| PsError::Internal("The home folder is not known".into()))
}
/// `None` = home. Only whole paths, so nothing depends on where this program was started.
pub fn whole(path: Option<&str>) -> Result<PathBuf> {
    let Some(p) = path else { return home() };
    let p = PathBuf::from(p);
    if !p.is_absolute() {
        return Err(PsError::BadInput("Please give the whole path".into()));
    }
    std::path::absolute(&p).map_err(|e| read_err(&p, &e))
}
fn read_err(p: &Path, e: &std::io::Error) -> PsError {
    let p = p.display();
    match e.kind() {
        ErrorKind::NotFound => PsError::NotFound(format!("{p} does not exist")),
        ErrorKind::PermissionDenied => PsError::NotAllowed(format!("{p} may not be opened by this account")),
        _ => PsError::Internal(format!("{p} cannot be read: {e}")),
    }
}
fn write_err(p: &Path, e: &std::io::Error) -> PsError {
    let p = p.display();
    match e.kind() {
        ErrorKind::PermissionDenied => PsError::NotAllowed(format!("This account may not write into {p}")),
        ErrorKind::StorageFull => PsError::NoRoom(format!("The disk of {p} is full")),
        _ => PsError::Internal(format!("The file cannot be saved in {p}: {e}")),
    }
}

/// Hidden system files, which Windows itself never shows.
#[cfg(windows)]
fn hidden(m: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    m.file_attributes() & 6 == 6
}
#[cfg(unix)]
fn hidden(_: &std::fs::Metadata) -> bool {
    false
}

pub fn list(path: Option<&str>) -> Result<DirectFolder> {
    let disks = crate::os::disks();
    if path == Some("") && !disks.is_empty() {
        let items = disks.into_iter().map(|d| DirectItem { name: d.clone(), path: d, folder: true, size: 0, changed: None }).collect();
        return Ok(DirectFolder { path: String::new(), up: None, items, more: false });
    }
    let dir = whole(path.map(|p| if p.is_empty() { "/" } else { p }))?;
    let mut items: Vec<DirectItem> = std::fs::read_dir(&dir)
        .map_err(|e| read_err(&dir, &e))?
        .flatten()
        .filter_map(|e| {
            if e.metadata().is_ok_and(|m| hidden(&m)) {
                return None;
            }
            // Follows links. What leads nowhere is not shown.
            let m = std::fs::metadata(e.path()).ok()?;
            let changed = m.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_secs());
            Some(DirectItem { name: e.file_name().to_str()?.into(), path: e.path().to_str()?.into(), folder: m.is_dir(), size: if m.is_file() { m.len() } else { 0 }, changed })
        })
        .collect();
    items.sort_by_cached_key(|i| (!i.folder, i.name.to_lowercase()));
    let (mut room, all) = (MAX_LIST, items.len());
    items.retain(|i| {
        let need = i.name.len() + i.path.len() + 40;
        let fits = room >= need;
        room = if fits { room - need } else { 0 };
        fits
    });
    let up = match dir.parent() {
        Some(p) => Some(p.to_string_lossy().into_owned()),
        None if !disks.is_empty() => Some(String::new()),
        None => None,
    };
    Ok(DirectFolder { path: dir.to_string_lossy().into_owned(), up, more: items.len() < all, items })
}

/// Opens a normal file: no folder, no device, no pipe that would wait forever.
pub fn open(path: &str) -> Result<(PathBuf, std::fs::File, u64)> {
    let p = whole(Some(path))?;
    let normal = |m: &std::fs::Metadata| if m.is_file() { Ok(()) } else { Err(PsError::BadInput(format!("{} is not a file", p.display()))) };
    normal(&std::fs::metadata(&p).map_err(|e| read_err(&p, &e))?)?;
    let f = std::fs::File::open(&p).map_err(|e| read_err(&p, &e))?;
    let m = f.metadata().map_err(|e| read_err(&p, &e))?;
    normal(&m)?;
    Ok((p, f, m.len()))
}

const BAD: &[char] = &['<', '>', ':', '"', '/', '\\', '|', '?', '*'];
fn device(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or("").trim_end().to_ascii_uppercase();
    let numbered = |p: &str| stem.strip_prefix(p).is_some_and(|n| matches!(n, "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"));
    matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$") || numbered("COM") || numbered("LPT")
}
/// A name that means exactly one file in one folder on this PC.
fn good_name(name: &str) -> bool {
    let bad = if cfg!(windows) {
        name.contains(BAD) || name.chars().any(|c| (c as u32) < 32) || name.ends_with(['.', ' ']) || device(name)
    } else {
        name.contains(['/', '\0'])
    };
    !bad && !matches!(name, "" | "." | "..") && name.len() <= 255
}
/// The file name in a path of another PC, made fit for this one.
pub fn local_name(path: &str, from_windows: bool) -> String {
    let last = path.rsplit(|c| c == '/' || (from_windows && c == '\\')).next().unwrap_or("");
    if good_name(last) {
        return last.into();
    }
    let s: String = last.chars().map(|c| if BAD.contains(&c) || (c as u32) < 32 { '_' } else { c }).take(60).collect();
    let s = s.trim_end_matches(['.', ' ']);
    let s = if device(s) { format!("_{s}") } else { s.to_string() };
    if good_name(&s) { s } else { "file".into() }
}

/// A file that is not finished yet. It has a random name nobody can guess, and goes away with this value.
pub struct NewFile {
    dir: PathBuf,
    tmp: NamedTempFile,
}
impl NewFile {
    pub fn in_dir(dir: &Path) -> Result<Self> {
        if !std::fs::metadata(dir).map_err(|e| read_err(dir, &e))?.is_dir() {
            return Err(PsError::BadInput(format!("{} is not a folder", dir.display())));
        }
        let mut b = tempfile::Builder::new();
        b.prefix(".corevoy-").suffix(".part");
        // Like any new file of this person, not only for the own eyes as temporary files are.
        #[cfg(unix)]
        b.permissions(std::os::unix::fs::PermissionsExt::from_mode(0o666));
        let tmp = b.tempfile_in(dir).map_err(|e| write_err(dir, &e))?;
        Ok(Self { dir: dir.into(), tmp })
    }
    pub fn writer(&self) -> Result<std::fs::File> {
        self.tmp.as_file().try_clone().map_err(|e| write_err(&self.dir, &e))
    }
    /// `None`: the name is taken, and nothing was changed.
    pub fn save(self, name: &str, replace: bool) -> Result<Option<PathBuf>> {
        let to = self.dir.join(name);
        self.tmp.as_file().sync_all().map_err(|e| write_err(&self.dir, &e))?;
        if replace {
            if let Ok(old) = std::fs::metadata(&to) {
                if !old.is_file() {
                    return Err(PsError::BadInput(format!("{} is not a file", to.display())));
                }
                #[cfg(unix)]
                let _ = self.tmp.as_file().set_permissions(old.permissions());
            }
            return self.tmp.persist(&to).map(|_| Some(to)).map_err(|e| write_err(&self.dir, &e.error));
        }
        match self.tmp.persist_noclobber(&to) {
            Ok(_) => Ok(Some(to)),
            Err(e) if e.error.kind() == ErrorKind::AlreadyExists => Ok(None),
            Err(e) => Err(write_err(&self.dir, &e.error)),
        }
    }
    /// With this name, or `name (1)`, `name (2)` and so on if it is taken.
    pub fn save_beside(mut self, name: &str) -> Result<PathBuf> {
        self.tmp.as_file().sync_all().map_err(|e| write_err(&self.dir, &e))?;
        let (stem, end) = match name.rfind('.').filter(|i| *i > 0) {
            Some(i) => name.split_at(i),
            None => (name, ""),
        };
        for n in 0..1000 {
            let to = self.dir.join(if n == 0 { name.to_string() } else { format!("{stem} ({n}){end}") });
            match self.tmp.persist_noclobber(&to) {
                Ok(_) => return Ok(to),
                Err(e) if e.error.kind() == ErrorKind::AlreadyExists => self.tmp = e.file,
                Err(e) => return Err(write_err(&self.dir, &e.error)),
            }
        }
        Err(PsError::BadInput(format!("Too many files with the name {name}")))
    }
}
/// Checks the target before anything is sent. `false`: the name is taken.
pub fn may_put(folder: &str, name: &str, replace: bool) -> Result<(PathBuf, bool)> {
    if !good_name(name) {
        return Err(PsError::BadInput("A file cannot have this name on that PC".into()));
    }
    let dir = whole(Some(folder))?;
    let taken = std::fs::symlink_metadata(dir.join(name)).is_ok();
    Ok((dir, replace || !taken))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use std::io::Write;

    fn put(d: &Path, name: &str, text: &str, replace: bool) -> Option<PathBuf> {
        let f = NewFile::in_dir(d).unwrap();
        f.writer().unwrap().write_all(text.as_bytes()).unwrap();
        f.save(name, replace).unwrap()
    }
    #[test]
    fn nothing_is_replaced_without_a_yes() {
        let t = tempfile::tempdir().unwrap();
        let d = t.path();
        assert!(put(d, "a.txt", "one", false).is_some());
        assert!(put(d, "a.txt", "two", false).is_none());
        assert_eq!(std::fs::read_to_string(d.join("a.txt")).unwrap(), "one");
        assert!(put(d, "a.txt", "three", true).is_some());
        assert_eq!(std::fs::read_to_string(d.join("a.txt")).unwrap(), "three");
        for want in ["a (1).txt", "a (2).txt"] {
            assert_eq!(NewFile::in_dir(d).unwrap().save_beside("a.txt").unwrap(), d.join(want));
        }
        std::fs::create_dir(d.join("dir")).unwrap();
        assert!(NewFile::in_dir(d).unwrap().save("dir", true).is_err());
        assert!(!may_put(d.to_str().unwrap(), "a.txt", false).unwrap().1);
        // No part files stay behind.
        assert_eq!(std::fs::read_dir(d).unwrap().count(), 4);
    }
    #[test]
    fn folders_first_and_whole_paths_only() {
        let t = tempfile::tempdir().unwrap();
        std::fs::write(t.path().join("B.txt"), "12345").unwrap();
        std::fs::create_dir(t.path().join("z")).unwrap();
        let l = list(t.path().to_str()).unwrap();
        assert_eq!(l.items.iter().map(|i| (i.name.as_str(), i.folder, i.size)).collect::<Vec<_>>(), [("z", true, 0), ("B.txt", false, 5)]);
        assert_eq!(l.up.as_deref(), t.path().parent().unwrap().to_str());
        assert!(!l.more);
        assert!(list(Some("somewhere")).is_err());
        assert!(open(t.path().to_str().unwrap()).is_err());
        assert_eq!(open(&l.items[1].path).unwrap().2, 5);
        assert!(!list(None).unwrap().path.is_empty());
        assert!(list(Some("")).unwrap().up.is_none());
    }
    #[test]
    fn names_stay_in_the_folder() {
        let t = tempfile::tempdir().unwrap();
        for n in ["", ".", "..", "../x", "a/b"] {
            assert!(may_put(t.path().to_str().unwrap(), n, true).is_err(), "{n}");
        }
        if cfg!(windows) {
            for n in ["a\\b", "a:b", "NUL", "com1.txt", "x.", "x "] {
                assert!(may_put(t.path().to_str().unwrap(), n, true).is_err(), "{n}");
            }
            assert_eq!(local_name("/home/x/a:b?.txt", false), "a_b_.txt");
            assert_eq!(local_name("/x/con", false), "_con");
        }
        assert_eq!(local_name("C:\\x\\y.txt", true), "y.txt");
        assert_eq!(local_name("/x/..", false), "file");
    }
}
