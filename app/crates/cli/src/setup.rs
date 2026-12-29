//! Turns the Claude Code hook on and off for one project. Changes only the project's own
//! `.claude/settings.local.json`; other settings and other hooks in it stay. Never touches `~/.claude`.
use ps_core::types::{PsError, Result};
use serde_json::{json, Map, Value};
use std::{io::Write, path::{Path, PathBuf}};

fn bad(m: impl Into<String>) -> PsError { PsError::BadInput(m.into()) }
fn io(what: &str) -> impl Fn(std::io::Error) -> PsError + '_ { move |e| PsError::Internal(format!("{what}: {e}")) }
pub(crate) fn is_link(p: &Path) -> bool {
    std::fs::symlink_metadata(p).is_ok_and(|m| {
        #[cfg(windows)]
        let link = std::os::windows::fs::MetadataExt::file_attributes(&m) & 0x400 != 0; // reparse point: link or junction
        #[cfg(unix)]
        let link = m.is_symlink();
        link
    })
}
fn settings_file(project: &Path) -> Result<PathBuf> {
    if !project.is_dir() { return Err(PsError::NotFound(format!("the folder {} does not exist", project.display()))); }
    // In the home folder this file would be a setting for everything.
    if let Some(home) = ps_core::pc::home() {
        if crate::norm(&home) == crate::norm(project) { return Err(bad("the home folder cannot be a project")); }
    }
    let dir = project.join(".claude");
    let file = dir.join("settings.local.json");
    if is_link(&dir) || is_link(&file) { return Err(bad("the .claude settings of this project are a link to another place; not changed")); }
    Ok(file)
}
/// The exact bytes of the file (for the backup) and its content. None = no file.
type Settings = Option<(Vec<u8>, Map<String, Value>)>;
fn read(file: &Path) -> Result<Settings> {
    let bytes = match std::fs::read(file) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(io("cannot read the Claude Code settings")(e)),
    };
    let text = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes);
    if text.iter().all(u8::is_ascii_whitespace) { return Ok(Some((bytes, Map::new()))); }
    match serde_json::from_slice(text) {
        Ok(Value::Object(m)) => Ok(Some((bytes, m))),
        _ => Err(bad(format!("{} is not valid JSON; not changed", file.display()))),
    }
}
/// Is this handler ours? Our program with the arguments `hook claude`.
fn ours(h: &Value) -> bool {
    let name = h["command"].as_str().unwrap_or("").rsplit(['/', '\\']).next().unwrap_or("").to_lowercase();
    let args: Vec<&str> = h["args"].as_array().map(|a| a.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
    matches!(name.as_str(), "voy.exe" | "voy") && args.ends_with(&["hook", "claude"])
}
/// Takes our handlers out, and what became empty because of that. true = something was there.
fn take_out(m: &mut Map<String, Value>) -> bool {
    let mut found = false;
    let Some(hooks) = m.get_mut("hooks").and_then(Value::as_object_mut) else { return false };
    let mut empty = vec![];
    for (event, groups) in hooks.iter_mut() {
        let Some(list) = groups.as_array_mut() else { continue };
        let mut hit = false;
        list.retain_mut(|g| {
            let Some(h) = g.get_mut("hooks").and_then(Value::as_array_mut) else { return true };
            let before = h.len();
            h.retain(|h| !ours(h));
            hit |= h.len() != before;
            h.len() == before || !h.is_empty()
        });
        found |= hit;
        if hit && list.is_empty() { empty.push(event.clone()); }
    }
    for e in empty { hooks.remove(&e); }
    if found && hooks.is_empty() { m.remove("hooks"); }
    found
}
fn write(file: &Path, bytes: &[u8]) -> Result<()> { replace(file, bytes) }
/// Writes the whole file or nothing, and keeps who may read it.
pub(crate) fn replace(file: &Path, bytes: &[u8]) -> Result<()> {
    let dir = file.parent().ok_or_else(|| bad("no folder"))?;
    std::fs::create_dir_all(dir).map_err(io("cannot create the settings folder"))?;
    let tmp = dir.join(format!(".corevoy-{}.tmp", std::process::id()));
    let done = (|| {
        let mut f = std::fs::File::create(&tmp)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            // Such files may hold keys: a new one is only for this user.
            f.set_permissions(std::fs::metadata(file).map(|m| m.permissions()).unwrap_or_else(|_| PermissionsExt::from_mode(0o600)))?;
        }
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&tmp, file)
    })();
    if done.is_err() { let _ = std::fs::remove_file(&tmp); }
    done.map_err(io("cannot write the settings"))
}
/// Backups are outside the project, so they are never committed. One pair of files per project.
struct Backup { before: PathBuf, after: PathBuf }
fn backup(root: &Path, project: &Path) -> Backup {
    // FNV-1a: only a stable file name, no security.
    let id = crate::norm(project).unwrap_or_default().bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3));
    Backup { before: root.join(format!("{id:016x}.before.json")), after: root.join(format!("{id:016x}.after.json")) }
}
fn backup_root() -> Result<PathBuf> { crate::data_root().map(|d| d.join("hook-backups")).ok_or_else(|| PsError::Internal("the home folder of this user is not known".into())) }

