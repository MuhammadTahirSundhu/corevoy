//! `voy hook claude`: Claude Code calls it before a prompt and before a shell command.
//! It never answers `permissionDecision`: Claude Code checks its own permissions on the changed command.
//! Every problem ends in silence, so Claude works as without Corevoy.
//! A command that a deny or ask rule names is never changed. Rules that exist only inside one session
//! (`--settings`, `--disallowedTools`, `/permissions` for this session) are not visible here; see `rules`.
use crate::{client::Client, heavy::{self, Kind, Shell}};
use ps_core::{api::*, types::*};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{path::{Path, PathBuf}, time::{Duration, SystemTime}};

#[derive(Deserialize)]
pub struct Input {
    #[serde(default)] session_id: String,
    #[serde(default)] cwd: PathBuf,
    hook_event_name: String,
    #[serde(default)] permission_mode: String,
    #[serde(default)] tool_name: String,
    #[serde(default)] tool_input: Value,
}
/// What tests and builds get if the user set nothing.
pub fn need() -> Power { ps_core::policy::default_need(JobKind::Tests) }

/// Names come from other PCs and Claude reads them: only letters, digits and a few signs, short.
pub fn plain(s: &str) -> String {
    let s: String = s.chars().filter(|c| c.is_alphanumeric() || " -_.'".contains(*c)).take(32).collect();
    if s.trim().is_empty() { "another PC".into() } else { s.trim().to_string() }
}
fn gb(mib: u64) -> u64 { mib / 1024 }

/// Free PCs, the one with the most free threads first. A PC that lends less than the usual size is good enough
/// when all it lends is free, but below 2 threads and 2 GB a test run is not worth the way.
fn free_pcs(s: &StateView) -> Vec<&PcView> {
    let (need, enough) = (need(), |want: u64, lent: u64, free: u64, least: u64| free >= want.min(lent).max(least));
    let mut v: Vec<&PcView> = s.pcs.iter().filter(|p| p.peer != s.me && p.agreed && p.online && p.offer.sharing
        && enough(need.threads.into(), p.offer.limit.threads.into(), p.offer.free.threads.into(), 2)
        && enough(need.ram_mib, p.offer.limit.ram_mib, p.offer.free.ram_mib, 2048)).collect();
    v.sort_by_key(|p| std::cmp::Reverse((p.offer.free.threads, p.offer.free.ram_mib)));
    v
}
fn why_none(s: &StateView) -> &'static str {
    let mut others = s.pcs.iter().filter(|p| p.peer != s.me).peekable();
    if others.peek().is_none() { return "no other PC is connected yet"; }
    let on: Vec<_> = others.filter(|p| p.online).collect();
    if on.is_empty() { "no other PC can be reached now" } else if on.iter().all(|p| !p.offer.sharing) { "no other PC shares its power now" } else if !on.iter().any(|p| p.offer.sharing && p.agreed) { "you have not said yet that the owner of the other PC may read the files that go there (Corevoy window, or: voy trust \"PC\")" } else { "the other PCs have no free room now" }
}

fn prompt_line(s: &StateView) -> String {
    match free_pcs(s).first() {
        Some(p) => format!("Corevoy: the PC \"{}\" lends power now: {} processor threads and {} GB RAM are free. Heavy test and build commands of this project go there by themselves; run them as usual.",
            plain(&p.name), p.offer.free.threads, gb(p.offer.free.ram_mib)),
        None => format!("Corevoy: {}. All commands run on this laptop.", why_none(s)),
    }
}
/// What decides if Claude is told again. Small changes of free power do not.
fn prompt_key(s: &StateView) -> String {
    free_pcs(s).first().map_or_else(|| why_none(s).to_string(), |p| format!("{} {} {}", p.peer.0, p.offer.free.threads.div_ceil(4), gb(p.offer.free.ram_mib).div_ceil(8)))
}
/// true = this session was told something else before, or nothing. Remembers the new text.
fn is_new(dir: &Path, session: &str, key: &str) -> bool {
    if session.is_empty() || session.len() > 64 || !session.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') { return true; }
    let file = dir.join(session);
    if std::fs::read_to_string(&file).is_ok_and(|t| t == key) { return false; }
    let _ = std::fs::create_dir_all(dir);
    if !file.exists() {
        // A new session: a good moment to remove those of last week.
        let old = |e: &std::fs::DirEntry| e.metadata().and_then(|m| m.modified()).is_ok_and(|t| SystemTime::now().duration_since(t).is_ok_and(|d| d > Duration::from_secs(7 * 86_400)));
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten().take(200).filter(old) { let _ = std::fs::remove_file(e.path()); }
    }
    let _ = std::fs::write(file, key);
    true
}

