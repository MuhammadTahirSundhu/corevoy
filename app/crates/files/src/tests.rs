use super::*;
use crate::{scan, ScanCache};
use proptest::prelude::*;
use std::time::Instant;

struct World { _dir: tempfile::TempDir, root: PathBuf, far: PathBuf, blobs: BlobStore, versions: Versions, job: JobId }
/// `root` = the project here, `far` = the same project on the sharer.
fn world(files: &[(&str, &str)]) -> (World, Manifest) {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let w = World { root: d.join("root"), far: d.join("far"), blobs: BlobStore::open(d.join("blobs")).unwrap(), versions: Versions::open(d.join("versions")).unwrap().of(&project()), job: JobId("j1".into()), _dir: dir };
    fs::create_dir(&w.root).unwrap();
    fs::create_dir(&w.far).unwrap();
    for (p, t) in files { w.here(p, t); w.there(p, t); }
    let base = w.send(&w.root);
    (w, base)
}
fn project() -> ProjectId { ProjectId("p1".into()) }
fn write(root: &Path, p: &str, b: &[u8]) { let f = root.join(p); fs::create_dir_all(f.parent().unwrap()).unwrap(); fs::write(f, b).unwrap(); }
impl World {
    fn here(&self, p: &str, t: &str) { write(&self.root, p, t.as_bytes()); }
    fn there(&self, p: &str, t: &str) { write(&self.far, p, t.as_bytes()); }
    fn read(&self, p: &str) -> String { fs::read_to_string(self.root.join(p)).unwrap_or_else(|_| "-".into()) }
    fn send(&self, root: &Path) -> Manifest {
        let m = scan(root, true, None).unwrap().manifest;
        for p in m.files.keys() { self.blobs.put_file(&root.join(p)).unwrap(); }
        m
    }
    fn back(&self, base: &Manifest) -> Result<Applied> { let theirs = self.send(&self.far); apply(&self.root, base, &theirs, &self.blobs, &self.versions, &self.job) }
    fn clean(&self) { assert!(!self.root.join(path::TMP).exists(), "half-written files are left"); }
    fn all(&self) -> BTreeMap<String, Vec<u8>> { tree(&self.root) }
}
fn tree(root: &Path) -> BTreeMap<String, Vec<u8>> {
    fn go(d: &Path, rel: String, out: &mut BTreeMap<String, Vec<u8>>) {
        for e in fs::read_dir(d).unwrap().flatten() {
            let p = format!("{rel}{}", e.file_name().to_string_lossy());
            if e.metadata().unwrap().is_dir() { go(&e.path(), p + "/", out); } else { out.insert(p, fs::read(e.path()).unwrap()); }
        }
    }
    let mut out = BTreeMap::new();
    go(root, String::new(), &mut out);
    out
}
fn kinds(a: &Applied) -> Vec<(&str, ChangeKind)> { a.changes.iter().map(|c| (c.path.as_str(), c.kind)).collect() }
use ChangeKind::*;

