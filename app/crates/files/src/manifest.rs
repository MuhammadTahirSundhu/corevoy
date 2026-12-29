use crate::path;
use ps_core::types::{PsError, Result};
use serde::{de::{Error, MapAccess, SeqAccess, Visitor}, Deserialize, Deserializer, Serialize};
use std::{collections::{BTreeMap, BTreeSet, HashMap}, fmt};

pub const MAX_FILES: usize = 200_000;
pub const MAX_FILE_BYTES: u64 = 2 << 30;
pub const MAX_TOTAL_BYTES: u64 = 20 << 30;
const MAX_ENCODED: usize = 64 << 20;

/// `mtime`: nanoseconds since 1970, only for the cache of the PC that made it.
/// `exec`: the x bit on Linux; on Windows "starts with #! or is a Linux program".
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileMeta { pub hash: [u8; 32], pub size: u64, pub exec: bool, pub mtime: u64 }

/// Files of a project, by path.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    #[serde(deserialize_with = "read_files")]
    pub files: BTreeMap<String, FileMeta>,
    /// Seen, but not listed (password files, links, too big, not readable): they were NOT deleted.
    #[serde(deserialize_with = "read_names")]
    pub left_out: BTreeSet<String>,
}
// The lists are counted while they are read: a hostile list must not fill the memory first.
struct Files;
impl<'de> Visitor<'de> for Files {
    type Value = BTreeMap<String, FileMeta>;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { write!(f, "at most {MAX_FILES} files") }
    fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> std::result::Result<Self::Value, A::Error> {
        if a.size_hint().is_some_and(|n| n > MAX_FILES) { return Err(A::Error::custom("too many files")); }
        let mut m = BTreeMap::new();
        while let Some((k, v)) = a.next_entry()? { if m.len() >= MAX_FILES || m.insert(k, v).is_some() { return Err(A::Error::custom("too many files, or one is there twice")); } }
        Ok(m)
    }
}
struct Names;
impl<'de> Visitor<'de> for Names {
    type Value = BTreeSet<String>;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { write!(f, "at most {MAX_FILES} names") }
    fn visit_seq<A: SeqAccess<'de>>(self, mut a: A) -> std::result::Result<Self::Value, A::Error> {
        if a.size_hint().is_some_and(|n| n > MAX_FILES) { return Err(A::Error::custom("too many names")); }
        let mut s = BTreeSet::new();
        while let Some(k) = a.next_element()? { if s.len() >= MAX_FILES || !s.insert(k) { return Err(A::Error::custom("too many names, or one is there twice")); } }
        Ok(s)
    }
}
fn read_files<'de, D: Deserializer<'de>>(d: D) -> std::result::Result<BTreeMap<String, FileMeta>, D::Error> { d.deserialize_map(Files) }
fn read_names<'de, D: Deserializer<'de>>(d: D) -> std::result::Result<BTreeSet<String>, D::Error> { d.deserialize_seq(Names) }
fn bad(s: String) -> PsError { PsError::BadInput(s) }
impl Manifest {
    pub fn total_bytes(&self) -> u64 { self.files.values().fold(0, |a, f| a.saturating_add(f.size)) }
    pub fn encode(&self) -> Result<Vec<u8>> { postcard::to_stdvec(self).map_err(|e| PsError::Internal(format!("The file list cannot be written: {e}"))) }
    /// Reads and checks a list from another PC.
    pub fn decode(bytes: &[u8]) -> Result<Self> {
        if bytes.len() > MAX_ENCODED { return Err(bad("The file list is too big".into())); }
        let (m, rest): (Self, _) = postcard::take_from_bytes(bytes).map_err(|_| bad("The file list cannot be read".into()))?;
        if !rest.is_empty() { return Err(bad("The file list has extra bytes".into())); }
        m.check()?;
        Ok(m)
    }
    /// Limits, every path, and no two paths that are the same (or file and folder) on Windows.
    pub fn check(&self) -> Result<()> {
        if self.files.len() > MAX_FILES || self.left_out.len() > MAX_FILES { return Err(bad("The project has too many files".into())); }
        if self.total_bytes() > MAX_TOTAL_BYTES { return Err(bad("The project is too big".into())); }
        let mut seen: HashMap<String, (&str, bool)> = HashMap::with_capacity(self.files.len());
        let mut last_dir = "";
        for (p, f) in &self.files {
            path::check(p)?;
            if f.size > MAX_FILE_BYTES { return Err(bad(format!("The file {p} is too big"))); }
            if seen.insert(path::fold(p), (p, true)).is_some() { return Err(bad(format!("{p} is there twice, only with other capital letters"))); }
            let dir = p.rsplit_once('/').map_or("", |x| x.0);
            if dir == last_dir { continue; }
            last_dir = dir;
            for (i, _) in p.match_indices('/') {
                match seen.insert(path::fold(&p[..i]), (&p[..i], false)) {
                    Some((old, file)) if file || old != &p[..i] => return Err(bad(format!("{} is there twice", &p[..i]))),
                    _ => {}
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn m(paths: &[&str]) -> Manifest { Manifest { files: paths.iter().map(|p| (p.to_string(), FileMeta { hash: [1; 32], size: 1, exec: false, mtime: 0 })).collect(), ..Default::default() } }
    #[test]
    fn hostile_lists() {
        for p in [&["a", "A"][..], &["src/a", "SRC/b"], &["a", "a/b"], &["A", "a/b"], &["a/b", "a/b/c"], &["a/B", "a/b/c"], &["\u{c9}", "\u{e9}"], &["../x"], &["ok", "a/NUL"], &["a.b", "a/c", "A/d"]] { assert!(m(p).check().is_err(), "{p:?}"); }
        for p in [&["a", "b/a", "b/c/a", "b/d", "c"][..], &["a.b", "a/c", "a-b"], &["b/a/x", "b/b", "b/c/x", "c/a/x"]] { let x = m(p); assert_eq!(Manifest::decode(&x.encode().unwrap()).unwrap(), x, "{p:?}"); }
        let mut big = m(&["a"]);
        big.files.get_mut("a").unwrap().size = MAX_FILE_BYTES + 1;
        assert!(big.check().is_err());
        let mut many = m(&[]);
        for i in 0..11 { many.files.insert(format!("f{i}"), FileMeta { hash: [0; 32], size: MAX_FILE_BYTES, exec: false, mtime: 0 }); }
        assert!(many.check().is_err());
        many.files.values_mut().for_each(|f| f.size = u64::MAX);
        assert!(many.check().is_err());
    }
    /// 3 million short names (15 MB) took far more memory before the count was looked at.
    #[test]
    fn counts_are_checked_while_reading() {
        let n = 3_000_000u32;
        let mut b = vec![0u8];
        b.extend(postcard::to_stdvec(&n).unwrap());
        for i in 0..n { b.push(4); b.extend([33 + (i % 90) as u8, 33 + (i / 90 % 90) as u8, 33 + (i / 8100 % 90) as u8, 33 + (i / 729_000 % 90) as u8]); }
        assert!(Manifest::decode(&b).is_err());
        // Refused for the count, before the first entry is read: the entries here are no valid text.
        let mut over = postcard::to_stdvec(&(MAX_FILES as u32 + 1)).unwrap();
        over.resize(MAX_FILES + 100, 0xff);
        for bytes in [[vec![0], over.clone()].concat(), over] {
            let e = postcard::take_from_bytes::<Manifest>(&bytes).unwrap_err();
            assert_eq!(e, postcard::Error::SerdeDeCustom);
        }
        // At the limit it still works; the same name twice does not.
        let full = Manifest { left_out: (0..MAX_FILES).map(|i| i.to_string()).collect(), ..Manifest::default() };
        assert_eq!(Manifest::decode(&full.encode().unwrap()).unwrap(), full);
        assert!(Manifest::decode(&[0, 2, 1, b'a', 1, b'a']).is_err());
    }
    #[test]
    fn hostile_bytes() {
        let good = m(&["a", "b/c"]).encode().unwrap();
        for n in 0..good.len() { assert!(Manifest::decode(&good[..n]).is_err()); }
        assert!(Manifest::decode(&[good.clone(), vec![0]].concat()).is_err());
        // Claims 2^60 files: must fail without taking the memory.
        assert!(Manifest::decode(&[0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x0f]).is_err());
        for i in 0..good.len() { let mut x = good.clone(); x[i] ^= 0x55; let _ = Manifest::decode(&x); }
    }
}