/// Deny and ask rules of one settings text. None = we do not understand it.
fn rules_of(bytes: &[u8]) -> Option<Vec<String>> {
    let text = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    if text.iter().all(u8::is_ascii_whitespace) { return Some(vec![]); }
    let Value::Object(v) = serde_json::from_slice(text).ok()? else { return None };
    // A program that makes rules when Claude Code starts: we cannot know them.
    if v.get("policyHelper").is_some_and(|p| !p.is_null()) { return None; }
    let p = match v.get("permissions") { None | Some(Value::Null) => return Some(vec![]), Some(p) => p.as_object()? };
    let mut out = vec![];
    for k in ["deny", "ask"] {
        match p.get(k) {
            None | Some(Value::Null) => {}
            Some(l) => for r in l.as_array()? { out.push(r.as_str()?.to_string()); }
        }
    }
    Some(out)
}
fn gone(e: &std::io::Error) -> bool { matches!(e.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory) }
/// No file = no rules. None = it is there, but we cannot read it.
fn rules_in(file: &Path) -> Option<Vec<String>> {
    use std::io::Read;
    const MAX: u64 = 4 << 20;
    let f = match std::fs::File::open(file) { Ok(f) => f, Err(e) => return gone(&e).then(Vec::new) };
    let mut b = vec![];
    f.take(MAX + 1).read_to_end(&mut b).ok()?;
    if b.len() as u64 > MAX { return None; }
    rules_of(&b)
}
/// `managed-settings.json` and `managed-settings.d/*.json` of an organization.
fn managed_in(dir: &Path) -> Option<Vec<String>> {
    let mut out = rules_in(&dir.join("managed-settings.json"))?;
    let list = match std::fs::read_dir(dir.join("managed-settings.d")) { Ok(l) => l, Err(e) => return gone(&e).then_some(out) };
    for e in list {
        let p = e.ok()?.path();
        let name = p.file_name()?.to_string_lossy().to_lowercase();
        if name.ends_with(".json") && !name.starts_with('.') { out.extend(rules_in(&p)?); }
    }
    Some(out)
}
/// Deny and ask rules from every place of Claude Code that we can see (reading only):
/// `.claude/settings.json` and `settings.local.json` in `dirs` and all folders above, the settings of the user,
/// those of the organization (files, registry of Windows, and the copy of those from its server).
/// Not visible for us, so not respected here: `--settings`, `--disallowedTools` and rules that a person set for
/// one session only. None = a place is there but not readable, so a rule may be missing.
fn rules(dirs: &[&Path]) -> Option<Vec<String>> {
    let env = |n: &str| std::env::var_os(n).filter(|v| !v.is_empty()).map(PathBuf::from);
    let root = env("CLAUDE_PROJECT_DIR");
    let mut files = std::collections::BTreeSet::new();
    for d in dirs.iter().copied().chain(root.as_deref()).flat_map(Path::ancestors) { files.extend(["settings.json", "settings.local.json"].map(|f| d.join(".claude").join(f))); }
    for h in env("CLAUDE_CONFIG_DIR").into_iter().chain(ps_core::pc::home().map(|h| h.join(".claude"))) { files.extend(["settings.json", "remote-settings.json"].map(|f| h.join(f))); }
    let mut out = vec![];
    for f in &files { out.extend(rules_in(f)?); }
    for d in &crate::os::managed_dirs() { out.extend(managed_in(d)?); }
    for t in crate::os::managed_texts()? { out.extend(rules_of(t.as_bytes())?); }
    Some(out)
}
/// `cd` target as Windows path. Git Bash writes `/c/Users` for `C:\Users`.
fn go(cwd: &Path, cd: Option<&str>, sh: Shell) -> PathBuf {
    let Some(d) = cd else { return cwd.to_path_buf() };
    let b = d.as_bytes();
    if cfg!(windows) && sh == Shell::Bash && b.len() >= 2 && b[0] == b'/' && b[1].is_ascii_alphabetic() && (b.len() == 2 || b[2] == b'/') {
        return PathBuf::from(format!("{}:/{}", b[1] as char, d.get(3..).unwrap_or("")));
    }
    cwd.join(d)
}
fn program(exe: &Path, sh: Shell) -> Option<String> {
    let p = exe.to_string_lossy();
    let p = if cfg!(windows) { p.replace('\\', "/") } else { p.into_owned() };
    if p.contains(['\'', '\n']) { return None; }
    if p.bytes().all(|b| b.is_ascii_alphanumeric() || b":/._-".contains(&b)) { return Some(p); }
    Some(match sh { Shell::Bash => format!("'{p}'"), Shell::PowerShell => format!("& '{p}'") })
}

