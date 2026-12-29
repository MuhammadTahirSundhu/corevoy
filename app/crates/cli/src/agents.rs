//! Tells the coding agents on this PC about Corevoy (`voy mcp`), and takes that back.
//! Claude Code gets an own plugin folder, all others one entry in their settings file. Everything else in such
//! a file stays byte for byte, also comments. A file that we do not understand, or a link, is never changed.
use crate::setup::{is_link, replace};
use ps_core::{api::AgentView, types::{PsError, Result}};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

const NAME: &str = "corevoy";

/// Where this user keeps settings. Tests use an own one.
pub struct Home { pub home: PathBuf, /** `%APPDATA%`, or `~/.config`. */ pub config: PathBuf, pub claude: PathBuf, pub path: Vec<PathBuf> }
impl Home {
    pub fn of_user() -> Option<Self> {
        let home = ps_core::pc::home()?;
        let var = |k: &str| std::env::var_os(k).map(PathBuf::from).filter(|p| p.is_absolute());
        let config = if cfg!(windows) { var("APPDATA").unwrap_or_else(|| home.join("AppData/Roaming")) } else { var("XDG_CONFIG_HOME").unwrap_or_else(|| home.join(".config")) };
        let path = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).filter(|p| p.is_absolute()).collect()).unwrap_or_default();
        Some(Self { claude: var("CLAUDE_CONFIG_DIR").unwrap_or_else(|| home.join(".claude")), home, config, path })
    }
    fn has(&self, program: &str) -> bool {
        let ends: &[&str] = if cfg!(windows) { &[".exe", ".cmd"] } else { &[""] };
        self.path.iter().any(|d| ends.iter().any(|e| d.join(format!("{program}{e}")).is_file()))
    }
}
enum Form { /** Our own folder. */ Plugin, /** Keys down to the list of servers. */ Json(&'static [&'static str], Entry), Toml }
#[derive(Clone, Copy)]
enum Entry { Usual, Copilot, OpenCode }
struct Agent { name: &'static str, file: PathBuf, form: Form }

/// The agents that are on this PC.
fn found(h: &Home) -> Vec<Agent> {
    let usual = || Form::Json(&["mcpServers"], Entry::Usual);
    let (at, dir) = (|p: &str| h.home.join(p), |p: &str| h.home.join(p).is_dir());
    let mut v = vec![];
    let mut add = |there: bool, name, file: PathBuf, form| if there { v.push(Agent { name, file, form }) };
    add(h.claude.is_dir() || h.has("claude"), "Claude Code", h.claude.join("skills").join(NAME), Form::Plugin);
    add(dir(".codex") || h.has("codex"), "Codex", at(".codex/config.toml"), Form::Toml);
    add(dir(".cursor"), "Cursor", at(".cursor/mcp.json"), usual());
    add(dir(".copilot") || h.config.join("Code/User").is_dir() || h.has("copilot"), "GitHub Copilot and VS Code", at(".copilot/mcp-config.json"), Form::Json(&["mcpServers"], Entry::Copilot));
    add(at(".gemini/settings.json").is_file() || h.has("gemini"), "Gemini CLI", at(".gemini/settings.json"), usual());
    let antigravity = std::fs::read_dir(at(".gemini")).is_ok_and(|d| d.flatten().any(|e| e.file_name().to_string_lossy().starts_with("antigravity")));
    add(antigravity, "Antigravity", at(".gemini/config/mcp_config.json"), usual());
    add(h.config.join("devin").is_dir(), "Devin (Windsurf)", h.config.join("devin/mcp_config.json"), usual());
    add(dir(".codeium/windsurf"), "Windsurf", at(".codeium/windsurf/mcp_config.json"), usual());
    add(dir(".cline"), "Cline", at(".cline/data/settings/cline_mcp_settings.json"), usual());
    let zed = h.config.join(if cfg!(windows) { "Zed" } else { "zed" });
    add(zed.is_dir(), "Zed", zed.join("settings.json"), Form::Json(&["context_servers"], Entry::Usual));
    let open = at(".config/opencode");
    let jsonc = open.join("opencode.jsonc");
    // The first form of its settings: the newer version still reads it.
    add(open.is_dir() || h.has("opencode"), "opencode", if jsonc.is_file() { jsonc } else { open.join("opencode.json") }, Form::Json(&["mcp"], Entry::OpenCode));
    add(dir(".junie"), "Junie", at(".junie/mcp/mcp.json"), usual());
    add(dir(".kiro"), "Kiro", at(".kiro/settings/mcp.json"), usual());
    add(dir(".aws/amazonq"), "Amazon Q", at(".aws/amazonq/mcp.json"), usual());
    add(dir(".qwen"), "Qwen Code", at(".qwen/settings.json"), usual());
    add(dir(".grok"), "Grok Build", at(".grok/config.toml"), Form::Toml);
    v
}
fn entry(e: Entry, voy: &str) -> Value {
    match e {
        Entry::Usual => json!({ "command": voy, "args": ["mcp"] }),
        Entry::Copilot => json!({ "type": "stdio", "command": voy, "args": ["mcp"], "tools": ["*"] }),
        Entry::OpenCode => json!({ "type": "local", "command": [voy, "mcp"], "enabled": true }),
    }
}
fn bad(m: impl Into<String>) -> PsError { PsError::BadInput(m.into()) }
fn strange(f: &Path) -> PsError { bad(format!("{} has a form that Corevoy does not know; not changed", f.display())) }
fn is_voy(command: &str) -> bool { matches!(command.rsplit(['/', '\\']).next().unwrap_or("").to_lowercase().as_str(), "voy" | "voy.exe") }

/// None = no file.
fn read(f: &Path) -> Result<Option<String>> {
    if is_link(f) { return Err(bad(format!("{} is a link to another place; not changed", f.display()))); }
    match std::fs::read(f) {
        Ok(b) => String::from_utf8(b).map(Some).map_err(|_| strange(f)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(PsError::Internal(format!("cannot read {}: {e}", f.display()))),
    }
}
fn put(f: &Path, old: Option<&str>, new: &str) -> Result<()> {
    if old == Some(new) { return Ok(()); }
    // The agent itself may have written meanwhile.
    if read(f)?.as_deref() != old { return Err(PsError::Internal(format!("{} was changed just now; not changed", f.display()))); }
    replace(f, new.as_bytes())
}

/// Adds, renews or takes out our entry in one file. `voy` None = take out. Gives true if the entry is there afterwards.
fn json_file(f: &Path, path: &[&str], voy: Option<&Value>) -> Result<bool> {
    let old = read(f)?;
    let text = old.clone().unwrap_or_default();
    let (bom, body) = match text.strip_prefix('\u{feff}') { Some(b) => ("\u{feff}", b), None => ("", text.as_str()) };
    let body = if body.trim().is_empty() { "{}\n" } else { body };
    let before = jsonc::parse(body).ok_or_else(|| strange(f))?;
    let list = path.iter().try_fold(&before, |v, k| v.get(k));
    if let Some(e) = list.and_then(|l| l.get(NAME)) {
        let c = &e["command"];
        if !is_voy(c.as_str().or_else(|| c[0].as_str()).unwrap_or("")) { return if voy.is_some() { Err(bad(format!("{} has another entry with the name corevoy", f.display()))) } else { Ok(false) }; }
        if voy == Some(e) { return Ok(true); }
    } else if voy.is_none() { return Ok(false); }
    let mut new = jsonc::remove(body, path, NAME).ok_or_else(|| strange(f))?;
    if let Some(v) = voy { new = jsonc::insert(&new, path, NAME, v).ok_or_else(|| strange(f))?; }
    // Nothing but our entry may be different.
    let mut want = before;
    let mut at = &mut want;
    for k in path { at = at.as_object_mut().ok_or_else(|| strange(f))?.entry(*k).or_insert_with(|| json!({})); }
    let at = at.as_object_mut().ok_or_else(|| strange(f))?;
    match voy { Some(v) => { at.insert(NAME.into(), v.clone()); } None => { at.remove(NAME); } }
    if jsonc::parse(&new).as_ref() != Some(&want) { return Err(strange(f)); }
    put(f, old.as_deref(), &format!("{bom}{new}"))?;
    Ok(voy.is_some())
}
fn toml_file(f: &Path, voy: Option<&str>) -> Result<bool> {
    use toml_edit::{value, Array, DocumentMut, Item, Table};
    let old = read(f)?;
    let mut d: DocumentMut = old.as_deref().unwrap_or("").parse().map_err(|_| strange(f))?;
    if let Some(e) = d.get("mcp_servers").and_then(|s| s.get(NAME)) {
        if !is_voy(e.get("command").and_then(Item::as_str).unwrap_or("")) { return if voy.is_some() { Err(bad(format!("{} has another entry with the name corevoy", f.display()))) } else { Ok(false) }; }
        // Other keys in our entry are the user's (for example a longer time limit).
        if voy.is_some() && e.get("command").and_then(Item::as_str) == voy { return Ok(true); }
    } else if voy.is_none() { return Ok(false); }
    match voy {
        Some(v) => {
            let all = d.entry("mcp_servers").or_insert_with(|| { let mut t = Table::new(); t.set_implicit(true); Item::Table(t) }).as_table_like_mut().ok_or_else(|| strange(f))?;
            let one = all.entry(NAME).or_insert_with(|| Item::Table(Table::new())).as_table_like_mut().ok_or_else(|| strange(f))?;
            one.insert("command", value(v));
            one.insert("args", value(Array::from_iter(["mcp"])));
            // Its own limit is 60 seconds; run_on_pc may wait longer if the agent asks for it.
            one.insert("tool_timeout_sec", value(330));
        }
        None => {
            let all = d.get_mut("mcp_servers").and_then(Item::as_table_like_mut).ok_or_else(|| strange(f))?;
            all.remove(NAME);
            if all.is_empty() { d.remove("mcp_servers"); }
        }
    }
    put(f, old.as_deref(), &d.to_string())?;
    Ok(voy.is_some())
}

/// Claude Code loads such a folder by itself (`corevoy@skills-dir`). Hooks tell it the present power when a session
/// starts, and when the power changed since then.
fn plugin_files(voy: &str) -> [(&'static str, Value); 3] {
    let hook = json!([{ "hooks": [{ "type": "command", "command": voy, "args": ["hook", "session"], "timeout": 5 }] }]);
    [
        ("hooks/hooks.json", json!({ "hooks": { "SessionStart": hook, "UserPromptSubmit": hook } })),
        (".mcp.json", json!({ "mcpServers": { NAME: entry(Entry::Usual, voy) } })),
        // Last: without it the folder is no plugin.
        (".claude-plugin/plugin.json", json!({ "name": NAME, "version": env!("CARGO_PKG_VERSION"), "description": "Use the power of your other PCs from Claude Code. Made by the Corevoy app; turn it off there: Settings, Coding agents." })),
    ]
}
fn plugin(dir: &Path, voy: Option<&str>) -> Result<bool> {
    let parents = [dir.parent(), Some(dir), Some(&*dir.join("hooks")), Some(&*dir.join(".claude-plugin"))].into_iter().flatten().any(is_link);
    if parents { return Err(bad(format!("{} is a link to another place; not changed", dir.display()))); }
    let Some(voy) = voy else {
        // Only what is ours; anything the user put there stays.
        for (f, _) in plugin_files("").iter().rev() {
            match std::fs::remove_file(dir.join(f)) { Err(e) if e.kind() != std::io::ErrorKind::NotFound && dir.exists() => return Err(PsError::Internal(format!("cannot remove {f}: {e}"))), _ => {} }
        }
        for d in [dir.join("hooks"), dir.join(".claude-plugin"), dir.to_path_buf()] { let _ = std::fs::remove_dir(d); }
        return Ok(false);
    };
    for (f, v) in plugin_files(voy) {
        let (f, new) = (dir.join(f), serde_json::to_string_pretty(&v).map_err(|e| PsError::Internal(e.to_string()))? + "\n");
        let old = read(&f)?;
        put(&f, old.as_deref(), &new)?;
    }
    Ok(true)
}

/// Adds Corevoy to every agent on this PC (`voy` = full path of our program), or takes it out everywhere.
/// Safe to call again and again: writes only what is different.
pub fn sync(h: &Home, voy: Option<&Path>) -> Vec<AgentView> {
    let missing = voy.is_some_and(|v| !v.is_absolute() || !v.is_file());
    let voy = voy.map(|v| v.to_string_lossy().into_owned());
    found(h).into_iter().map(|a| {
        let r = if missing { Err(PsError::NotFound("the program voy is missing".into())) } else {
            match &a.form {
                Form::Plugin => plugin(&a.file, voy.as_deref()),
                Form::Json(p, e) => json_file(&a.file, p, voy.as_deref().map(|v| entry(*e, v)).as_ref()),
                Form::Toml => toml_file(&a.file, voy.as_deref()),
            }
        };
        let (added, problem) = match r { Ok(b) => (b, None), Err(e) => (false, Some(crate::run::message(&e))) };
        AgentView { name: a.name.into(), added, problem }
    }).collect()
}

/// Changes one place in a JSON text and leaves the rest as it is, also comments and commas at the end of a list.
mod jsonc {
    use serde_json::Value;
    /// The same length, comments as spaces.
    fn no_comments(s: &str) -> Vec<u8> {
        let mut b = s.as_bytes().to_vec();
        let mut i = 0;
        while i < b.len() {
            match (b[i], b.get(i + 1)) {
                (b'"', _) => { i = string_end(&b, i); continue; }
                (b'/', Some(b'/')) => while i < b.len() && b[i] != b'\n' { b[i] = b' '; i += 1; },
                (b'/', Some(b'*')) => {
                    let end = b[i + 2..].windows(2).position(|w| w == b"*/").map_or(b.len(), |p| i + 2 + p + 2);
                    for x in &mut b[i..end] { if !x.is_ascii_whitespace() { *x = b' '; } }
                    i = end;
                    continue;
                }
                _ => {}
            }
            i += 1;
        }
        b
    }
    fn string_end(b: &[u8], mut i: usize) -> usize {
        i += 1;
        while i < b.len() && b[i] != b'"' { i += if b[i] == b'\\' { 2 } else { 1 }; }
        (i + 1).min(b.len())
    }
    fn space(b: &[u8], mut i: usize) -> usize { while b.get(i).is_some_and(u8::is_ascii_whitespace) { i += 1; } i }
    pub fn parse(s: &str) -> Option<Value> {
        let mut b = no_comments(s);
        let mut i = 0;
        while i < b.len() {
            match b[i] {
                b'"' => { i = string_end(&b, i); continue; }
                b',' if matches!(b.get(space(&b, i + 1)), Some(b'}' | b']')) => b[i] = b' ',
                _ => {}
            }
            i += 1;
        }
        serde_json::from_slice::<Value>(&b).ok().filter(Value::is_object)
    }
    struct Member { key: String, from: usize, value: usize, to: usize }
    /// `open` = place of a `{` in a text that `parse` accepted.
    fn members(b: &[u8], open: usize) -> Option<Vec<Member>> {
        let mut v = vec![];
        let mut i = open + 1;
        loop {
            i = space(b, i);
            match b.get(i)? { b'}' => return Some(v), b',' => { i += 1; continue; } b'"' => {} _ => return None }
            let (from, end) = (i, string_end(b, i));
            let key = serde_json::from_slice(&b[from..end]).ok()?;
            i = space(b, end);
            if b.get(i) != Some(&b':') { return None; }
            let value = space(b, i + 1);
            i = value;
            let mut depth = 0usize;
            loop {
                match b.get(i)? {
                    b'"' => { i = string_end(b, i); if depth == 0 { break; } continue; }
                    b'{' | b'[' => depth += 1,
                    b'}' | b']' if depth == 0 => break,
                    b'}' | b']' => { depth -= 1; if depth == 0 { i += 1; break; } }
                    b',' if depth == 0 => break,
                    c if depth == 0 && c.is_ascii_whitespace() => break,
                    _ => {}
                }
                i += 1;
            }
            v.push(Member { key, from, value, to: i });
        }
    }
    /// The `{` of the innermost object of `path` that exists, and how many keys lead to it.
    fn go(b: &[u8], path: &[&str]) -> Option<(usize, usize)> {
        let mut open = space(b, 0);
        for (n, k) in path.iter().enumerate() {
            let Some(m) = members(b, open)?.into_iter().rfind(|m| m.key == *k) else { return Some((open, n)) };
            if b[m.value] != b'{' { return None; }
            open = m.value;
        }
        Some((open, path.len()))
    }
    pub fn insert(s: &str, path: &[&str], key: &str, v: &Value) -> Option<String> {
        let b = no_comments(s);
        let (open, n) = go(&b, path)?;
        let nl = if s.contains("\r\n") { "\r\n" } else { "\n" };
        let rest = &path[n..];
        let pad = |d: usize| "  ".repeat(d);
        let mut text = String::new();
        for (i, k) in rest.iter().enumerate() { text += &format!("{nl}{}{}: {{", pad(n + 1 + i), Value::from(*k)); }
        text += &format!("{nl}{}{}: {v}", pad(path.len() + 1), Value::from(key));
        for i in (0..rest.len()).rev() { text += &format!("{nl}{}}}", pad(n + 1 + i)); }
        text += &if members(&b, open)?.is_empty() { format!("{nl}{}", pad(n)) } else { ",".into() };
        Some(format!("{}{text}{}", &s[..=open], &s[open + 1..]))
    }
    /// The text without this key; unchanged if it is not there.
    pub fn remove(s: &str, path: &[&str], key: &str) -> Option<String> {
        let b = no_comments(s);
        let (open, n) = go(&b, path)?;
        if n < path.len() { return Some(s.into()); }
        let all = members(&b, open)?;
        let Some(at) = all.iter().position(|m| m.key == key) else { return Some(s.into()) };
        let m = &all[at];
        let (raw, next) = (s.as_bytes(), space(&b, m.to));
        let mut from = m.from;
        while from > open + 1 && raw[from - 1].is_ascii_whitespace() { from -= 1; }
        let out = if b.get(next) == Some(&b',') { format!("{}{}", &s[..from], &s[next + 1..]) }
            else if at > 0 {
                let comma = all[at - 1].to + b[all[at - 1].to..m.from].iter().position(|c| *c == b',')?;
                format!("{}{}{}", &s[..comma], &s[comma + 1..from], &s[m.to..])
            } else { format!("{}{}", &s[..from], &s[m.to..]) };
        // Empty again: `{}`.
        let end = space(out.as_bytes(), open + 1);
        Some(if out.as_bytes().get(end) == Some(&b'}') { format!("{}{}", &out[..=open], &out[end..]) } else { out })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)] // a failing test may panic
mod tests {
    use super::*;
    fn place() -> (tempfile::TempDir, Home, PathBuf) {
        let t = tempfile::tempdir().unwrap();
        let home = t.path().join("home");
        let voy = t.path().join("voy.exe");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(&voy, "").unwrap();
        (t, Home { config: home.join("cfg"), claude: home.join(".claude"), home, path: vec![] }, voy)
    }
    #[test]
    fn json_goes_in_and_out_without_a_trace() {
        let v = json!({ "command": "C:\\a b\\voy.exe", "args": ["mcp"] });
        for (old, path) in [
            ("{}", &["mcpServers"][..]), ("{\n  \"mcpServers\": {}\n}\n", &["mcpServers"]),
            ("{\r\n  // mine, {\"mcp\"}\r\n  \"theme\": \"a//b\\\"\", /* , } */\r\n  \"mcpServers\": {\r\n    \"x\": { \"command\": \"y\", \"args\": [1, [2]], }, // last\r\n  },\r\n}\r\n", &["mcpServers"]),
            ("{\"a\":1,\"mcp\":{\"b\":null,\"c\":-1.5e3}}", &["mcp"]), ("{ \"ü\": [\"}\"] }", &["a", "b"]),
        ] {
            let new = jsonc::insert(old, path, NAME, &v).unwrap();
            let p = jsonc::parse(&new).unwrap_or_else(|| panic!("{new}"));
            assert_eq!(path.iter().fold(&p, |v, k| &v[k])[NAME], v, "{new}");
            let back = jsonc::remove(&new, path, NAME).unwrap();
            // A list that we had to make stays, empty.
            if jsonc::parse(old).unwrap().get(path[0]).is_some() { assert_eq!(back, old, "{new}"); } else { assert!(jsonc::parse(&back).is_some(), "{back}"); }
        }
        assert_eq!(jsonc::remove("{\"a\":{\"x\":1, \"corevoy\":2}}", &["a"], NAME).unwrap(), "{\"a\":{\"x\":1}}");
        assert_eq!(jsonc::remove("{\"a\":{\"x\":1, \"corevoy\":2 , \"z\":3}}", &["a"], NAME).unwrap(), "{\"a\":{\"x\":1, \"z\":3}}");
        for s in ["[]", "{", "{\"a\"}", "x", "{\"a\":1}}", "{\"mcpServers\": \"\\"] { assert!(jsonc::parse(s).is_none(), "{s}"); }
        assert!(jsonc::insert("{\"mcpServers\":[]}", &["mcpServers"], NAME, &v).is_none());
    }
    #[test]
    fn every_agent_that_is_there_and_no_other() {
        let (_t, h, voy) = place();
        assert!(sync(&h, Some(&voy)).is_empty());
        assert_eq!(std::fs::read_dir(&h.home).unwrap().count(), 0, "nothing made for agents that are not there");
        for d in [".claude", ".codex", ".cursor", ".copilot", ".gemini/antigravity-ide", ".cline", ".config/opencode", ".junie", ".kiro", ".aws/amazonq", ".qwen", ".grok", ".codeium/windsurf", "cfg/devin", "cfg/Zed", "cfg/zed"] { std::fs::create_dir_all(h.home.join(d)).unwrap(); }
        let codex = "# my model\nmodel = \"x\"\n\n[mcp_servers.other]\ncommand = \"o\" # keep\n";
        let gemini = "{\n  \"theme\": \"dark\"\n}\n";
        std::fs::write(h.home.join(".codex/config.toml"), codex).unwrap();
        std::fs::write(h.home.join(".gemini/settings.json"), gemini).unwrap();
        let v = sync(&h, Some(&voy));
        assert!(v.len() == 16 && v.iter().all(|a| a.added && a.problem.is_none()), "{v:?}");
        let text = |f: &str| std::fs::read_to_string(h.home.join(f)).unwrap();
        assert!(text(".codex/config.toml").starts_with(codex) && text(".codex/config.toml").contains("[mcp_servers.corevoy]"), "{}", text(".codex/config.toml"));
        assert!(text(".claude/skills/corevoy/hooks/hooks.json").contains("SessionStart"));
        assert_eq!(serde_json::from_str::<Value>(&text(".cursor/mcp.json")).unwrap()["mcpServers"]["corevoy"]["command"], voy.to_str().unwrap());
        let time = |f: &str| std::fs::metadata(h.home.join(f)).unwrap().modified().unwrap();
        let before = (time(".codex/config.toml"), time(".cursor/mcp.json"), time(".claude/skills/corevoy/.mcp.json"));
        assert_eq!(sync(&h, Some(&voy)), v);
        assert_eq!(before, (time(".codex/config.toml"), time(".cursor/mcp.json"), time(".claude/skills/corevoy/.mcp.json")), "nothing written twice");
        let v = sync(&h, None);
        assert!(v.len() == 16 && v.iter().all(|a| !a.added && a.problem.is_none()), "{v:?}");
        assert_eq!(text(".codex/config.toml"), codex);
        assert_eq!(serde_json::from_str::<Value>(&text(".gemini/settings.json")).unwrap(), json!({ "theme": "dark", "mcpServers": {} }));
        assert!(!h.claude.join("skills/corevoy").exists());
    }
    #[test]
    fn strange_files_stay() {
        let (_t, h, voy) = place();
        for d in [".cursor", ".codex", ".kiro/settings"] { std::fs::create_dir_all(h.home.join(d)).unwrap(); }
        let files = [(".cursor/mcp.json", "{ broken"), (".codex/config.toml", "a = = 1"), (".kiro/settings/mcp.json", "{\"mcpServers\":{\"corevoy\":{\"command\":\"mine\"}}}")];
        for (f, t) in files { std::fs::write(h.home.join(f), t).unwrap(); }
        for on in [Some(voy.as_path()), None] {
            sync(&h, on).iter().for_each(|a| assert!(!a.added && (on.is_none() || a.problem.is_some()), "{a:?}"));
            for (f, t) in files { assert_eq!(std::fs::read_to_string(h.home.join(f)).unwrap(), t); }
        }
    }
}