/// `voy` = full path of our program. Keeps every other setting. Safe to call twice.
pub fn enable(project: &Path, voy: &Path, instance: &str) -> Result<()> { enable_in(&backup_root()?, project, voy, instance) }
fn enable_in(backups: &Path, project: &Path, voy: &Path, instance: &str) -> Result<()> {
    crate::client::address(instance)?;
    if !voy.is_absolute() || !voy.is_file() { return Err(PsError::NotFound(format!("{} does not exist", voy.display()))); }
    let file = settings_file(project)?;
    let old = read(&file)?;
    let mut m = old.as_ref().map(|o| o.1.clone()).unwrap_or_default();
    let had = take_out(&mut m);
    let hooks = m.entry("hooks").or_insert_with(|| json!({})).as_object_mut().ok_or_else(|| bad("\"hooks\" in the settings has an unknown form; not changed"))?;
    let handler = |timeout: u32| json!({ "type": "command", "command": voy.to_string_lossy(), "args": ["--instance", instance, "hook", "claude"], "timeout": timeout });
    for (event, group) in [("UserPromptSubmit", json!({ "hooks": [handler(5)] })), ("PreToolUse", json!({ "matcher": "Bash|PowerShell", "hooks": [handler(5)] }))] {
        hooks.entry(event).or_insert_with(|| json!([])).as_array_mut().ok_or_else(|| bad(format!("\"hooks.{event}\" has an unknown form; not changed")))?.push(group);
    }
    let mut new = serde_json::to_vec_pretty(&Value::Object(m)).map_err(|e| PsError::Internal(e.to_string()))?;
    new.push(b'\n');
    if old.as_ref().is_some_and(|o| o.0 == new) { return Ok(()); }
    let b = backup(backups, project);
    std::fs::create_dir_all(backups).map_err(io("cannot create the backup folder"))?;
    // Already ours: the first backup stays the good one.
    if !had {
        match &old { Some(o) => std::fs::write(&b.before, &o.0), None => std::fs::remove_file(&b.before).or(Ok(())) }.map_err(io("cannot write the backup"))?;
    }
    std::fs::write(&b.after, &new).map_err(io("cannot write the backup"))?;
    write(&file, &new)
}
/// Takes out only our own entries. If nobody changed the file since, it is again exactly as before.
pub fn disable(project: &Path) -> Result<()> { disable_in(&backup_root()?, project) }
fn disable_in(backups: &Path, project: &Path) -> Result<()> {
    let file = settings_file(project)?;
    let Some((bytes, mut m)) = read(&file)? else { return Ok(()) };
    if !take_out(&mut m) { return Ok(()); }
    let b = backup(backups, project);
    if std::fs::read(&b.after).is_ok_and(|a| a == bytes) {
        match std::fs::read(&b.before) { Ok(old) => write(&file, &old)?, Err(_) => std::fs::remove_file(&file).map_err(io("cannot remove the settings file"))? }
    } else {
        let mut new = serde_json::to_vec_pretty(&Value::Object(m)).map_err(|e| PsError::Internal(e.to_string()))?;
        new.push(b'\n');
        write(&file, &new)?;
    }
    let _ = (std::fs::remove_file(&b.before), std::fs::remove_file(&b.after));
    Ok(())
}
pub fn is_on(project: &Path) -> bool {
    settings_file(project).and_then(|f| read(&f)).ok().flatten().is_some_and(|(_, mut m)| take_out(&mut m))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)] // a failing test may panic