#[test]
fn all_kinds_of_changes() {
    let (w, base) = world(&[("keep", "k"), ("take", "1\n2\n"), ("join", "1\n2\n3\n4\n5\n"), ("clash", "1\n"), ("gone/deep/x", "x"), ("edit-del", "a"), ("del-edit", "a"), ("both-gone", "a"), ("mine", "m")]);
    w.there("take", "1\n2\n3\n"); w.there("new/dir/n", "n\n");
    w.here("join", "A\n2\n3\n4\n5\n"); w.there("join", "1\n2\n3\n4\nB\n");
    w.here("clash", "me\n"); w.there("clash", "you\n");
    fs::remove_file(w.far.join("gone/deep/x")).unwrap();
    w.here("edit-del", "b"); fs::remove_file(w.far.join("edit-del")).unwrap();
    fs::remove_file(w.root.join("del-edit")).unwrap(); w.there("del-edit", "b");
    for r in [&w.root, &w.far] { fs::remove_file(r.join("both-gone")).unwrap(); }
    w.here("mine", "m2"); w.here("only-here", "o");
    w.here("add-add", "1"); w.there("add-add", "2");
    let a = w.back(&base).unwrap();
    assert_eq!(kinds(&a), [("add-add", Conflict), ("clash", Conflict), ("del-edit", Conflict), ("edit-del", Conflict), ("gone/deep/x", Deleted), ("join", Merged), ("new/dir/n", Added), ("take", Changed)]);
    assert_eq!((a.changes[7].added, a.changes[7].removed), (Some(1), Some(0)));
    for (p, t) in [("keep", "k"), ("take", "1\n2\n3\n"), ("join", "A\n2\n3\n4\nB\n"), ("clash", "me\n"), ("edit-del", "b"), ("del-edit", "-"), ("mine", "m2"), ("only-here", "o"), ("add-add", "1"), ("new/dir/n", "n\n")] { assert_eq!(w.read(p), t, "{p}"); }
    assert!(!w.root.join("gone").exists());
    let c = &a.conflicts[1];
    assert_eq!((c.mine.as_deref(), c.theirs.as_deref(), &c.project), (Some("me\n"), Some("you\n"), &project()));
    assert_eq!((a.conflicts[2].mine.as_deref(), a.conflicts[2].theirs.as_deref()), (None, Some("b")));
    w.clean();
    // Old contents are kept: take, join, gone.
    assert_eq!(w.versions.list(&project()).unwrap().len(), 3);
    // Again: only the open conflicts, with the same ids.
    let before = w.all();
    let b = w.back(&base).unwrap();
    assert!(b.changes.iter().all(|c| c.kind == Conflict || c.kind == Merged), "{:?}", kinds(&b));
    assert_eq!(b.conflicts.iter().map(|c| &c.id).collect::<Vec<_>>(), a.conflicts.iter().map(|c| &c.id).collect::<Vec<_>>());
    assert_eq!(w.all(), before);
}
#[test]
fn resolving_conflicts() {
    for (choice, here, other) in [(Choice::Mine, "me", "-"), (Choice::Theirs, "you", "-"), (Choice::Both, "me", "you")] {
        let (w, base) = world(&[("a/f.txt", "x")]);
        w.here("a/f.txt", "me"); w.there("a/f.txt", "you");
        let c = w.back(&base).unwrap().conflicts.remove(0);
        // Works after the daemon cleaned its store.
        w.blobs.prune_older(&BTreeSet::new(), Duration::ZERO);
        resolve(&w.root, &c, choice, &w.blobs, &w.versions).unwrap();
        assert_eq!((w.read("a/f.txt"), w.read("a/f (other PC).txt")), (here.into(), other.into()));
        assert!(matches!(resolve(&w.root, &c, choice, &w.blobs, &w.versions), Err(PsError::NotFound(_))));
        if choice != Choice::Both { assert_eq!(w.versions.list(&project()).unwrap().len(), 1); } // nothing is lost
    }
    // They deleted it.
    let (w, base) = world(&[("f", "x")]);
    w.here("f", "me"); fs::remove_file(w.far.join("f")).unwrap();
    let c = w.back(&base).unwrap().conflicts.remove(0);
    resolve(&w.root, &c, Choice::Theirs, &w.blobs, &w.versions).unwrap();
    assert_eq!(w.read("f"), "-");
    let v = w.versions.list(&project()).unwrap();
    w.versions.restore(&v[0].id, &w.root).unwrap();
    assert_eq!(w.read("f"), "me");
    // A made-up conflict cannot write anywhere.
    let fake = ps_core::api::Conflict { id: "../../x".into(), path: "../../evil".into(), ..c };
    assert!(resolve(&w.root, &fake, Choice::Theirs, &w.blobs, &w.versions).is_err());
}
#[test]
fn programs_and_hooks_wait() {
    let (w, base) = world(&[("a.txt", "a"), ("package.json", r#"{"scripts":{"prepare":"husky"}}"#), (".github/w.yml", "1"), ("old.sh", "#!/bin/sh\n1\n")]);
    for (p, t) in [("run.exe", "x"), ("pic.png", "MZ\u{1}"), (".vscode/tasks.json", "{}"), (".claude/settings.json", "{}"), ("a.txt", "b"), ("sub/package.json", r#"{"scripts":{"postinstall":"bad"}}"#), ("old.sh", "#!/bin/sh\n2\n"), ("plain.js", "1"),
        ("package.json", r#"{"scripts":{"prepare":"husky","test":"t"}}"#), ("new.sh", "#!/bin/sh\n")] { w.there(p, t); }
    fs::remove_file(w.far.join(".github/w.yml")).unwrap();
    let mut theirs = w.send(&w.far);
    theirs.files.get_mut("new.sh").unwrap().exec = true;
    let meta = |p: &str| FileMeta { hash: w.blobs.put(p.as_bytes()).unwrap(), size: p.len() as u64, exec: false, mtime: 0 };
    for p in [".git/hooks/pre-commit", ".git/config", "node_modules/x/i.js"] { theirs.files.insert(p.into(), meta(p)); } // only a hostile PC sends these
    let a = apply(&w.root, &base, &theirs, &w.blobs, &w.versions, &w.job).unwrap();
    assert_eq!(a.review, [".claude/settings.json", ".git/config", ".git/hooks/pre-commit", ".github/w.yml", ".vscode/tasks.json", "new.sh", "node_modules/x/i.js", "pic.png", "run.exe", "sub/package.json"]);
    assert_eq!(a.changes.iter().filter(|c| c.needs_review).count(), 10);
    for p in &a.review { assert_eq!(w.read(p), if p == ".github/w.yml" { "1" } else { "-" }, "{p}"); }
    assert_eq!((w.read("a.txt"), w.read("plain.js"), w.read("old.sh")), ("b".into(), "1".into(), "#!/bin/sh\n2\n".into()));
    assert!(w.read("package.json").contains("test"));
    accept_review(&w.root, ".vscode/tasks.json", theirs.files.get(".vscode/tasks.json"), &w.blobs, &w.versions, &w.job).unwrap();
    accept_review(&w.root, ".github/w.yml", None, &w.blobs, &w.versions, &w.job).unwrap();
    assert_eq!((w.read(".vscode/tasks.json"), w.root.join(".github").exists()), ("{}".into(), false));
    assert!(accept_review(&w.root, "../x", theirs.files.get("a.txt"), &w.blobs, &w.versions, &w.job).is_err());
}
#[test]
fn very_big_package_json_waits() {
    let (w, base) = world(&[]);
    w.there("package.json", &format!("{{\"x\":\"{}\",\"scripts\":{{\"postinstall\":\"bad\"}}}}", "a".repeat(MAX_READ as usize)));
    assert_eq!((w.back(&base).unwrap().review, w.read("package.json")), (vec!["package.json".to_string()], "-".into()));
}
/// npm accepts these texts and runs `postinstall`, serde_json refuses them.
#[test]
fn package_json_that_only_npm_can_read_waits() {
    for extra in [r#""x":1e999"#.to_string(), r#""x":"\ud800""#.into(), format!("\"x\":{}{}", "[".repeat(200), "]".repeat(200))] {
        let old = r#"{"name":"a","version":"1.0.0"}"#;
        for before in [Some(old), None, Some("not json")] {
            let (w, base) = world(&before.map(|t| ("package.json", t)).into_iter().collect::<Vec<_>>());
            w.there("package.json", &format!(r#"{{"name":"a","version":"1.0.0",{extra},"scripts":{{"postinstall":"bad"}}}}"#));
            assert_eq!((w.back(&base).unwrap().review, w.read("package.json").as_str()), (vec!["package.json".to_string()], before.unwrap_or("-")));
        }
    }
}
/// The other PC only opens a "scripts" around lines that the user wrote elsewhere.
#[test]
fn package_json_joined_to_a_script_is_a_conflict() {
    let text = |a: &str, b: &str| format!("{{\n{a}\n\"n1\": 1,\n\"n2\": 1,\n{b}\n\"n3\": 1,\n\"n4\": 1\n}}\n}}\n");
    let (w, base) = world(&[("package.json", &text("\"own\": {", "\"n\": 1,"))]);
    let mine = text("\"own\": {", "\"install\": \"x\",");
    w.here("package.json", &mine);
    w.there("package.json", &text("\"scripts\": {", "\"n\": 1,"));
    let a = w.back(&base).unwrap();
    assert_eq!((kinds(&a), w.read("package.json")), (vec![("package.json", Conflict)], mine));
}
const REPO: [(&str, &str); 4] = [("docs/HEAD", "ref: refs/heads/main\n"), ("docs/config", "[core]\n\tfsmonitor = \"bad\"\n"), ("docs/objects/a", "x"), ("docs/refs/a", "x")];
#[test]
fn hidden_git_folder_waits() {
    let names: Vec<&str> = REPO.iter().map(|x| x.0).collect();
    let (w, base) = world(&[]);
    for (p, t) in REPO { w.there(p, t); }
    w.there("docs/guide.md", "g");
    let a = w.back(&base).unwrap();
    assert_eq!((a.review, w.read("docs/guide.md"), w.root.join("docs/HEAD").exists()), (names.iter().map(|x| x.to_string()).collect(), "g".into(), false));
    // The same in the project folder itself, and in other capital letters.
    let (w, base) = world(&[]);
    for p in ["head", "Config", "OBJECTS/a", "refs/a"] { w.there(p, "x"); }
    assert_eq!(w.back(&base).unwrap().review.len(), 4);
    // With its objects elsewhere.
    let (w, base) = world(&[]);
    for (p, t) in [("d/HEAD", "ref: refs/heads/main\n"), ("d/commondir", "../e"), ("e/objects/a", "x"), ("e/refs/a", "x"), ("e/config", "x")] { w.there(p, t); }
    assert_eq!(w.back(&base).unwrap().review, ["d/HEAD", "d/commondir"]);
}
/// One piece per job; also with empty folders, which are in no list.
#[test]
fn hidden_git_folder_in_pieces_waits() {
    for (last, new) in REPO.iter().enumerate() {
        let (w, _) = world(&[]);
        for (i, (p, t)) in REPO.iter().enumerate() { if i != last { w.here(p, t); w.there(p, t); } }
        let base = w.send(&w.root);
        w.there(new.0, new.1);
        let a = w.back(&base).unwrap();
        assert_eq!((a.review, w.read(new.0).as_str()), (vec![new.0.to_string()], "-"));
    }
    let (w, base) = world(&[]);
    for d in ["docs/objects", "docs/refs"] { fs::create_dir_all(w.root.join(d)).unwrap(); }
    for (p, t) in &REPO[..2] { w.there(p, t); }
    assert_eq!(w.back(&base).unwrap().review, ["docs/HEAD", "docs/config"]);
    // Normal folders with such names do not wait.
    let (w, base) = world(&[]);
    for p in ["src/config/a.ts", "src/hooks/b.ts", "src/objects/c.ts", "src/refs/d.ts", "info/e"] { w.there(p, "x"); }
    assert!(w.back(&base).unwrap().review.is_empty());
}
#[test]
fn many_deletes_wait() {
    let run = |all: usize, left: usize| {
        let files: Vec<String> = (0..all).map(|i| format!("src/f{i}.txt")).collect();
        let (w, base) = world(&files.iter().map(|p| (p.as_str(), "x")).collect::<Vec<_>>());
        for p in &files[left..] { fs::remove_file(w.far.join(p)).unwrap(); }
        w.there("new.txt", "n");
        let a = w.back(&base).unwrap();
        assert_eq!(w.read("new.txt"), "n");
        (w, base, a)
    };
    let there = |w: &World| w.all().len() - 1;
    for (all, left) in [(50, 0), (50, 25), (21, 0), (80, 59)] {
        let (w, base, a) = run(all, left);
        assert_eq!((there(&w), a.review.len()), (all, all - left), "{all} {left}");
        assert!(a.changes.iter().filter(|c| c.kind == Deleted).all(|c| c.needs_review));
        // Yes to one deletes one; doing it again does not delete the others.
        accept_review(&w.root, &a.review[0], None, &w.blobs, &w.versions, &w.job).unwrap();
        w.back(&base).unwrap();
        assert_eq!(there(&w), all - 1);
    }
    // 20 files, or a quarter, are normal work.
    for (all, left) in [(20, 0), (84, 63), (200, 160)] { let (w, _, a) = run(all, left); assert_eq!((there(&w), a.review.len()), (left, 0), "{all} {left}"); }
}
/// Yes to one after the user removed most files himself: still counted from the lists.
#[test]
fn empty_result_never_deletes() {
    let files: Vec<String> = (0..30).map(|i| format!("f{i}")).collect();
    let (w, base) = world(&files.iter().map(|p| (p.as_str(), "x")).collect::<Vec<_>>());
    for p in &files[..25] { fs::remove_file(w.root.join(p)).unwrap(); }
    let a = apply(&w.root, &base, &Manifest::default(), &w.blobs, &w.versions, &w.job).unwrap();
    assert_eq!((a.review.len(), w.all().len()), (5, 5));
}
/// New files in the place of deletes that wait are conflicts, the rest arrives.
#[test]
fn place_of_a_held_delete() {
    let files: Vec<String> = (0..30).map(|i| format!("d/f{i}")).chain(["a".into()]).collect();
    let (w, base) = world(&files.iter().map(|p| (p.as_str(), "x")).collect::<Vec<_>>());
    for p in &files { fs::remove_file(w.far.join(p)).unwrap(); }
    fs::remove_dir(w.far.join("d")).unwrap();
    for p in ["a/b", "D", "ok"] { w.there(p, "n"); }
    let a = w.back(&base).unwrap();
    assert_eq!((a.review.len(), w.all().len(), w.read("ok").as_str()), (31, if cfg!(windows) { 32 } else { 33 }, "n"));
    // Windows sees "D" and the folder "d" as one name, Linux as two.
    let want: &[&str] = if cfg!(windows) { &["D", "a/b"] } else { &["a/b"] };
    assert_eq!(a.conflicts.iter().map(|c| c.path.as_str()).collect::<Vec<_>>(), want);
    // Yes to the delete, then to the new file.
    accept_review(&w.root, "a", None, &w.blobs, &w.versions, &w.job).unwrap();
    resolve(&w.root, a.conflicts.last().unwrap(), Choice::Theirs, &w.blobs, &w.versions).unwrap();
    assert_eq!(w.read("a/b"), "n");
}
#[test]
fn cache_does_not_hide_private_keys() {
    let (w, _) = world(&[]);
    w.here("notes.txt", "-----BEGIN PRIVATE KEY-----\nabc\n");
    fs::File::options().write(true).open(w.root.join("notes.txt")).unwrap().set_modified(std::time::SystemTime::now() - Duration::from_secs(60)).unwrap();
    let all = scan(&w.root, true, None).unwrap();
    assert!(all.manifest.files.contains_key("notes.txt"));
    for cache in [ScanCache::from(&all), ScanCache::new(&all.manifest, all.at)] {
        let s = scan(&w.root, false, Some(&cache)).unwrap();
        assert!(s.has_env && s.manifest.left_out.contains("notes.txt") && s.manifest.files.is_empty());
    }
}
#[test]
fn versions_of_kept_jobs_stay() {
    let (w, _) = world(&[]);
    let job = |n: &str| JobId(n.into());
    for (i, j) in ["old", "newest", "later"].iter().enumerate() { for k in 0..2u8 { write(&w.root, "f", &vec![i as u8 * 2 + k; 400_000]); w.versions.save(&w.root, "f", Some(&job(j))).unwrap(); } }
    let jobs = || w.versions.list(&project()).unwrap().iter().map(|v| v.job.clone().unwrap().0).collect::<Vec<_>>();
    assert_eq!(w.versions.prune(30, 1, &BTreeSet::from([job("newest")])).unwrap(), 800_000);
    assert_eq!(jobs(), ["later", "later", "newest", "newest"]);
    assert_eq!(w.versions.prune(30, 0, &BTreeSet::from([job("newest")])).unwrap(), 800_000);
    assert_eq!(jobs(), ["newest", "newest"]);
    w.versions.restore(&w.versions.list(&project()).unwrap()[0].id, &w.root).unwrap();
    assert_eq!(w.versions.prune(30, 0, &BTreeSet::new()).unwrap() / 400_000, 2 + 1); // and what restore kept
}
#[test]
fn not_seen_is_not_deleted() {
    let (w, base) = world(&[(".env", "KEY=1"), ("dist/a.js", "a"), ("dist/keep.js", "k"), ("big", "b"), ("x", "x")]);
    fs::remove_file(w.far.join("x")).unwrap();
    // The job now ignores dist; its scan left out `big`; .env is not allowed any more.
    w.there(".gitignore", "dist/\n");
    let mut theirs = scan(&w.far, false, None).unwrap().manifest;
    w.send(&w.far);
    assert!(theirs.left_out.contains(".env") && !theirs.files.contains_key("dist/a.js"));
    theirs.files.remove("big");
    theirs.left_out.insert("big".into());
    let a = apply(&w.root, &base, &theirs, &w.blobs, &w.versions, &w.job).unwrap();
    assert_eq!(kinds(&a), [(".gitignore", Added), ("x", Deleted)]);
    // Even if the other PC does not name it: a password file is never deleted.
    theirs.left_out.clear();
    theirs.files.insert("big".into(), base.files["big"].clone());
    apply(&w.root, &base, &theirs, &w.blobs, &w.versions, &w.job).unwrap();
    assert_eq!((w.read(".env"), w.read("dist/a.js"), w.read("big")), ("KEY=1".into(), "a".into(), "b".into()));
}
#[test]
fn other_capital_letters() {
    let (w, base) = world(&[("README.md", "1\n"), ("Src/a", "a")]);
    fs::remove_file(w.far.join("README.md")).unwrap();
    w.there("readme.md", "2\n");
    let theirs = w.send(&w.far);
    let a = apply(&w.root, &base, &theirs, &w.blobs, &w.versions, &w.job).unwrap();
    assert_eq!(kinds(&a), [("readme.md", Changed)]);
    let names: Vec<String> = w.all().into_keys().collect();
    assert_eq!(names, ["Src/a", "readme.md"]);
    assert_eq!(w.read("readme.md"), "2\n");
    assert!(apply(&w.root, &base, &theirs, &w.blobs, &w.versions, &w.job).unwrap().changes.is_empty());
    // A new file that differs only in capitals from one that was never sent.
    #[cfg(windows)]
    {
        let base = w.send(&w.root);
        w.here("Notes.txt", "mine");
        w.there("notes.txt", "theirs");
        let a = w.back(&base).unwrap();
        assert_eq!((w.read("Notes.txt").as_str(), kinds(&a)), ("mine", vec![("notes.txt", Conflict)]));
    }
}
#[test]
fn hostile_result_changes_nothing() {
    let (w, base) = world(&[("a", "a"), ("b", "b")]);
    let hash = w.blobs.put(b"evil").unwrap();
    let evil = FileMeta { hash, size: 4, exec: false, mtime: 0 };
    let before = tree(w._dir.path());
    for p in ["../evil", "/evil", "C:/evil", "a\\..\\evil", "A", "a/b", "x:y", "NUL", "ev.", "GIT~1/config"] {
        let mut t = base.clone();
        t.files.insert(p.into(), evil.clone());
        assert!(apply(&w.root, &base, &t, &w.blobs, &w.versions, &w.job).is_err(), "{p}");
    }
    // Content missing or with another size.
    for f in [FileMeta { hash: [9; 32], ..evil.clone() }, FileMeta { size: 5, ..evil }] {
        let mut t = base.clone();
        t.files.insert("a".into(), f);
        t.files.remove("b");
        assert!(matches!(apply(&w.root, &base, &t, &w.blobs, &w.versions, &w.job), Err(PsError::NotFound(_))));
    }
    assert_eq!(tree(w._dir.path()), before);
}
#[test]
fn file_and_folder_change_places() {
    let (w, base) = world(&[("a/b", "1"), ("a/c", "1"), ("f", "1")]);
    fs::remove_dir_all(w.far.join("a")).unwrap(); fs::remove_file(w.far.join("f")).unwrap();
    w.there("a", "now a file"); w.there("f/x", "now a folder");
    let a = w.back(&base).unwrap();
    // The place is taken when the new file is looked at, so nothing is overwritten blindly.
    assert_eq!(w.read("a/b"), "-");
    assert!(a.conflicts.iter().all(|c| c.path == "a" || c.path == "f/x"), "{:?}", kinds(&a));
    for c in &a.conflicts { resolve(&w.root, c, Choice::Theirs, &w.blobs, &w.versions).unwrap(); }
    assert_eq!((w.read("a"), w.read("f/x")), ("now a file".into(), "now a folder".into()));
}
#[test]
fn binary_and_missing_base() {
    let (w, base) = world(&[("bin", "a\0b"), ("t", "1\n2\n3\n")]);
    w.here("bin", "a\0c"); w.there("bin", "a\0d");
    w.here("t", "X\n2\n3\n"); w.there("t", "1\n2\nY\n");
    let theirs = w.send(&w.far);
    fs::remove_dir_all(w._dir.path().join("blobs")).unwrap();
    let blobs = BlobStore::open(w._dir.path().join("blobs")).unwrap();
    for p in ["bin", "t"] { blobs.put_file(&w.far.join(p)).unwrap(); }
    let a = apply(&w.root, &base, &theirs, &blobs, &w.versions, &w.job).unwrap();
    assert_eq!(kinds(&a), [("bin", Conflict), ("t", Conflict)]);
    assert_eq!((&a.conflicts[0].mine, &a.conflicts[0].theirs), (&None, &None));
    resolve(&w.root, &a.conflicts[0], Choice::Theirs, &blobs, &w.versions).unwrap();
    assert_eq!(w.read("bin"), "a\0d");
}
#[test]
fn long_paths_and_read_only() {
    let long = format!("{}/end.txt", ["a-rather-long-folder-name-0123456789"; 12].join("/"));
    let (w, base) = world(&[(&long, "1"), ("ro", "1")]);
    assert!(base.files.contains_key(&long) && w.root.join(&long).as_os_str().len() > 400);
    w.there(&long, "2"); w.there("ro", "2");
    let f = w.root.join("ro");
    let mut p = fs::metadata(&f).unwrap().permissions(); p.set_readonly(true); fs::set_permissions(&f, p).unwrap();
    assert_eq!(w.back(&base).unwrap().changes.len(), 2);
    assert_eq!((w.read(&long), w.read("ro")), ("2".into(), "2".into()));
}
#[test]
fn versions_keep_and_forget() {
    let (w, _) = world(&[]);
    let mut ids = vec![];
    for i in 0..5u8 { write(&w.root, "f", &vec![i; 400_000]); ids.push(w.versions.save(&w.root, "f", None).unwrap().unwrap()); }
    assert!(w.versions.save(&w.root, "none", None).unwrap().is_none());
    let list = w.versions.list(&project()).unwrap();
    assert_eq!(list.iter().map(|v| &v.id).collect::<Vec<_>>(), ids.iter().rev().collect::<Vec<_>>());
    assert!(w.versions.list(&ProjectId("../p1".into())).unwrap().is_empty());
    assert_eq!(w.versions.prune(30, 1, &BTreeSet::new()).unwrap(), 1_200_000); // 2 of 0.4 MB fit in 1 MB
    assert_eq!(w.versions.list(&project()).unwrap().len(), 2);
    w.versions.restore(&ids[3], &w.root).unwrap();
    assert_eq!(fs::read(w.root.join("f")).unwrap()[0], 3);
    assert!(w.versions.restore(&ids[0], &w.root).is_err());
    assert!(w.versions.restore("../../x", &w.root).is_err());
    assert_eq!(w.versions.list(&project()).unwrap().len(), 3); // the replaced one too
}
#[test]
fn scan_rules() {
    let (w, _) = world(&[]);
    for (p, t) in [(".gitignore", "*.log\n/build\n!keep.log\n"), ("a.log", "1"), ("keep.log", "1"), ("build/x", "1"), ("sub/build/y", "1"), ("sub/.gitignore", "!a.log\n*.tmp\n"), ("sub/a.log", "1"), ("sub/b.tmp", "1"), ("b.tmp", "1"),
        ("node_modules/m/i.js", "1"), (".git/config", "1"), (".env", "K=1"), ("sub/.env.example", "K="), ("key.pem", "x"), (".npmrc", "//r/:_authToken=abc"), ("sub/.npmrc", "save-exact=true"), ("weird.txt", "-----BEGIN PRIVATE KEY-----\n"), ("run.sh", "#!/bin/sh\n")] { w.here(p, t); }
    w.here(".gitignore", "*.log\n/build\n!keep.log\n.env\n");
    let s = scan(&w.root, false, None).unwrap();
    assert_eq!(s.manifest.files.keys().collect::<Vec<_>>(), [".gitignore", "b.tmp", "keep.log", "run.sh", "sub/.env.example", "sub/.gitignore", "sub/.npmrc", "sub/a.log", "sub/build/y"]);
    assert_eq!(s.manifest.left_out.iter().collect::<Vec<_>>(), [".env", ".npmrc", "key.pem", "weird.txt"]);
    assert!(s.has_env && s.skipped.len() == 4);
    #[cfg(windows)]
    assert!(s.manifest.files["run.sh"].exec && !s.manifest.files["b.tmp"].exec);
    assert_eq!(s.total_bytes, s.manifest.total_bytes());
    // Allowed: also the ignored .env.
    let s = scan(&w.root, true, None).unwrap();
    assert!(s.has_env && [".env", ".npmrc", "key.pem", "weird.txt"].iter().all(|p| s.manifest.files.contains_key(*p)));
    assert!(matches!(scan(&w.root.join("no"), false, None), Err(PsError::NotFound(_))));
}
#[test]
fn cache_sees_changes_and_is_fast() {
    let (w, _) = world(&[]);
    let t = Instant::now();
    let old = std::time::SystemTime::now() - Duration::from_secs(60);
    for r in disk::each(&(0..200).collect::<Vec<_>>(), |d| -> io::Result<()> {
        let dir = w.root.join(format!("d{d}"));
        fs::create_dir(&dir)?;
        for f in 0..100 {
            let mut x = fs::File::create(dir.join(format!("file{f}.rs")))?;
            io::Write::write_all(&mut x, format!("{d} {f}").as_bytes())?;
            x.set_modified(old)?;
        }
        Ok(())
    }) { r.unwrap(); }
    println!("making 20,000 files for the test: {:?}", t.elapsed());
    let t = Instant::now();
    let a = scan(&w.root, false, None).unwrap();
    println!("first scan, 20,000 small files: {:?}", t.elapsed());
    let cache = ScanCache::from(&a);
    let t = Instant::now();
    let b = scan(&w.root, false, Some(&cache)).unwrap();
    let again = t.elapsed();
    println!("scan again, nothing changed: {again:?}");
    assert_eq!((a.manifest.files.len(), &a.manifest), (20_000, &b.manifest));
    assert!(again < Duration::from_secs(3)); // debug build on a busy PC
    w.here("d3/file4.rs", "9 9"); // same size, new time
    let c = scan(&w.root, false, Some(&cache)).unwrap();
    assert_eq!(a.manifest.files.iter().filter(|(p, f)| c.manifest.files[*p].hash != f.hash).count(), 1);
    let t = Instant::now();
    let bytes = a.manifest.encode().unwrap();
    let m = Manifest::decode(&bytes).unwrap();
    println!("list of 20,000 files, write + read + check: {:?}, {} bytes", t.elapsed(), bytes.len());
    let t = Instant::now();
    apply(&w.root, &m, &m, &w.blobs, &w.versions, &w.job).unwrap();
    println!("apply, nothing changed: {:?}", t.elapsed());
    // A file from the same moment as the scan is not trusted.
    let fresh = ScanCache::from(&c);
    let time = fs::metadata(w.root.join("d3/file4.rs")).unwrap().modified().unwrap();
    w.here("d3/file4.rs", "8 8");
    fs::File::options().write(true).open(w.root.join("d3/file4.rs")).unwrap().set_modified(time).unwrap();
    assert_ne!(scan(&w.root, false, Some(&fresh)).unwrap().manifest.files["d3/file4.rs"].hash, c.manifest.files["d3/file4.rs"].hash);
}
#[test]
fn many_changes_speed() {
    let files: Vec<(String, String)> = (0..1000).map(|i| (format!("d{}/f{i}", i % 20), format!("{i}\n"))).collect();
    let (w, base) = world(&files.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect::<Vec<_>>());
    for (p, t) in &files { w.there(p, &format!("{t}new\n")); }
    let theirs = w.send(&w.far);
    let t = Instant::now();
    assert_eq!(apply(&w.root, &base, &theirs, &w.blobs, &w.versions, &w.job).unwrap().changes.len(), 1000);
    println!("apply, 1,000 changed files with old versions kept: {:?}", t.elapsed());
}

#[cfg(windows)]
mod windows {
    use super::*;
    use std::os::windows::fs::OpenOptionsExt;
    #[test]
    fn open_in_another_program() {
        let (w, base) = world(&[("a", "1"), ("b", "1"), ("c", "1")]);
        for p in ["a", "b", "c"] { w.there(p, "2"); }
        let held = fs::File::options().read(true).share_mode(1).open(w.root.join("b")).unwrap(); // others may only read
        let t = Instant::now();
        let e = w.back(&base).unwrap_err();
        println!("gives up on a held file after {:?}", t.elapsed());
        assert!(matches!(&e, PsError::NotReady(m) if m.contains('b') && m.contains("another program")), "{e:?}");
        assert_eq!((w.read("a"), w.read("b"), w.read("c")), ("1".into(), "1".into(), "1".into()));
        w.clean();
        drop(held);
        // Held only for a moment: works.
        let held = fs::File::options().read(true).share_mode(1).open(w.root.join("b")).unwrap();
        let h = std::thread::spawn(move || { std::thread::sleep(Duration::from_millis(400)); drop(held); });
        assert_eq!(w.back(&base).unwrap().changes.len(), 3);
        h.join().unwrap();
        // Cannot even be read: left out of the scan, but not "deleted".
        let _held = fs::File::options().read(true).share_mode(0).open(w.root.join("c")).unwrap();
        assert!(scan(&w.root, false, None).unwrap().manifest.left_out.contains("c"));
    }
    #[test]
    fn puts_back_after_an_error_in_the_middle() {
        // A running program can be opened for deleting, but not replaced: the check before passes.
        let (w, _) = world(&[("a", "1"), ("z.txt", "1"), ("del", "1")]);
        let prog = w.root.join("m.bin");
        fs::copy("C:/Windows/System32/ping.exe", &prog).unwrap();
        let base = w.send(&w.root);
        for (p, t) in [("a", "2"), ("m.bin", "2"), ("z.txt", "2"), ("new/x", "2")] { w.there(p, t); }
        fs::remove_file(w.far.join("del")).unwrap();
        let mut child = std::process::Command::new(&prog).args(["-n", "30", "127.0.0.1"]).stdout(std::process::Stdio::null()).spawn().unwrap();
        std::thread::sleep(Duration::from_millis(300));
        let before = w.all();
        let r = w.back(&base);
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(matches!(r, Err(PsError::NotReady(_))), "{r:?}");
        assert_eq!(w.all(), before);
        assert!(!w.root.join("new").exists());
        assert_eq!(w.back(&base).unwrap().changes.len(), 5);
    }
    #[test]
    fn links_are_never_followed() {
        let (w, _) = world(&[("a", "1")]);
        let outside = w._dir.path().join("outside");
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("secret"), "s").unwrap();
        // A junction needs no special rights.
        assert!(std::process::Command::new("cmd").args(["/c", "mklink", "/J"]).arg(w.root.join("ln")).arg(&outside).stdout(std::process::Stdio::null()).status().unwrap().success());
        let s = scan(&w.root, false, None).unwrap();
        assert!(!s.manifest.files.contains_key("ln/secret") && s.manifest.left_out.contains("ln"));
        w.there("ln/secret", "changed"); w.there("ln/new", "n");
        let a = w.back(&s.manifest).unwrap();
        assert_eq!(kinds(&a), [("ln/new", Conflict), ("ln/secret", Conflict)]);
        for c in &a.conflicts { assert!(matches!(resolve(&w.root, c, Choice::Theirs, &w.blobs, &w.versions), Err(PsError::NotAllowed(_)))); }
        assert!(accept_review(&w.root, "ln/new", w.send(&w.far).files.get("ln/new"), &w.blobs, &w.versions, &w.job).is_err());
        assert_eq!(tree(&outside), BTreeMap::from([("secret".to_string(), b"s".to_vec())]));
        // A link in place of the folder for half-written files.
        assert!(std::process::Command::new("cmd").args(["/c", "mklink", "/J"]).arg(w.root.join(path::TMP)).arg(&outside).stdout(std::process::Stdio::null()).status().unwrap().success());
        w.there("a", "2");
        assert!(matches!(w.back(&s.manifest), Err(PsError::NotAllowed(_))));
        assert_eq!((w.read("a"), tree(&outside).len()), ("1".into(), 1));
    }
}
proptest! {
    #![proptest_config(ProptestConfig::with_cases(60))]
    /// Random changes on both sides: nothing of mine is ever lost, and files that only one side
    /// changed end as that side has them.
    #[test]
    fn nothing_is_lost(b in state(), m in state(), t in state()) {
        let (w, _) = world(&[]);
        for (r, s) in [(&w.root, &b), (&w.far, &t)] { for (i, x) in s.iter().enumerate() { if let Some(x) = x { write(r, NAMES[i], x.as_bytes()); } } }
        let base = w.send(&w.root);
        for (i, x) in m.iter().enumerate() { match x { Some(x) => w.here(NAMES[i], x), None => { let _ = fs::remove_file(w.root.join(NAMES[i])); } } }
        let a = w.back(&base).unwrap();
        w.clean();
        let kept: BTreeSet<Vec<u8>> = w.versions.list(&project()).unwrap().iter().map(|v| { let r = w._dir.path().join("r"); let _ = fs::remove_dir_all(&r); fs::create_dir(&r).unwrap(); w.versions.restore(&v.id, &r).unwrap(); tree(&r).into_values().next().unwrap() }).collect();
        for i in 0..NAMES.len() {
            let now = fs::read_to_string(w.root.join(NAMES[i])).ok();
            let clash = a.conflicts.iter().any(|c| c.path == NAMES[i]);
            if t[i] == b[i] || m[i] == t[i] { prop_assert_eq!(&now, &m[i]); prop_assert!(!clash); }
            else if m[i] == b[i] { prop_assert_eq!(&now, &t[i]); prop_assert!(!clash); }
            else if clash { prop_assert_eq!(&now, &m[i]); }
            if let Some(x) = &m[i] { prop_assert!(now.as_ref() == Some(x) || kept.contains(x.as_bytes())); }
        }
    }
}
const NAMES: [&str; 4] = ["a.txt", "d/b.txt", "d/e/c.txt", "d/z"];
fn state() -> impl Strategy<Value = Vec<Option<String>>> { prop::collection::vec(prop::option::weighted(0.85, prop::collection::vec(0u8..3, 0..6).prop_map(|v| v.iter().map(|x| format!("{x}\n")).collect::<String>())), 4) }