/// The one decision of the hook: may this command go to another PC? `cwd` = folder of the session, `dir` = where the command starts.
fn movable(words: &[String], texts: &[&str], cwd: &Path, dir: &Path, s: &StateView) -> Option<Kind> {
    let (project, _) = crate::project_of(&s.projects, dir)?;
    let kind = heavy::kind(words, dir, &project.test_command)?;
    let all = words.join(" ");
    let texts: Vec<&str> = texts.iter().copied().chain([all.as_str()]).collect();
    (!heavy::named_by_rule(&rules(&[Path::new(&project.path), cwd, dir])?, &texts)).then_some(kind)
}
/// `voy run --hook` asks again: is this a command that the hook would move?
pub fn may_move(argv: &[String], dir: &Path, s: &StateView) -> bool {
    argv.iter().map(|w| w.len() + 1).sum::<usize>() <= heavy::MAX_LINE && movable(argv, &[], dir, dir, s).is_some()
}

struct Plan<'a> { parts: heavy::Parts<'a>, shell: Shell, kind: Kind }
fn plan<'a>(i: &'a Input, s: &StateView) -> Option<Plan<'a>> {
    let shell = match i.tool_name.as_str() { "Bash" => Shell::Bash, "PowerShell" => Shell::PowerShell, _ => return None };
    // Plan mode only looks; `dontAsk` refuses every command that no rule names, so also a changed one.
    if matches!(i.permission_mode.as_str(), "plan" | "dontAsk") || i.tool_input["run_in_background"] == true { return None; }
    let line = i.tool_input["command"].as_str()?;
    let parts = heavy::split(line, shell)?;
    let dir = go(&i.cwd, parts.cd.as_deref(), shell);
    // Claude Code looks at each part of a line, with its redirection.
    let kind = movable(&parts.words, &[line, parts.command, &format!("{} 2>&1", parts.command)], &i.cwd, &dir, s)?;
    Some(Plan { parts, shell, kind })
}
fn answer(i: &Input, more: Value) -> Value {
    let mut v = json!({ "hookEventName": i.hook_event_name });
    if let (Some(v), Value::Object(m)) = (v.as_object_mut(), more) { v.extend(m); }
    json!({ "hookSpecificOutput": v })
}

