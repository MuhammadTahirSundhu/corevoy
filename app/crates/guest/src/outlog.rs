//! The kept output of a job: the last 8 MiB at least, in files that are only added to.
//!
//! A folder holds `out-<offset>` files of about 4 MiB. Each is a row of records
//! `kind u8, length u32, bytes`. The offset counts output bytes only, so an attach can continue
//! where it stopped, also after a restart of any of our programs.
use std::{fs::{self, File, OpenOptions}, io::{self, Read, Seek, SeekFrom, Write}, path::{Path, PathBuf}};

pub const KEEP: u64 = 8 << 20;
const PART: u64 = 4 << 20;
/// Largest record; the writer splits longer data.
const MAX_REC: usize = 32 << 10;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind { Out, Err }
#[derive(Debug, PartialEq, Eq)]
pub enum Piece { Data(Kind, Vec<u8>), Skipped(u64) }

fn parts(dir: &Path) -> io::Result<Vec<(u64, PathBuf)>> {
    let mut v = vec![];
    for e in fs::read_dir(dir)? {
        let e = e?;
        if let Some(n) = e.file_name().to_str().and_then(|n| n.strip_prefix("out-")).and_then(|n| n.parse().ok()) { v.push((n, e.path())); }
    }
    v.sort();
    Ok(v)
}
fn part(dir: &Path, start: u64) -> io::Result<File> { OpenOptions::new().append(true).create_new(true).open(dir.join(format!("out-{start:020}"))) }

pub struct Writer { dir: PathBuf, file: File, start: u64, total: u64 }
impl Writer {
    pub fn create(dir: &Path) -> io::Result<Self> { Ok(Self { dir: dir.into(), file: part(dir, 0)?, start: 0, total: 0 }) }
    pub fn total(&self) -> u64 { self.total }
    pub fn add(&mut self, kind: Kind, data: &[u8]) -> io::Result<()> {
        for c in data.chunks(MAX_REC) {
            if self.total - self.start >= PART {
                self.file = part(&self.dir, self.total)?;
                self.start = self.total;
                for w in parts(&self.dir)?.windows(2) { if self.total - w[1].0 >= KEEP { fs::remove_file(&w[0].1)?; } }
            }
            let mut b = Vec::with_capacity(c.len() + 5);
            b.push(kind as u8);
            b.extend_from_slice(&(c.len() as u32).to_le_bytes());
            b.extend_from_slice(c);
            self.file.write_all(&b)?;
            self.total += c.len() as u64;
        }
        Ok(())
    }
}
/// The offset after the last kept byte.
pub fn end(dir: &Path) -> io::Result<u64> {
    let Some((start, path)) = parts(dir)?.pop() else { return Ok(0) };
    let (mut f, mut total, mut h) = (io::BufReader::new(File::open(path)?), start, [0u8; 5]);
    while read_full(&mut f, &mut h)? == 5 {
        let n = u32::from_le_bytes([h[1], h[2], h[3], h[4]]);
        f.seek_relative(n as i64)?;
        total += n as u64;
    }
    Ok(total)
}

