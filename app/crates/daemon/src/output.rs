//! Output of my jobs on disk. The name holds how much was cut off at the front
//! (`<job>.<start>.log`), so start + length is always the exact offset for a reconnect.
use ps_core::types::{JobId, PsError, Result};
use std::{
    fs,
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
};

const MAX: u64 = 16 << 20;
const KEEP: u64 = 4 << 20;

fn dir(data: &Path) -> PathBuf {
    data.join("output")
}
fn find(data: &Path, job: &JobId) -> Vec<(u64, PathBuf)> {
    let Ok(rd) = fs::read_dir(dir(data)) else { return vec![] };
    let mut v: Vec<(u64, PathBuf)> = rd
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            let start = name.strip_prefix(&job.0)?.strip_prefix('.')?.strip_suffix(".log")?.parse().ok()?;
            Some((start, e.path()))
        })
        .collect();
    v.sort();
    v
}
pub fn delete(data: &Path, job: &JobId) {
    for (_, p) in find(data, job) {
        let _ = fs::remove_file(p);
    }
}
/// The last `max` bytes as text.
pub fn tail(data: &Path, job: &JobId, max: usize) -> String {
    let Some((_, p)) = find(data, job).pop() else { return String::new() };
    let read = || -> std::io::Result<Vec<u8>> {
        let mut f = fs::File::open(p)?;
        let len = f.metadata()?.len();
        f.seek(SeekFrom::Start(len.saturating_sub(max as u64)))?;
        let mut v = vec![];
        f.take(max as u64).read_to_end(&mut v)?;
        Ok(v)
    };
    let v = read().unwrap_or_default();
    // Do not start in the middle of a character.
    let skip = v.iter().take(4).take_while(|b| (**b & 0xC0) == 0x80).count();
    String::from_utf8_lossy(&v[skip..]).into_owned()
}

pub struct Output {
    data: PathBuf,
    job: JobId,
    file: fs::File,
    path: PathBuf,
    start: u64,
    len: u64,
}
fn io(e: std::io::Error) -> PsError {
    PsError::Internal(format!("output file: {e}"))
}
impl Output {
    pub fn open(data: &Path, job: &JobId) -> Result<Self> {
        fs::create_dir_all(dir(data)).map_err(io)?;
        let mut all = find(data, job);
        let (start, path) = all.pop().unwrap_or_else(|| (0, dir(data).join(format!("{}.0.log", job.0))));
        for (_, old) in all {
            let _ = fs::remove_file(old);
        }
        let file = fs::OpenOptions::new().create(true).append(true).open(&path).map_err(io)?;
        let len = file.metadata().map_err(io)?.len();
        Ok(Self { data: data.into(), job: job.clone(), file, path, start, len })
    }
    /// Offset of the next byte in the job's whole output.
    pub fn offset(&self) -> u64 {
        self.start + self.len
    }
    pub fn add(&mut self, bytes: &[u8]) -> Result<()> {
        self.file.write_all(bytes).map_err(io)?;
        self.len += bytes.len() as u64;
        if self.len > MAX {
            self.cut(KEEP, 0)?;
        }
        Ok(())
    }
    /// The sharer no longer has the next `n` bytes: go on after them.
    pub fn skip(&mut self, n: u64) -> Result<()> {
        self.cut(self.len.min(KEEP), n)
    }
    /// Starts a new file with the last `keep` bytes, `gap` bytes further on.
    fn cut(&mut self, keep: u64, gap: u64) -> Result<()> {
        let mut last = vec![];
        let mut f = fs::File::open(&self.path).map_err(io)?;
        f.seek(SeekFrom::Start(self.len.saturating_sub(keep))).map_err(io)?;
        f.read_to_end(&mut last).map_err(io)?;
        drop(f);
        let start = self.start + self.len - last.len() as u64 + gap;
        if start == self.start {
            return Ok(());
        }
        let path = dir(&self.data).join(format!("{}.{start}.log", self.job.0));
        let tmp = path.with_extension("tmp");
        fs::write(&tmp, &last).map_err(io)?;
        fs::rename(&tmp, &path).map_err(io)?;
        let old = std::mem::replace(&mut self.path, path);
        self.file = fs::OpenOptions::new().append(true).open(&self.path).map_err(io)?;
        (self.start, self.len) = (start, last.len() as u64);
        let _ = fs::remove_file(old);
        Ok(())
    }
}

/// Joins bytes to text without cutting a character between two pieces.
#[derive(Default)]
pub struct Utf8 {
    rest: Vec<u8>,
}
impl Utf8 {
    pub fn push(&mut self, bytes: &[u8]) -> String {
        self.rest.extend_from_slice(bytes);
        let mut out = String::new();
        loop {
            match std::str::from_utf8(&self.rest) {
                Ok(s) => {
                    out.push_str(s);
                    self.rest.clear();
                    return out;
                }
                Err(e) => {
                    let good = e.valid_up_to();
                    out.push_str(&String::from_utf8_lossy(&self.rest[..good]));
                    let Some(bad) = e.error_len() else {
                        self.rest.drain(..good);
                        return out;
                    };
                    out.push('\u{FFFD}');
                    self.rest.drain(..good + bad);
                }
            }
        }
    }
    pub fn end(&mut self) -> String {
        String::from_utf8_lossy(&std::mem::take(&mut self.rest)).into_owned()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    #[test]
    fn characters_are_never_cut() {
        let text = "a\u{e9}\u{20ac}\u{1f600}z".as_bytes();
        for cut in 0..=text.len() {
            let mut u = Utf8::default();
            let s = u.push(&text[..cut]) + &u.push(&text[cut..]) + &u.end();
            assert_eq!(s.as_bytes(), text);
        }
        assert_eq!(Utf8::default().push(b"a\xffb"), "a\u{FFFD}b");
    }
    #[test]
    fn offset_survives_reopen_cut_and_skip() {
        let d = tempfile::tempdir().unwrap();
        let j = JobId("ab".into());
        let mut o = Output::open(d.path(), &j).unwrap();
        let chunk = vec![b'x'; 3 << 20];
        for _ in 0..7 {
            o.add(&chunk).unwrap();
        }
        o.add(b"the end").unwrap();
        let at = o.offset();
        assert_eq!(at, 7 * (3 << 20) + 7);
        drop(o);
        let mut o = Output::open(d.path(), &j).unwrap();
        assert_eq!(o.offset(), at);
        o.skip(100).unwrap();
        assert_eq!(o.offset(), at + 100);
        drop(o);
        assert_eq!(Output::open(d.path(), &j).unwrap().offset(), at + 100);
        assert!(tail(d.path(), &j, 100).ends_with("the end"));
        delete(d.path(), &j);
        assert_eq!(tail(d.path(), &j, 100), "");
    }
}