/// Pure part. `seen` = folder where told sessions are remembered.
pub fn decide(i: &Input, s: &StateView, exe: &Path, instance: &str, seen: &Path) -> Option<Value> {
    if !s.borrow { return None; }
    match i.hook_event_name.as_str() {
        "UserPromptSubmit" => {
            crate::project_of(&s.projects, &i.cwd)?;
            is_new(seen, &i.session_id, &prompt_key(s)).then(|| answer(i, json!({ "additionalContext": prompt_line(s) })))
        }
        "PreToolUse" => {
            let p = plan(i, s)?;
            let here = match p.shell { Shell::Bash => "with VOY_LOCAL=1 in front of it", Shell::PowerShell => "with $env:VOY_LOCAL=1; in front of it" };
            let Some(pc) = free_pcs(s).first().copied() else {
                return Some(answer(i, json!({ "additionalContext": format!("Corevoy: {}, so this command runs on this laptop.", why_none(s)) })));
            };
            let inst = if instance == "main" { String::new() } else { format!(" --instance {instance}") };
            let cmd = format!("{}{}{inst} run --hook -- {}{}", p.parts.before, program(exe, p.shell)?, p.parts.command, p.parts.after);
            let mut input = i.tool_input.clone();
            input["command"] = cmd.into();
            let build = if p.kind == Kind::Build { " Programs it builds are for Linux and folders that Git ignores stay there." } else { "" };
            Some(answer(i, json!({ "updatedInput": input, "additionalContext": format!(
                "Corevoy: this command goes to the PC \"{}\" with a copy of the project (Linux; no .env file, no services of this laptop). Changed files come back.{build} If it fails only because of that, run it here {here}.", plain(&pc.name)) })))
        }
        _ => None,
    }
}

/// Whole hook: text of stdin -> text for stdout. Fast and silent when Corevoy is not running.
pub async fn claude(stdin: &str, instance: &str) -> Option<String> {
    let i: Input = serde_json::from_str(stdin.trim_start_matches('\u{feff}')).ok()?;
    let wait = Duration::from_millis(match i.hook_event_name.as_str() {
        "UserPromptSubmit" => 100,
        "PreToolUse" => {
            // Most commands end here, before any question to the background program.
            let sh = if i.tool_name == "PowerShell" { Shell::PowerShell } else { Shell::Bash };
            heavy::split(i.tool_input["command"].as_str()?, sh)?;
            400
        }
        _ => return None,
    });
    let ask = async {
        let mut c = Client::connect(instance, wait).await.ok()?;
        c.call::<StateView>(&Request::GetState, wait).await.ok()
    };
    let s = tokio::time::timeout(wait, ask).await.ok()??;
    let seen = crate::data_root()?.join(instance).join("hook");
    decide(&i, &s, &std::env::current_exe().ok()?, instance, &seen).map(|v| v.to_string())
}

/// `voy hook session`, in every Claude Code session of this PC: tells the present power at its start, and when it changed.
pub async fn session(stdin: &str, instance: &str) -> Option<String> {
    let i: Input = serde_json::from_str(stdin.trim_start_matches('\u{feff}')).ok()?;
    let start = match i.hook_event_name.as_str() { "SessionStart" => true, "UserPromptSubmit" => false, _ => return None };
    let wait = Duration::from_millis(if start { 1000 } else { 150 });
    let ask = async {
        let mut c = Client::connect(instance, wait).await.ok()?;
        if !c.call::<bool>(&Request::AgentsOn, wait).await.ok()? { return None; }
        c.call::<StateView>(&Request::GetState, wait).await.ok()
    };
    let s = tokio::time::timeout(wait, ask).await.ok()??;
    let seen = crate::data_root()?.join(instance).join("hook-session");
    tell(&i, start, &s, &seen).map(|v| v.to_string())
}
fn tell(i: &Input, start: bool, s: &StateView, seen: &Path) -> Option<Value> {
    if !s.borrow { return None; }
    // The project's own hook already speaks at each prompt.
    if !start && crate::project_of(&s.projects, &i.cwd).is_some_and(|(p, _)| crate::setup::is_on(Path::new(&p.path))) { return None; }
    let mut v: Vec<String> = s.pcs.iter().filter(|p| p.peer != s.me && p.online && p.offer.sharing).map(|p| format!("{} {} {}", p.peer.0, p.offer.free.threads.div_ceil(4), gb(p.offer.free.ram_mib).div_ceil(8))).collect();
    v.sort();
    let new = is_new(seen, &i.session_id, &format!("on {}", v.join(",")));
    (new || start).then(|| answer(i, json!({ "additionalContext": crate::mcp::short_text(s) })))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)] // a failing test may panic