mod tests {
    use super::*;
    fn place() -> (tempfile::TempDir, PathBuf, PathBuf, PathBuf) {
        let t = tempfile::tempdir().unwrap();
        let (p, exe, b) = (t.path().join("my project"), t.path().join("voy.exe"), t.path().join("b"));
        std::fs::create_dir_all(p.join(".claude")).unwrap();
        std::fs::write(&exe, "").unwrap();
        (t, p, exe, b)
    }
    const OLD: &str = r#"{ "permissions": {"allow": ["Bash(ls)"]}, "zeta": 1,
  "hooks": {"PreToolUse": [{"matcher": "Bash", "hooks": [{"type": "command", "command": "mine.exe"}]}]}, "alpha": 2 }"#;

    #[test]
    fn on_and_off_gives_the_same_bytes() {
        let (_t, p, exe, b) = place();
        let f = p.join(".claude/settings.local.json");
        std::fs::write(&f, OLD).unwrap();
        for _ in 0..2 { enable_in(&b, &p, &exe, "main").unwrap(); }
        assert!(is_on(&p));
        let v: Value = serde_json::from_slice(&std::fs::read(&f).unwrap()).unwrap();
        assert_eq!(v["hooks"]["PreToolUse"].as_array().unwrap().len(), 2);
        assert_eq!(v["hooks"]["UserPromptSubmit"].as_array().unwrap().len(), 1);
        assert_eq!(v["permissions"]["allow"][0], "Bash(ls)");
        enable_in(&b, &p, &exe, "test2").unwrap(); // other instance: still the first backup
        disable_in(&b, &p).unwrap();
        assert_eq!(std::fs::read_to_string(&f).unwrap(), OLD);
        assert!(!is_on(&p));
    }
    #[test]
    fn later_changes_of_the_user_stay() {
        let (_t, p, exe, b) = place();
        let f = p.join(".claude/settings.local.json");
        std::fs::write(&f, OLD).unwrap();
        enable_in(&b, &p, &exe, "main").unwrap();
        let mut v: Value = serde_json::from_slice(&std::fs::read(&f).unwrap()).unwrap();
        v["new"] = json!(true);
        std::fs::write(&f, v.to_string()).unwrap();
        disable_in(&b, &p).unwrap();
        let v: Value = serde_json::from_slice(&std::fs::read(&f).unwrap()).unwrap();
        let mut want: Value = serde_json::from_str(OLD).unwrap();
        want["new"] = json!(true);
        assert_eq!(v, want);
    }
    #[test]
    fn a_file_that_was_not_there_is_gone_again() {
        let (_t, p, exe, b) = place();
        enable_in(&b, &p, &exe, "main").unwrap();
        disable_in(&b, &p).unwrap();
        assert!(!p.join(".claude/settings.local.json").exists());
        disable_in(&b, &p).unwrap();
    }
    #[test]
    fn broken_files_are_not_touched() {
        let (_t, p, exe, b) = place();
        let f = p.join(".claude/settings.local.json");
        for s in ["{ // comment\n}", "[]", r#"{"hooks":[]}"#, r#"{"hooks":{"PreToolUse":{}}}"#] {
            std::fs::write(&f, s).unwrap();
            assert!(enable_in(&b, &p, &exe, "main").is_err(), "{s}");
            assert_eq!(std::fs::read_to_string(&f).unwrap(), s);
        }
        assert!(enable_in(&b, &p, &exe, "bad name").is_err());
    }
}