/// Reads and follows. `at` = place in the part, always at a record; `rec` = offset of that record.
pub struct Reader { dir: PathBuf, open: Option<(File, u64)>, at: u64, rec: u64, want: u64 }
impl Reader {
    pub fn open(dir: &Path, from: u64) -> Self { Self { dir: dir.into(), open: None, at: 0, rec: 0, want: from } }
    /// `None` = nothing new now.
    pub fn piece(&mut self) -> io::Result<Option<Piece>> {
        let mut retried = false;
        loop {
            let (f, start) = match &mut self.open {
                Some((f, s)) => (f, *s),
                none => {
                    let p = parts(&self.dir)?;
                    let Some((start, path)) = p.iter().rev().find(|(s, _)| *s <= self.want).or(p.first()) else { return Ok(None) };
                    let f = match File::open(path) { Err(e) if e.kind() == io::ErrorKind::NotFound => continue, f => f? };
                    (self.at, self.rec) = (0, *start);
                    *none = Some((f, *start));
                    if *start > self.want { let n = start - self.want; self.want = *start; return Ok(Some(Piece::Skipped(n))); }
                    continue;
                }
            };
            let mut h = [0u8; 5];
            f.seek(SeekFrom::Start(self.at))?;
            let mut body = None;
            if read_full(f, &mut h)? == 5 {
                let len = u32::from_le_bytes([h[1], h[2], h[3], h[4]]) as usize;
                if len > MAX_REC || h[0] > 1 { return Err(io::Error::new(io::ErrorKind::InvalidData, "output file is damaged")); }
                let end = self.rec + len as u64;
                if end <= self.want { (self.at, self.rec) = (self.at + 5 + len as u64, end); continue; }
                let mut b = vec![0u8; len];
                if read_full(f, &mut b)? == len { body = Some((h[0], b, end)); }
            }
            if let Some((k, b, end)) = body {
                let skip = self.want.saturating_sub(self.rec) as usize;
                (self.at, self.rec, self.want) = (self.at + 5 + b.len() as u64, end, end);
                return Ok(Some(Piece::Data(if k == 0 { Kind::Out } else { Kind::Err }, b[skip..].to_vec())));
            }
            // End of this part. A newer part means nothing more is added here.
            let Some(next) = parts(&self.dir)?.into_iter().map(|p| p.0).find(|s| *s > start) else { return Ok(None) };
            if self.want >= next { self.open = None; retried = false; continue; }
            // Data may have come between the read and the look at the folder: read once more.
            if !retried { retried = true; continue; }
            let n = next - self.want;
            (self.want, self.open) = (next, None);
            return Ok(Some(Piece::Skipped(n)));
        }
    }
}
fn read_full(f: &mut impl Read, b: &mut [u8]) -> io::Result<usize> {
    let mut n = 0;
    while n < b.len() { match f.read(&mut b[n..]) { Ok(0) => break, Ok(k) => n += k, Err(e) if e.kind() == io::ErrorKind::Interrupted => {}, Err(e) => return Err(e) } }
    Ok(n)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    #[test]
    fn follow_resume_and_limit() {
        let d = tempfile::tempdir().unwrap();
        let mut w = Writer::create(d.path()).unwrap();
        let mut live = Reader::open(d.path(), 0);
        assert_eq!(live.piece().unwrap(), None);
        w.add(Kind::Out, b"hello ").unwrap();
        w.add(Kind::Err, b"world").unwrap();
        assert_eq!(live.piece().unwrap(), Some(Piece::Data(Kind::Out, b"hello ".to_vec())));
        assert_eq!(live.piece().unwrap(), Some(Piece::Data(Kind::Err, b"world".to_vec())));
        assert_eq!(live.piece().unwrap(), None);
        assert_eq!(Reader::open(d.path(), 8).piece().unwrap(), Some(Piece::Data(Kind::Err, b"rld".to_vec())));
        assert_eq!(Reader::open(d.path(), 11).piece().unwrap(), None);
        // 30 MiB with a counter as content: the live reader sees all of it in order.
        let mut n = 0u64;
        let mut seen = 11u64;
        for _ in 0..480 {
            let b: Vec<u8> = (0..8192).flat_map(|_| { n += 1; n.to_le_bytes() }).collect();
            w.add(Kind::Out, &b).unwrap();
            while let Some(p) = live.piece().unwrap() { match p { Piece::Data(_, b) => seen += b.len() as u64, p => panic!("{p:?}") } }
        }
        assert_eq!(seen, w.total());
        assert_eq!(end(d.path()).unwrap(), w.total());
        let on_disk: u64 = fs::read_dir(d.path()).unwrap().map(|e| e.unwrap().metadata().unwrap().len()).sum();
        assert!(on_disk < 13 << 20, "{on_disk}");
        // A late reader is told what is gone and gets at least the last 8 MiB, byte for byte.
        let mut r = Reader::open(d.path(), 5);
        let Some(Piece::Skipped(gone)) = r.piece().unwrap() else { panic!() };
        let mut rest = vec![];
        while let Some(Piece::Data(_, b)) = r.piece().unwrap() { rest.extend(b); }
        assert!(rest.len() as u64 >= KEEP);
        assert_eq!(5 + gone + rest.len() as u64, w.total());
        assert_eq!(rest[rest.len() - 8..], n.to_le_bytes());
    }
}