pub(crate) mod tests {
    use super::*;
    pub fn state(project: &Path, test: &str, free: Option<u32>) -> StateView {
        let path = serde_json::to_string(project.to_str().unwrap()).unwrap();
        let offer = json!({ "sharing": free.is_some(), "why_not": null, "limit": { "threads": 8, "ram_mib": 12288, "vram_mib": 0, "disk_mib": 20000 }, "free": { "threads": free.unwrap_or(0), "ram_mib": 12288, "vram_mib": 0, "disk_mib": 20000 }, "internet": true });
        let mut v = json!({
            "me": "aa", "person": "T", "pc_name": "Laptop", "version": "0", "borrow": true, "lend": false, "paused_until": null, "paused": false,
            "setup": { "state": "unknown" }, "settings": Settings::default(), "policy": SharePolicy::default(), "groups": [], "passes": [], "invite": null, "pairs": [],
            "pcs": [{ "peer": "bb", "name": "Office PC", "person": "Ali", "mine": true, "agreed": true, "online": true, "last_seen": null, "facts": PcFacts::default(), "offer": offer, "jobs": [] }],
            "jobs": [], "conflicts": 0, "alerts": [], "plan": { "kind": "testing", "trial_ends": null, "team_allowed": true }, "claude": ClaudeView::default() });
        v["projects"] = json!([{ "id": "p1", "name": "x", "path": serde_json::from_str::<String>(&path).unwrap(), "tool": "claude", "test_command": test, "copy_env": false, "has_env": false, "size_mb": 1.0, "files": 3, "copies": [], "week_cpu_secs": [0,0,0,0,0,0,0], "last_run": null, "conflicts": 0 }]);
        serde_json::from_value(v).unwrap()
    }
    fn input(event: &str, cwd: &Path, tool: &str, cmd: &str) -> Input {
        serde_json::from_value(json!({ "session_id": "s-1", "cwd": cwd, "hook_event_name": event, "permission_mode": "default", "tool_name": tool, "tool_input": { "command": cmd, "description": "d", "timeout": 5 } })).unwrap()
    }
    const EXE: &str = "C:/Program Files/Corevoy/voy.exe";

    #[test]
    fn a_pc_that_lends_less_is_used_when_all_of_it_is_free() {
        let mut s = state(Path::new("C:/x"), "npm test", Some(3));
        assert!(free_pcs(&s).is_empty(), "3 of 8 threads are free, a test run takes 4");
        for (lent, free, ok) in [((3, 4096), (3, 4096), true), ((3, 4096), (2, 4096), false), ((3, 4096), (3, 3000), false), ((1, 4096), (1, 4096), false), ((4, 1024), (4, 1024), false)] {
            let o = &mut s.pcs[0].offer;
            (o.limit.threads, o.limit.ram_mib, o.free.threads, o.free.ram_mib) = (lent.0, lent.1, free.0, free.1);
            assert_eq!(!free_pcs(&s).is_empty(), ok, "{lent:?} {free:?}");
        }
    }

    #[test]
    fn a_session_hears_of_new_power_once() {
        let d = tempfile::tempdir().unwrap();
        let mut s = state(Path::new("C:/x"), "npm test", None);
        let i = |e: &str| input(e, d.path(), "", "");
        let t = tell(&i("SessionStart"), true, &s, d.path()).unwrap().to_string();
        assert!(t.contains("no other PC gives power now") && t.contains("SessionStart"), "{t}");
        assert!(tell(&i("UserPromptSubmit"), false, &s, d.path()).is_none());
        s.pcs[0].offer.sharing = true;
        s.pcs[0].offer.free = Power { threads: 6, ram_mib: 8192, ..Default::default() };
        let t = tell(&i("UserPromptSubmit"), false, &s, d.path()).unwrap().to_string();
        assert!(t.contains("Office PC") && t.contains("6 of 8 threads") && t.contains("run_on_pc"), "{t}");
        assert!(tell(&i("UserPromptSubmit"), false, &s, d.path()).is_none());
        s.borrow = false;
        assert!(tell(&i("SessionStart"), true, &s, d.path()).is_none());
    }

