//! The one check for paths, and what is special about a path. Paths use `/` and are relative to
//! the project. The rules are those of Windows on every system, so all PCs agree.
use ps_core::types::{PsError, Result};

const MAX_PATH: usize = 1024;

fn device(stem: &str) -> bool {
    let s = stem.trim_end().to_ascii_uppercase();
    if matches!(s.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$" | "CLOCK$") { return true; }
    s.strip_prefix("COM").or_else(|| s.strip_prefix("LPT")).is_some_and(|d| {
        let mut c = d.chars();
        matches!((c.next(), c.next()), (Some('0'..='9' | '\u{b9}' | '\u{b2}' | '\u{b3}'), None))
    })
}
/// `GIT~1` can be another name of `.git` on Windows.
fn short_name(c: &str) -> bool {
    let (stem, ext) = c.split_once('.').unwrap_or((c, ""));
    stem.len() <= 8 && ext.len() <= 3 && stem.rsplit_once('~').is_some_and(|(_, n)| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}
fn part(c: &str) -> std::result::Result<(), &'static str> {
    if c.is_empty() { return Err("it has an empty part"); }
    if c == "." || c == ".." { return Err("it leaves the project"); }
    if c.encode_utf16().count() > 255 { return Err("a name is too long"); }
    if c.chars().any(|x| x.is_control() || matches!(x, '\\' | '<' | '>' | ':' | '"' | '|' | '?' | '*')) { return Err("it has a character that Windows does not allow"); }
    // Characters that turn the text around: `exe.txt` could be a program.
    if c.chars().any(|x| matches!(x, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')) { return Err("it has a hidden character"); }
    if c.ends_with('.') || c.ends_with(' ') { return Err("a name ends with a dot or a space"); }
    if device(c.split('.').next().unwrap_or(c)) { return Err("it is a device name of Windows"); }
    if short_name(c) { return Err("it is a short name of Windows"); }
    Ok(())
}
/// The one path check. No absolute path, `..`, drive, device name, `:` stream, trailing dot or
/// space, or short name. Case twins need the whole list: see `Manifest::check`.
pub fn check(p: &str) -> Result<()> {
    let why = if p.len() > MAX_PATH { Err("it is too long") } else { p.split('/').try_for_each(part) };
    why.map_err(|w| PsError::BadInput(format!("The path \"{}\" is not allowed: {w}", p.chars().filter(|c| !c.is_control()).take(120).collect::<String>())))
}

/// Two paths with the same `fold` are the same file on Windows.
pub fn fold(p: &str) -> String {
    p.chars().map(|c| { let mut u = c.to_uppercase(); match (u.next(), u.next()) { (Some(x), None) => x, _ => c } }).collect()
}

/// Folders that are never sent: they are big and can be made again, or belong to this PC.
pub fn skipped_dir(name: &str) -> bool {
    matches!(name.to_lowercase().as_str(),
        ".git" | ".hg" | ".svn" | "node_modules" | "bower_components" | "target" | ".venv" | "venv" | "__pycache__" | ".tox" | ".nox"
        | ".mypy_cache" | ".pytest_cache" | ".ruff_cache" | ".gradle" | ".next" | ".nuxt" | ".svelte-kit" | ".turbo" | ".parcel-cache"
        | ".angular" | ".terraform" | ".dart_tool" | ".vs" | ".ps-tmp")
}
/// Name of the folder for half-written files, inside the project so that a rename is one step.
pub(crate) const TMP: &str = ".ps-tmp";

/// Passwords and keys, by name. Not sent unless the user allows it for the project.
pub fn secret(p: &str) -> bool {
    let p = p.to_lowercase();
    let (dir, name) = p.rsplit_once('/').unwrap_or(("", &p));
    let (stem, ext) = name.rsplit_once('.').unwrap_or((name, ""));
    let example = ["example", "sample", "template", "dist", "defaults", "schema"].iter().any(|e| name.split(['.', '-', '_']).any(|x| x == *e));
    if name.starts_with(".env") && name[4..].chars().next().is_none_or(|c| !c.is_alphanumeric()) && name != ".envrc" { return !example; }
    if ext == "env" && !example { return true; }
    if matches!(ext, "pem" | "key" | "p12" | "pfx" | "jks" | "keystore" | "ppk" | "kdbx" | "tfstate" | "tfvars" | "ovpn" | "agekey") { return !example; }
    if name.starts_with("id_") && (ext.is_empty() || ext == "pub") && !name.ends_with('_') { return true; }
    if matches!(name, ".netrc" | "_netrc" | ".pgpass" | ".pypirc" | ".git-credentials" | ".htpasswd" | ".vault-token" | "credentials" | "kubeconfig" | ".envrc" | "service-account" | ".my.cnf") { return true; }
    let config = matches!(ext, "json" | "yml" | "yaml" | "toml" | "ini" | "csv" | "txt" | "xml" | "properties");
    if config && !example && (matches!(stem, "credentials" | "secrets" | "secret" | ".secrets" | "service-account" | "serviceaccount" | "firebase-adminsdk") || stem.starts_with("client_secret") || stem.starts_with("service-account") || stem.starts_with("credentials.") || stem.starts_with("secrets.")) { return true; }
    dir.split('/').any(|d| matches!(d, ".ssh" | ".aws" | ".gnupg" | ".kube" | ".azure")) || (dir.ends_with(".docker") && name == "config.json")
}
/// Files whose name alone does not tell if they hold a password.
pub(crate) fn maybe_secret(p: &str) -> bool {
    let name = p.rsplit('/').next().unwrap_or(p).to_lowercase();
    matches!(name.as_str(), ".npmrc" | ".yarnrc" | ".yarnrc.yml" | "nuget.config" | "pip.conf" | ".condarc" | ".cargo-credentials.toml")
}
/// Does the content of such a file hold a password? `${NAME}` is only a reference.
pub(crate) fn holds_token(bytes: &[u8]) -> bool {
    String::from_utf8_lossy(bytes).lines().map(|l| l.trim().to_lowercase()).filter(|l| !l.starts_with('#') && !l.starts_with(';')).any(|l| {
        let key = ["_authtoken", "_auth", "_password", "npmauthtoken", "npmauthident", "cleartextpassword", "\"password\""].iter().any(|k| l.contains(k));
        (key && !l.contains("${")) || l.split_once("://").is_some_and(|(_, r)| r.split('/').next().is_some_and(|host| host.contains('@') && host.contains(':') && !host.contains("${")))
    })
}
/// `-----BEGIN ... PRIVATE KEY-----` at the start, whatever the file is called.
pub(crate) fn is_private_key(head: &[u8]) -> bool {
    let line = head.split(|b| *b == b'\n').next().unwrap_or(head);
    line.starts_with(b"-----BEGIN ") && line.windows(11).any(|w| w == b"PRIVATE KEY")
}

/// A returned file that could run by itself or be started by accident: it waits for the user.
/// Also by content: programs for Windows, Linux and macOS, and shortcuts. (`apply` adds: scripts
/// that are newly executable.)
pub fn needs_review(p: &str, bytes: &[u8]) -> bool {
    needs_review_path(p) || program(bytes) || (is_package_json(p) && own_scripts(bytes).is_none_or(|s| !s.is_empty()))
}
pub(crate) fn needs_review_path(p: &str) -> bool {
    let p = p.to_lowercase();
    let parts: Vec<&str> = p.split('/').collect();
    let name = parts.last().copied().unwrap_or_default();
    // A whole folder, at any depth.
    if parts.iter().any(|d| matches!(*d, ".git" | ".hg" | ".svn" | ".claude" | ".codex" | ".cursor" | ".vscode" | ".idea" | ".vs" | ".zed" | ".fleet" | ".run" | ".husky" | ".githooks" | ".github" | ".gitlab" | ".circleci" | ".buildkite" | ".devcontainer" | ".cargo" | ".mvn" | ".yarn" | ".ssh"
        | ".gemini" | ".windsurf" | ".clinerules" | ".roo" | ".kiro" | ".continue" | ".opencode" | ".agents" | ".amazonq" | ".augment" | ".junie" | ".trae" | ".ipython" | ".jupyter")) { return true; }
    // What AI tools read as orders, by itself.
    if matches!(name, "claude.md" | "claude.local.md" | "agents.md" | "agents.override.md" | "agent.md" | "gemini.md" | "warp.md" | "copilot-instructions.md" | ".cursorrules" | ".windsurfrules" | ".clinerules" | ".roorules" | ".goosehints" | ".rules" | ".aider.conf.yml"
        | ".claude.json" | "opencode.json" | "opencode.jsonc") { return true; }
    // Run or read by a tool as soon as it starts in this folder, or when packages are installed.
    if matches!(name, "binding.gyp" | ".pnp.cjs" | ".pnp.js" | ".pnp.loader.mjs" | ".pnpmfile.mjs" | "package.json5" | "package.yaml" | "bunfig.toml" | "rust-toolchain" | "rust-toolchain.toml" | "mise.toml" | ".mise.toml" | "mise.local.toml" | ".mise.local.toml" | ".devcontainer.json"
        | ".vimrc" | ".exrc" | ".nvimrc" | ".nvim.lua" | ".lvimrc" | ".gdbinit" | ".lldbinit" | ".dir-locals.el" | ".rprofile" | ".irbrc" | ".pryrc" | ".pdbrc" | ".octaverc" | "ipython_config.py" | "jupyter_notebook_config.py" | "jupyter_server_config.py" | "jupyter_lab_config.py"
        | "directory.solution.props" | "directory.solution.targets" | "directory.build.rsp" | "msbuild.rsp") || name.ends_with("proj.user") { return true; }
    // Windows looks in the open folder before PATH and also starts .js there: `git` would be git.js.
    if parts.len() == 1 && name.strip_suffix(".js").is_some_and(|n| TOOLS.contains(&n)) { return true; }
    if matches!(name, ".gitmodules" | ".gitconfig" | ".gitattributes" | ".mcp.json" | ".envrc" | ".npmrc" | ".yarnrc" | ".yarnrc.yml" | ".pnpmfile.cjs" | ".pre-commit-config.yaml" | "lefthook.yml" | "lefthook.yaml" | ".lefthook.yml"
        | ".gitlab-ci.yml" | ".travis.yml" | "jenkinsfile" | "azure-pipelines.yml" | "bitbucket-pipelines.yml" | ".drone.yml" | "appveyor.yml" | ".appveyor.yml"
        | ".bashrc" | ".bash_profile" | ".profile" | ".zshrc" | ".zshenv" | "desktop.ini" | "autorun.inf" | "sitecustomize.py" | "usercustomize.py" | "directory.build.props" | "directory.build.targets") { return true; }
    let ext = name.rsplit_once('.').map_or("", |x| x.1);
    matches!(ext, "exe" | "dll" | "com" | "scr" | "bat" | "cmd" | "ps1" | "psm1" | "psd1" | "vbs" | "vbe" | "jse" | "wsf" | "wsh" | "hta" | "msi" | "msp" | "msix" | "msixbundle" | "appx" | "appxbundle" | "appinstaller" | "cpl" | "lnk" | "url" | "website"
        | "reg" | "inf" | "jar" | "pif" | "sys" | "ocx" | "drv" | "gadget" | "chm" | "scf" | "application" | "settingcontent-ms" | "library-ms" | "search-ms" | "node" | "pyd" | "so" | "dylib" | "xll" | "code-workspace" | "pth" | "msc" | "desktop" | "command")
}
/// Commands that people type in a project folder.
const TOOLS: &[&str] = &["git", "gh", "npm", "npx", "node", "corepack", "pnpm", "pnpx", "yarn", "yarnpkg", "bun", "bunx", "deno", "python", "python3", "py", "pip", "pip3", "pipx", "uv", "uvx", "poetry", "conda", "cargo", "rustc", "rustup", "go", "java", "javac", "mvn",
    "gradle", "dotnet", "msbuild", "make", "cmake", "ninja", "docker", "docker-compose", "podman", "kubectl", "terraform", "claude", "codex", "gemini", "cursor", "aider", "corevoy", "wsl", "bash", "sh", "ssh", "scp", "curl", "wget", "cmd", "powershell", "pwsh", "where", "ls", "ping"];

/// Parts of a Git folder, as `fold` gives them.
pub(crate) fn git_part(folded: &str) -> bool { matches!(folded, "HEAD" | "OBJECTS" | "REFS" | "COMMONDIR" | "CONFIG" | "CONFIG.WORKTREE" | "HOOKS" | "PACKED-REFS" | "INFO") }
/// The places in `p` where a folder has such a part: (the folder, the folded name of the part).
pub(crate) fn git_places(p: &str) -> impl Iterator<Item = (&str, String)> {
    let mut at = 0;
    p.split('/').filter_map(move |c| {
        let dir = &p[..at.max(1) - 1];
        at += c.len() + 1;
        if c.len() > 24 { return None; }
        let f = fold(c);
        git_part(&f).then_some((dir, f))
    })
}
fn program(b: &[u8]) -> bool {
    const LINK: &[u8] = b"L\0\0\0\x01\x14\x02\0";
    b.starts_with(b"MZ") || b.starts_with(b"\x7fELF") || b.starts_with(LINK)
        || [[0xfe, 0xed, 0xfa, 0xce], [0xfe, 0xed, 0xfa, 0xcf], [0xce, 0xfa, 0xed, 0xfe], [0xcf, 0xfa, 0xed, 0xfe], [0xca, 0xfe, 0xba, 0xbe]].iter().any(|m| b.starts_with(m))
}
pub(crate) fn is_package_json(p: &str) -> bool { p.rsplit('/').next().is_some_and(|n| n.eq_ignore_ascii_case("package.json")) }
/// Scripts that npm runs by itself when packages are installed. None = this cannot be told: npm
/// accepts texts that are refused here (1e999, half surrogates, deep nesting), so they must wait.
pub(crate) fn own_scripts(bytes: &[u8]) -> Option<Vec<(String, String)>> {
    let Ok(serde_json::Value::Object(o)) = serde_json::from_slice(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes)) else { return None };
    if o.contains_key("__proto__") { return None; } // JavaScript could take scripts from there
    let s = match o.get("scripts") { None | Some(serde_json::Value::Null) => return Some(vec![]), Some(serde_json::Value::Object(s)) => s, Some(_) => return None };
    if s.contains_key("__proto__") { return None; }
    Some(s.iter().filter(|(k, _)| matches!(k.as_str(), "preinstall" | "install" | "postinstall" | "pnpm:devPreinstall" | "preprepare" | "prepare" | "postprepare" | "prepublish" | "dependencies")).map(|(k, v)| (k.clone(), v.to_string())).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    #[test]
    fn hostile_paths() {
        for p in ["", "/", "/a", "a/", "a//b", "..", "a/../b", "./a", "a/.", "C:/a", "C:a", "c:", "\\a", "a\\b", "\\\\srv\\x", "\\\\?\\C:\\x", "a:stream", "a/b::$DATA", "NUL", "nul.txt", "a/CON/b", "con .txt", "COM1", "com\u{b9}.x", "LPT9.log", "aux.c",
            "a.", "a ", "a./b", "a /b", "a\0b", "a\nb", "a?b", "a*b", "a<b", "a>b", "a|b", "a\"b", "GIT~1", "GIT~1/hooks/x", "PROGRA~1.TXT", "a\u{202e}txt.exe", "CONIN$"] {
            assert!(check(p).is_err(), "{p:?}");
        }
        assert!(check(&"a".repeat(256)).is_err());
        assert!(check(&"a/".repeat(600)).is_err());
        for p in ["a", "a/b/c.txt", ".gitignore", "..a", "a..b", "...x", "console.log", "com.rs", "COM10", "nulls", "a b/c d", "\u{e9}t\u{e9}/\u{65e5}\u{672c}.md", "file~", "backup~old.txt", "a-long-name~1.txt", "$x", "@a/b", "[id].tsx"] {
            assert!(check(p).is_ok(), "{p:?}");
        }
    }
    #[test]
    fn secrets() {
        for p in [".env", "a/.env.local", ".ENV", ".env.production", "prod.env", "x.pem", "a/server.KEY", "id_rsa", "id_ed25519", ".ssh/config", ".aws/credentials", "credentials.json", "secrets.yaml", ".netrc", "client_secret_123.json", "x.tfstate", ".git-credentials"] { assert!(secret(p), "{p}"); }
        for p in [".env.example", ".env.sample", ".envoy/x", "environment.ts", "id_utils.py", "id_map.json", "credentials.py", "key.rs", "monkey", "keys/index.ts", "secret.rs", ".npmrc", "package.json"] { assert!(!secret(p), "{p}"); }
        assert!(holds_token(b"//registry.npmjs.org/:_authToken=npm_abc"));
        assert!(holds_token(b"registry=https://me:pass@example.org/"));
        assert!(!holds_token(b"# _authToken=x\nregistry=https://registry.npmjs.org/\n//r/:_authToken=${NPM_TOKEN}"));
        assert!(is_private_key(b"-----BEGIN RSA PRIVATE KEY-----\nabc") && !is_private_key(b"-----BEGIN CERTIFICATE-----\n"));
    }
    #[test]
    fn review() {
        for p in [".git/hooks/pre-commit", ".git/config", "sub/.git/config", ".claude/settings.json", ".VSCODE/tasks.json", ".idea/a.xml", ".husky/pre-push", ".github/workflows/ci.yml", ".gitlab-ci.yml", "a.exe", "a/b.BAT", "x.ps1", "x.lnk", ".mcp.json", "Jenkinsfile"] { assert!(needs_review(p, b"text"), "{p}"); }
        for p in ["src/main.rs", "a.js", "run.sh", "README.md", ".gitignore", "github/x", "a.json"] { assert!(!needs_review(p, b"text"), "{p}"); }
        assert!(needs_review("picture.png", b"MZ\x90\0") && needs_review("data", b"\x7fELF\x02") && needs_review("doc.txt", b"L\0\0\0\x01\x14\x02\0"));
        assert!(needs_review("package.json", br#"{"scripts":{"postinstall":"node x.js"}}"#));
        for ok in [&br#"{"scripts":{"test":"x"}}"#[..], b"{}", b"\xef\xbb\xbf{\"name\":\"a\"}", br#"{"scripts":null}"#] { assert!(!needs_review("package.json", ok)); }
        // npm may read what is refused here.
        for bad in [&br#"{"x":1e999}"#[..], br#"{"x":"\ud800"}"#, b"{\"x\":\"\xff\"}", b"[]", b"", b"{", br#"{"scripts":[]}"#, br#"{"__proto__":{"scripts":{"install":"x"}}}"#, br#"{"scripts":{"__proto__":{"install":"x"}}}"#] { assert!(needs_review("package.json", bad), "{}", String::from_utf8_lossy(bad)); }
        assert!(needs_review("package.json", format!("{{\"x\":{}{}}}", "[".repeat(200), "]".repeat(200)).as_bytes()));
    }
    #[test]
    fn starts_by_itself_or_orders_ai() {
        for p in ["binding.gyp", "native/binding.gyp", ".pnp.cjs", "CLAUDE.md", "docs/claude.local.md", "AGENTS.md", "GEMINI.md", ".cursorrules", "git.js", "NPM.JS", "node.js", "npx.js", "python.js", "pnpm.js", "yarn.js", "cargo.js", "git.msc", "sub/x.msc", "package.json5", ".vimrc", ".Rprofile", "App.csproj.user"] { assert!(needs_review(p, b"text"), "{p}"); }
        // Normal source files must not wait.
        for p in ["index.js", "test.js", "src/git.js", "lib/node.js", "scripts/python.js", "conftest.py", "setup.py", "Makefile", "build.rs", "Cargo.toml", "pnpm-workspace.yaml", "tsconfig.json", "vite.config.ts", "docs/agents/list.md", "claude.ts", "git.ts", "app/config", "src/objects/a.ts", "refs/x.md", "Dockerfile", "App.csproj"] { assert!(!needs_review(p, b"text"), "{p}"); }
    }
    #[test]
    fn git_places_are_found() {
        assert_eq!(git_places("docs/Refs/heads/config").collect::<Vec<_>>(), [("docs", "REFS".to_string()), ("docs/Refs/heads", "CONFIG".into())]);
        assert_eq!(git_places("HEAD").collect::<Vec<_>>(), [("", "HEAD".to_string())]);
        assert_eq!(git_places("src/headers/x").count(), 0);
    }
    proptest! {
        /// An allowed path always stays inside the folder it is joined to.
        #[test]
        fn allowed_stays_inside(p in "[a-c./\\\\: ~1\u{0}CONcon-]{0,14}") {
            if check(&p).is_ok() {
                let joined = p.split('/').fold(std::path::PathBuf::from("root"), |a, c| a.join(c));
                prop_assert!(joined.starts_with("root"));
                prop_assert_eq!(joined.components().count(), p.split('/').count() + 1);
                prop_assert!(joined.components().all(|c| matches!(c, std::path::Component::Normal(_))));
            }
        }
        #[test]
        fn any_text_is_safe(p in any::<String>(), b in prop::collection::vec(any::<u8>(), 0..40)) {
            let _ = (check(&p), secret(&p), needs_review(&p, &b), holds_token(&b), skipped_dir(&p));
            prop_assert_eq!(fold(&fold(&p)), fold(&p));
        }
    }
}
