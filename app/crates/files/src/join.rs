//! Joining two changed versions of one text file, line by line.
use similar::{capture_diff_slices_deadline, Algorithm, DiffTag, MergeResolution, TextMerge};
use std::{borrow::Cow, time::{Duration, Instant}};

const BOM: &str = "\u{feff}";
/// Bigger files are not joined line by line: they become a conflict.
const MAX_BYTES: usize = 8 << 20;
const MAX_LINES: usize = 200_000;
const PATIENCE: Duration = Duration::from_secs(2);

/// UTF-8 text. Everything else counts as binary and is never joined.
pub(crate) fn text(b: &[u8]) -> Option<&str> { if b.contains(&0) { None } else { std::str::from_utf8(b).ok() } }
fn unix(s: &str) -> Cow<'_, str> { if s.contains("\r\n") { s.replace("\r\n", "\n").into() } else { s.into() } }

/// Three-way join. None = conflict, or not joinable (binary, too big).
///
/// Lines count as equal if only the line end (CRLF or LF) differs. The result keeps the line ends
/// and the byte order mark of `mine`: lines from `theirs` get the line end that `mine` uses.
/// Changes that touch each other are a conflict, as in Git.
pub fn join(base: &[u8], mine: &[u8], theirs: &[u8]) -> Option<Vec<u8>> {
    if mine == theirs || theirs == base { return Some(mine.to_vec()); }
    if [base, mine, theirs].iter().any(|x| x.len() > MAX_BYTES) { return None; }
    let (b, m, t) = (text(base)?, text(mine)?, text(theirs)?);
    if mine == base { return Some(theirs.to_vec()); }
    let bom = m.starts_with(BOM);
    let cut = |s: &'_ str| -> String { unix(s.strip_prefix(BOM).unwrap_or(s)).into_owned() };
    let (b, t, m_unix, m) = (cut(b), cut(t), cut(m), m.strip_prefix(BOM).unwrap_or(m));
    // A lone CR is a line end for some tools and not for others.
    if [&b, &t, &m_unix].iter().any(|s| s.contains('\r') || s.matches('\n').count() > MAX_LINES) { return None; }
    if !quick(&b, &m_unix) || !quick(&b, &t) { return None; }

    let my_lines: Vec<&str> = m.split_inclusive('\n').collect();
    let their_lines: Vec<&str> = t.split_inclusive('\n').collect();
    let crlf = m.matches("\r\n").count();
    let crlf = crlf * 2 > m.matches('\n').count();
    let merge = TextMerge::from_lines(b.as_str(), m_unix.as_str(), t.as_str());
    if merge.is_conflicted() || merge.ours_len() != my_lines.len() || merge.theirs_len() != their_lines.len() { return None; }
    let mut out = String::with_capacity(m.len() + t.len() / 4 + 3);
    if bom { out.push_str(BOM); }
    for r in merge.regions() {
        if r.resolution() == MergeResolution::Theirs {
            for l in their_lines.get(r.theirs_range())? {
                match l.strip_suffix('\n') { Some(x) if crlf => { out.push_str(x); out.push_str("\r\n"); } _ => out.push_str(l) }
            }
        } else {
            for l in my_lines.get(r.ours_range())? { out.push_str(l); }
        }
    }
    Some(out.into_bytes())
}
/// Big files that have nearly nothing in common would take minutes: find out first.
fn quick(a: &str, b: &str) -> bool {
    let (a, b): (Vec<&str>, Vec<&str>) = (a.split_inclusive('\n').collect(), b.split_inclusive('\n').collect());
    if a.len().min(b.len()) < 5000 { return true; }
    let end = Instant::now() + PATIENCE;
    capture_diff_slices_deadline(Algorithm::Myers, &a, &b, Some(end));
    Instant::now() < end
}
/// Lines added and removed, to show. None for binary or very big files.
pub(crate) fn count(old: &[u8], new: &[u8]) -> Option<(u32, u32)> {
    if old.len().max(new.len()) > MAX_BYTES { return None; }
    let (a, b) = (unix(text(old)?), unix(text(new)?));
    let (a, b): (Vec<&str>, Vec<&str>) = (a.lines().collect(), b.lines().collect());
    let (mut add, mut del) = (0, 0);
    for op in capture_diff_slices_deadline(Algorithm::Myers, &a, &b, Some(Instant::now() + Duration::from_millis(300))) {
        if op.tag() != DiffTag::Equal { del += op.old_range().len(); add += op.new_range().len(); }
    }
    Some((u32::try_from(add).unwrap_or(u32::MAX), u32::try_from(del).unwrap_or(u32::MAX)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    fn j(b: &str, m: &str, t: &str) -> Option<String> { join(b.as_bytes(), m.as_bytes(), t.as_bytes()).map(|v| String::from_utf8(v).unwrap()) }
    #[test]
    fn simple() {
        let b = "1\n2\n3\n4\n5\n";
        assert_eq!(j(b, "1\nX\n3\n4\n5\n", "1\n2\n3\n4\nY\n").unwrap(), "1\nX\n3\n4\nY\n");
        assert_eq!(j(b, "0\n1\n2\n3\n4\n5\n", "1\n2\n3\n5\n").unwrap(), "0\n1\n2\n3\n5\n");
        assert_eq!(j(b, "1\nX\n3\n4\n5\n", "1\nY\n3\n4\n5\n"), None);
        assert_eq!(j(b, "1\nX\n3\n4\n5\n", "1\n2\nY\n4\n5\n"), None); // neighbours
        assert_eq!(j(b, "1\nX\n3\n4\nZ\n", "1\nX\n3\n4\n5\n").unwrap(), "1\nX\n3\n4\nZ\n"); // same change
        assert_eq!(j(b, "1\n2\n3\n4\n5\nA\n", "1\n2\n3\n4\n5\nB\n"), None); // both at the end
        assert_eq!(j(b, "X\n2\n3\n4\n5\n", "1\n2\n3\n4\n5").unwrap(), "X\n2\n3\n4\n5"); // end of file without line end
        assert_eq!(j("", "a\n", "b\n"), None);
        assert_eq!(j(b, "X\n2\n3\n4\n5\n", ""), None);
    }
    #[test]
    fn line_ends_and_bom_stay() {
        let b = "1\r\n2\r\n3\r\n4\r\n";
        // The job rewrote the file with LF and changed one line.
        assert_eq!(j(b, "X\r\n2\r\n3\r\n4\r\n", "1\n2\n3\nY\nZ\n").unwrap(), "X\r\n2\r\n3\r\nY\r\nZ\r\n");
        assert_eq!(j("1\n2\n3\n", "X\n2\n3\n", "1\r\n2\r\nY\r\n").unwrap(), "X\n2\nY\n");
        assert_eq!(j("\u{feff}1\n2\n3\n", "\u{feff}X\n2\n3\n", "1\n2\nY\n").unwrap(), "\u{feff}X\n2\nY\n");
        // Mixed line ends of mine are not touched.
        assert_eq!(j("1\r\n2\n3\n4\n", "X\r\n2\n3\n4\n", "1\r\n2\n3\nY\n").unwrap(), "X\r\n2\n3\nY\n");
    }
    #[test]
    fn never_binary() {
        assert_eq!(join(b"1\n2\n3\n", b"X\n2\n3\n", b"1\n2\n\0\n"), None);
        assert_eq!(join(b"1\n2\n3\n", b"X\n2\n3\n", b"1\n2\n\xe9\n"), None);
        assert_eq!(join(b"1\r2\r3", b"X\r2\r3", b"1\r2\rY"), None);
        assert_eq!(join(b"\0a", b"\0b", b"\0a").unwrap(), b"\0b");
    }
    #[test]
    fn speed() {
        let line = |i: usize| format!("line number {i} with some text\n");
        let b: String = (0..50_000).map(line).collect();
        let m = b.replacen("number 10 ", "mine 10 ", 1);
        let t = b.replacen("number 49000 ", "theirs 49000 ", 1);
        let s = Instant::now();
        let r = j(&b, &m, &t).unwrap();
        println!("join of 50,000 lines: {:?}", s.elapsed());
        assert!(r.contains("mine 10 ") && r.contains("theirs 49000 "));
        // Nothing in common: must end soon, whatever the answer.
        let x: String = (0..60_000).map(|i| format!("x{i}\n")).collect();
        let y: String = (0..60_000).map(|i| format!("y{i}\n")).collect();
        let s = Instant::now();
        assert!(join(b.as_bytes(), x.as_bytes(), y.as_bytes()).is_none());
        println!("join of 60,000 lines with nothing in common: {:?}", s.elapsed());
        assert!(s.elapsed() < Duration::from_secs(20));
    }
    fn lines() -> impl Strategy<Value = Vec<u8>> { prop::collection::vec(0u8..5, 0..14) }
    fn show(v: &[u8], end: &str) -> String { v.iter().map(|x| format!("{x}{end}")).collect() }
    proptest! {
        #[test]
        fn rules(b in lines(), m in lines(), t in lines()) {
            let (b, m, t) = (show(&b, "\n"), show(&m, "\n"), show(&t, "\n"));
            prop_assert_eq!(j(&b, &m, &b).unwrap(), m.clone());
            prop_assert_eq!(j(&b, &b, &t).unwrap(), t.clone());
            prop_assert_eq!(j(&b, &m, &m).unwrap(), m.clone());
            // Both sides agree.
            prop_assert_eq!(j(&b, &m, &t), j(&b, &t, &m));
            // A joined file has no line that nobody wrote, and keeps every new line.
            if let Some(r) = j(&b, &m, &t) {
                for l in r.lines() { prop_assert!(m.lines().chain(t.lines()).any(|x| x == l)); }
                for l in m.lines().filter(|l| !b.lines().any(|x| x == *l)).chain(t.lines().filter(|l| !b.lines().any(|x| x == *l))) { prop_assert!(r.lines().any(|x| x == l)); }
            }
            // The line ends change nothing but the line ends.
            prop_assert_eq!(j(&b, &m.replace('\n', "\r\n"), &t).map(|r| r.replace("\r\n", "\n")), j(&b, &m, &t));
        }
        /// Edits with a free line between them always join, and to exactly the right text.
        #[test]
        fn apart_always_joins(n in 6usize..40, a in any::<prop::sample::Index>(), z in any::<prop::sample::Index>(), del in any::<bool>()) {
            let base: Vec<String> = (0..n).map(|i| format!("l{i}\n")).collect();
            let (i, k) = (a.index(n / 2 - 1), n / 2 + z.index(n - n / 2));
            let mut m = base.clone(); m[i] = "mine\n".into();
            let mut t = base.clone(); t[k] = if del { String::new() } else { "theirs\nmore\n".into() };
            let mut want = m.clone(); want[k].clone_from(&t[k]);
            prop_assert_eq!(j(&base.concat(), &m.concat(), &t.concat()).unwrap(), want.concat());
        }
        #[test]
        fn any_bytes(b in prop::collection::vec(any::<u8>(), 0..30), m in prop::collection::vec(any::<u8>(), 0..30), t in prop::collection::vec(any::<u8>(), 0..30)) { let _ = (join(&b, &m, &t), count(&b, &m)); }
    }
}