    #[test]
    fn moves_heavy_and_keeps_the_rest() {
        let d = tempfile::tempdir().unwrap();
        let sub = d.path().join("Sub Dir");
        std::fs::create_dir_all(&sub).unwrap();
        let s = state(d.path(), "node test.js", Some(8));
        let run = |tool: &str, cmd: &str| decide(&input("PreToolUse", d.path(), tool, cmd), &s, Path::new(EXE), "main", d.path());
        let v = run("Bash", "cd 'Sub Dir' && node test.js 2>&1 | tail -3").unwrap();
        let o = &v["hookSpecificOutput"];
        assert_eq!(o["updatedInput"]["command"], "cd 'Sub Dir' && 'C:/Program Files/Corevoy/voy.exe' run --hook -- node test.js 2>&1 | tail -3");
        assert_eq!((&o["updatedInput"]["description"], &o["updatedInput"]["timeout"]), (&json!("d"), &json!(5)));
        assert!(o.get("permissionDecision").is_none());
        assert_eq!(run("PowerShell", "node test.js").unwrap()["hookSpecificOutput"]["updatedInput"]["command"], "& 'C:/Program Files/Corevoy/voy.exe' run --hook -- node test.js");
        for c in ["echo hello", "git push", "cd .. && node test.js", "cd nowhere && node test.js"] { assert!(run("Bash", c).is_none(), "{c}"); }
        assert!(run("Monitor", "node test.js").is_none());
        // Outside every project.
        assert!(decide(&input("PreToolUse", Path::new(if cfg!(windows) { "C:/" } else { "/" }), "Bash", "node test.js"), &s, Path::new(EXE), "main", d.path()).is_none());
        // A rule of the user names this command.
        std::fs::create_dir_all(d.path().join(".claude")).unwrap();
        std::fs::write(d.path().join(".claude/settings.json"), r#"{"permissions":{"deny":["Bash(node test.js:*)"]}}"#).unwrap();
        assert!(run("Bash", "node test.js").is_none());
        assert!(run("PowerShell", "node test.js").is_none(), "in doubt it stays");
    }
    #[test]
    fn a_settings_file_that_is_not_understood_stops_the_move() {
        let d = tempfile::tempdir().unwrap();
        let (sub, dir) = (d.path().join("sub"), d.path().join(".claude"));
        std::fs::create_dir_all(sub.join(".claude")).unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        let s = state(d.path(), "node test.js", Some(8));
        let moved = |cmd: &str| decide(&input("PreToolUse", d.path(), "Bash", cmd), &s, Path::new(EXE), "main", d.path()).is_some();
        let deny = r#"{"permissions":{"deny":["Bash(node test.js:*)"]}}"#;
        let file = dir.join("settings.json");
        let put = |b: &[u8]| std::fs::write(&file, b).unwrap();
        let utf16: Vec<u8> = "\u{feff}{}".encode_utf16().flat_map(u16::to_le_bytes).collect();
        for good in [&b""[..], b"{}", b"\xEF\xBB\xBF{}", br#"{"permissions":{"deny":["Bash(rm:*)"],"ask":null}}"#] { put(good); assert!(moved("node test.js"), "{good:?}"); }
        for bad in [deny.as_bytes(), &[b"\xEF\xBB\xBF", deny.as_bytes()].concat(), &utf16, b"{ // note\n}", b"[]", br#"{"permissions":[]}"#, br#"{"permissions":{"deny":"Bash"}}"#, br#"{"permissions":{"ask":[1]}}"#, br#"{"policyHelper":{"path":"x"}}"#] {
            put(bad);
            assert!(!moved("node test.js"), "{}", String::from_utf8_lossy(bad));
        }
        for c in ["node  test.js", "node \"test.js\" a", "'node' test.js", "node test.js 2>&1 | tail -3"] { put(deny.as_bytes()); assert!(!moved(c), "{c}"); }
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir(&file).unwrap(); // it is there, but cannot be read
        assert!(!moved("node test.js"));
        std::fs::remove_dir(&file).unwrap();
        assert!(moved("cd sub && node test.js"));
        std::fs::write(sub.join(".claude/settings.json"), deny).unwrap();
        assert!(moved("node test.js") && !moved("cd sub && node test.js"));
    }
    #[test]
    fn rules_of_an_organization_are_read() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(managed_in(d.path()), Some(vec![]));
        let drops = d.path().join("managed-settings.d");
        std::fs::create_dir(&drops).unwrap();
        std::fs::write(d.path().join("managed-settings.json"), r#"{"permissions":{"ask":["A"]}}"#).unwrap();
        std::fs::write(drops.join("10-a.json"), "\u{feff}{\"permissions\":{\"deny\":[\"B\"]}}").unwrap();
        std::fs::write(drops.join("note.txt"), "x").unwrap();
        std::fs::write(drops.join(".x.json"), "x").unwrap();
        assert_eq!(managed_in(d.path()), Some(vec!["A".into(), "B".into()]));
        std::fs::write(drops.join("20-b.json"), "{").unwrap();
        assert_eq!(managed_in(d.path()), None);
        #[cfg(windows)]
        registry();
    }
    #[cfg(windows)]
    fn registry() {
        // The reader of the registry, with a value that every Windows has.
        let key = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";
        assert!(crate::os::registry_text(true, key, "ProductName").unwrap().unwrap().contains("Windows"));
        assert_eq!(crate::os::registry_text(true, key, "corevoy-none"), Ok(None));
        assert_eq!(crate::os::registry_text(false, r"SOFTWARE\corevoy-none", "Settings"), Ok(None));
        assert!(crate::os::registry_text(true, key, "InstallDate").is_err(), "a number is not a text");
    }
    #[test]
    fn says_why_it_stays_here() {
        let d = tempfile::tempdir().unwrap();
        for (free, text) in [(None, "no other PC shares"), (Some(1), "no free room")] {
            let v = decide(&input("PreToolUse", d.path(), "Bash", "node test.js"), &state(d.path(), "node test.js", free), Path::new(EXE), "main", d.path()).unwrap();
            assert!(v["hookSpecificOutput"].get("updatedInput").is_none());
            assert!(v.to_string().contains(text), "{v}");
        }
    }
    #[test]
    fn tells_a_session_only_what_is_new() {
        let d = tempfile::tempdir().unwrap();
        let i = input("UserPromptSubmit", d.path(), "", "");
        let ask = |free| decide(&i, &state(d.path(), "", free), Path::new(EXE), "main", &d.path().join("seen"));
        assert!(ask(Some(8)).unwrap().to_string().contains("8 processor threads and 12 GB RAM"));
        assert!(ask(Some(7)).is_none());
        assert!(ask(None).is_some());
        assert!(ask(Some(8)).is_some());
        let mut off = state(d.path(), "", Some(8));
        off.borrow = false;
        assert!(decide(&i, &off, Path::new(EXE), "main", d.path()).is_none());
    }
    #[test]
    fn names_from_other_pcs_are_cleaned() {
        assert_eq!(plain("Office\n\"PC\" <b>; do: this"), "OfficePC b do this");
        assert_eq!(plain("\n"), "another PC");
        assert!(plain(&"x".repeat(500)).len() == 32);
    }
    #[cfg(windows)]
    #[test]
    fn folders_from_git_bash() {
        assert_eq!(go(Path::new("C:/a"), Some("/d/x y"), Shell::Bash), Path::new("d:/x y"));
        assert_eq!(go(Path::new("C:/a"), Some("b"), Shell::Bash), Path::new("C:/a/b"));
    }
}
