//! Which commands of Claude are worth another PC, and may go there safely. A wrong move is worse than
//! none: everything that is not clearly understood stays on the laptop.
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shell { Bash, PowerShell }

/// `[cd DIR &&] COMMAND [2>&1] [| simple filter] [; echo "exit code: $?"]`. Only `voy run --hook -- ` is put before COMMAND;
/// the shell on the laptop does the rest as before, so filters, redirection and exit code stay the same.
#[derive(Debug, PartialEq)]
pub struct Parts<'a> { pub before: &'a str, pub command: &'a str, pub after: &'a str, pub cd: Option<String>, pub words: Vec<String> }

/// One word: plain signs or a quoted text without anything the shell would change.
fn word(s: &str, sh: Shell, path: bool) -> Option<(String, &str)> {
    let (mut out, mut i) = (String::new(), 0);
    let b = s.as_bytes();
    while i < b.len() {
        match b[i] {
            b' ' | b'\t' => break,
            q @ (b'"' | b'\'') => {
                let len = s[i + 1..].find(q as char)?;
                let inner = &s[i + 1..i + 1 + len];
                let keep_backslash = path || q == b'\'';
                if inner.contains(['$', '`', '"', '\'', '\n', '\r', '\0']) || (inner.contains('!') && q == b'"') || (inner.contains('\\') && !keep_backslash) { return None; }
                // `"a"""` is one quote sign in PowerShell.
                if b.get(i + len + 2) == Some(&q) { return None; }
                out.push_str(inner);
                i += len + 2;
            }
            c if c.is_ascii_alphanumeric() || b"_+=:./-".contains(&c) || (c == b'@' && i > 0) || (sh == Shell::Bash && (c == b',' || c == b'@' || c == b'%')) || (path && sh == Shell::PowerShell && c == b'\\') => {
                out.push(c as char);
                i += 1;
            }
            _ => return None,
        }
    }
    (i > 0).then_some((out, s[i..].trim_start_matches([' ', '\t'])))
}
/// `| tail -5 | grep -E "a|b"`: only filters that end by themselves.
fn only_filters(mut s: &str, sh: Shell) -> bool {
    while !s.is_empty() {
        let Some((first, mut rest)) = s.strip_prefix('|').and_then(|s| word(s.trim_start(), sh, false)) else { return false };
        if !match sh { Shell::Bash => matches!(first.as_str(), "head" | "tail" | "grep" | "cat"), Shell::PowerShell => matches!(first.to_lowercase().as_str(), "select-object" | "select-string" | "select" | "out-string" | "out-host") } { return false; }
        while !rest.is_empty() && !rest.starts_with('|') {
            let Some((w, r)) = word(rest, sh, false) else { return false };
            // `tail -f` would never end.
            if matches!(w.as_str(), "-f" | "-F" | "--follow" | "--retry") { return false; }
            rest = r;
        }
        s = rest;
    }
    true
}
/// `; echo "exit code: $?"` as Claude likes to add. Prints text and the exit code, nothing else.
fn is_echo(s: &str, sh: Shell) -> bool {
    let Some(t) = [";", "&&", "||"].iter().find_map(|op| s.strip_prefix(op)).and_then(|t| t.trim_start().strip_prefix("echo ")) else { return false };
    let codes: &[&str] = match sh { Shell::Bash => &["${PIPESTATUS[0]}", "$?"], Shell::PowerShell => &["$LASTEXITCODE", "$?"] };
    let t = codes.iter().fold(t.to_string(), |t, c| t.replace(c, ""));
    t.matches('"').count() % 2 == 0 && t.bytes().all(|b| b.is_ascii_alphanumeric() || b" _:=.,-\"".contains(&b))
}

/// Longer lines stay.
pub const MAX_LINE: usize = 2000;
pub fn split(line: &str, sh: Shell) -> Option<Parts<'_>> {
    let line = line.trim();
    if line.len() > MAX_LINE || line.contains(['\n', '\r']) { return None; }
    let (mut start, mut cd) = (0, None);
    if let Some(r) = line.strip_prefix("cd ").or_else(|| if sh == Shell::PowerShell { line.strip_prefix("Set-Location ") } else { None }) {
        let split = r.find("&&").map(|i| (i, 2)).or_else(|| if sh == Shell::PowerShell { r.find(';').map(|i| (i, 1)) } else { None })?;
        let (dir, rest) = word(r[..split.0].trim(), sh, true)?;
        if !rest.is_empty() || dir.starts_with('-') { return None; }
        cd = Some(dir);
        let rest = r[split.0 + split.1..].trim_start();
        start = line.len() - rest.len();
    }
    let tail = &line[start..];
    // Signs of the shell outside quotes: the first `|` or `2>&1` ends the command, `;`, `&&` or `||` ends the pipe.
    let (mut quote, mut end, mut stop) = (None, None, tail.len());
    for (i, c) in tail.char_indices() {
        let rest = &tail[i..];
        match (quote, c) {
            (None, '"' | '\'') => quote = Some(c),
            (Some(q), _) if q == c => quote = None,
            (None, ';') => { stop = i; break; }
            (None, '&' | '|') if rest.starts_with("&&") || rest.starts_with("||") => { stop = i; break; }
            (None, '|') => { end.get_or_insert(i); }
            (None, '2') if rest.starts_with("2>&1") && tail[..i].ends_with(' ') => { end.get_or_insert(i); }
            _ => {}
        }
    }
    if stop < tail.len() && !is_echo(&tail[stop..], sh) { return None; }
    let command = tail[..end.unwrap_or(stop)].trim_end();
    let after = &tail[command.len()..];
    let mut a = tail[command.len()..stop].trim();
    if let Some(r) = a.strip_prefix("2>&1") { a = r.trim_start(); }
    if !only_filters(a, sh) { return None; }
    let (mut words, mut rest) = (vec![], command);
    while !rest.is_empty() {
        let (w, r) = word(rest, sh, false)?;
        words.push(w);
        rest = r;
    }
    (!words.is_empty()).then_some(Parts { before: &line[..start], command, after, cd, words })
}

/// Has the word the same meaning on the other PC (Linux, other folders)?
fn travels(w: &str) -> bool {
    let b = w.as_bytes();
    let drive = b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':';
    // Git Bash also changes words like `/x` and `a=/x` into Windows paths.
    !(w.is_empty() || w.contains(char::is_control) || w.starts_with(['/', '~', '@']) || w.contains(['\\', '*', '?', '[', ']', '{', '}', '<', '>', '|', '&', ';', '$', '`', '"', '\'', '!', '^', '%', '('])
        || w.contains("=/") || w.contains(":/") || drive || w.split(['/', '=']).any(|p| p == ".."))
}
/// Options that wait for a person, stay running or open a window.
fn stays_running(w: &str) -> bool {
    let (name, value) = w.split_once('=').unwrap_or((w, ""));
    if value == "false" { return false; }
    matches!(name, "-w" | "-i" | "-it" | "--pdb" | "--trace" | "--ui" | "--open" | "--headed" | "--debug" | "--debugger" | "--serve" | "--interactive" | "--continuous" | "watch" | "serve" | "dev" | "repl")
        || name.starts_with("--watch") || name.starts_with("--inspect")
}
fn file(dir: &Path, name: &str) -> Option<String> {
    let p = dir.join(name);
    (std::fs::metadata(&p).ok()?.len() < 1 << 20).then(|| std::fs::read_to_string(p).ok()).flatten()
}
/// The text of a package script, and of its pre and post scripts, must not start servers, publish or need Windows.
fn script_ok(dir: &Path, name: &str) -> bool {
    let Some(v) = file(dir, "package.json").and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok()) else { return false };
    let get = |n: &str| v["scripts"][n].as_str().map(str::to_lowercase);
    let Some(main) = get(name) else { return false };
    [Some(main), get(&format!("pre{name}")), get(&format!("post{name}"))].into_iter().flatten().all(|s| {
        !s.split(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_')).any(|w| stays_running(w) || matches!(w,
            "start" | "nodemon" | "deploy" | "publish" | "release" | "electron" | "electron-builder" | "tauri" | "docker" | "docker-compose" | "podman" | "powershell" | "pwsh" | "cmd" | "exe" | "bat" | "ps1"
            | "playwright" | "cypress" | "puppeteer" | "localhost" | "git" | "gh" | "ssh" | "scp" | "wsl" | "expo" | "vercel" | "netlify" | "firebase" | "wrangler" | "aws" | "gcloud" | "az" | "kubectl" | "terraform"))
    })
}
fn dirs(dir: &Path) -> Vec<std::path::PathBuf> {
    let sub = |d: &Path| std::fs::read_dir(d).into_iter().flatten().flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_dir()) && !matches!(e.file_name().to_str(), Some("node_modules" | "target" | ".git" | "bin" | "obj") | None)).take(100).map(|e| e.path()).collect::<Vec<_>>();
    let one = sub(dir);
    let two: Vec<_> = one.iter().filter(|d| matches!(d.file_name().and_then(|n| n.to_str()), Some("crates" | "src" | "test" | "tests" | "packages"))).flat_map(|d| sub(d)).collect();
    [vec![dir.to_path_buf()], one, two].concat()
}
fn cargo_needs_windows(dir: &Path) -> bool {
    dirs(dir).iter().filter_map(|d| file(d, "Cargo.toml")).any(|t| t.contains("cfg(windows)") || t.contains("windows-msvc") || t.lines().any(|l| l.starts_with("windows") || l.starts_with("winapi")))
        || [".cargo/config.toml", ".cargo/config"].iter().any(|f| file(dir, f).is_some())
}
fn dotnet_needs_windows(dir: &Path) -> bool {
    let projects: Vec<_> = dirs(dir).iter().flat_map(|d| std::fs::read_dir(d).into_iter().flatten().flatten()).map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "csproj" || e == "fsproj" || e == "vbproj" || e == "vcxproj" || e == "props")).collect();
    let is_project = |p: &std::path::PathBuf| p.extension().is_some_and(|e| e != "props");
    // Not found = we cannot know.
    !projects.iter().any(is_project) || projects.iter().any(|p| p.extension().is_some_and(|e| e == "vcxproj") || std::fs::read_to_string(p).map_or(true, |t| t.contains("-windows") || t.contains("UseWPF") || t.contains("UseWindowsForms") || t.contains("TargetFrameworkVersion") || t.contains(">net4")))
}
/// `gradlew` with Windows line ends does not start on Linux.
fn unix_script(dir: &Path, name: &str) -> bool { file(dir, name).is_some_and(|t| !t.contains('\r')) }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind { Test, /** Makes programs or files that may stay on the other PC. */ Build }

/// `dir` = where the command starts; `test_command` = what the user set for the project.
pub fn kind(words: &[String], dir: &Path, test_command: &str) -> Option<Kind> {
    if !words.iter().all(|w| travels(w)) || words.iter().skip(1).any(|w| stays_running(w)) { return None; }
    let own: Vec<&str> = test_command.split_whitespace().collect();
    if !own.is_empty() && words.len() >= own.len() && own.iter().zip(words).all(|(a, b)| a == b) { return Some(Kind::Test); }
    let w: Vec<&str> = words.iter().map(String::as_str).collect();
    let script = |n: &str| -> Option<Kind> {
        let k = if n == "test" || n.starts_with("test:") { Kind::Test } else if n == "build" || n.starts_with("build:") { Kind::Build } else { return None };
        script_ok(dir, n).then_some(k)
    };
    // Only these tasks; at least one that does work.
    let tasks = |known: &[&str]| -> Option<Kind> {
        if w.contains(&"-t") { return None; } // Gradle: run again on every change
        let t: Vec<&str> = w[1..].iter().filter(|a| !a.starts_with('-')).map(|a| a.rsplit(':').next().unwrap_or(a)).collect();
        if !t.iter().all(|a| *a == "clean" || known.contains(a)) || t.iter().all(|a| *a == "clean") { return None; }
        Some(if t.iter().all(|a| a.contains("test") || a.contains("check") || a.contains("verify") || *a == "clean") { Kind::Test } else { Kind::Build })
    };
    match w[..] {
        ["npm", "test" | "t" | "tst", ..] => script("test"),
        ["npm", "run" | "run-script", n, ..] | ["pnpm" | "yarn", "run", n, ..] => script(n),
        ["pnpm" | "yarn", n @ ("test" | "build"), ..] => script(n),
        ["npx", "jest", ..] | ["npx", "vitest", "run", ..] | ["npx", "tsc", ..] => Some(Kind::Test),
        ["cargo", c @ ("test" | "t" | "build" | "b" | "check" | "c" | "clippy" | "nextest"), ref rest @ ..] => {
            if cargo_needs_windows(dir) || rest.iter().any(|a| a.starts_with("--target") || *a == "--fix") { return None; }
            Some(if matches!(c, "build" | "b") { Kind::Build } else { Kind::Test })
        }
        ["go", "test" | "vet", ..] => Some(Kind::Test),
        ["go", "build", ..] => Some(Kind::Build),
        ["dotnet", c @ ("test" | "build"), ..] => (!dotnet_needs_windows(dir)).then_some(if c == "test" { Kind::Test } else { Kind::Build }),
        ["pytest", ..] | ["python" | "python3" | "py", "-m", "pytest", ..] =>
            // Without a list of packages the other PC cannot prepare them.
            dir.join("requirements.txt").is_file().then_some(Kind::Test),
        ["gradle", ..] => tasks(&["build", "test", "check", "assemble", "classes", "testClasses"]),
        ["./gradlew" | "gradlew" | "./gradlew.bat" | "gradlew.bat", ..] if unix_script(dir, "gradlew") => tasks(&["build", "test", "check", "assemble", "classes", "testClasses"]),
        ["mvn", ..] => tasks(&["test", "verify", "package", "compile", "test-compile"]),
        ["./mvnw" | "mvnw" | "./mvnw.cmd" | "mvnw.cmd", ..] if unix_script(dir, "mvnw") => tasks(&["test", "verify", "package", "compile", "test-compile"]),
        ["make"] if dir.join("Makefile").is_file() || dir.join("makefile").is_file() => Some(Kind::Build),
        ["make", ..] => tasks(&["test", "tests", "check", "build", "all"]),
        _ => None,
    }
}

/// Deny and ask rules of the user (`Bash(npm test:*)`) are checked by Claude Code against the CHANGED
/// command. So a command that such a rule names must not be changed. We do not know exactly how Claude Code
/// compares, so this finds rather too much: rules of both shells count, and quotes, `\`, more than one space
/// and big letters make no difference. `texts` = the ways to write the command.
pub fn named_by_rule(rules: &[String], texts: &[&str]) -> bool {
    let plain = |s: &str| s.replace(['"', '\'', '\\'], "").split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase();
    let texts: Vec<String> = texts.iter().map(|t| plain(t)).collect();
    rules.iter().any(|r| {
        let (tool, rest) = r.split_once('(').map_or((r.as_str(), None), |(t, p)| (t, Some(p)));
        let tool = plain(tool);
        if !["bash", "powershell"].iter().any(|t| glob(tool.as_bytes(), t.as_bytes())) { return false; }
        // The whole tool, or a rule that we do not understand.
        let Some(p) = rest.and_then(|p| p.trim_end().strip_suffix(')')) else { return true };
        let p = plain(p).replace(":*", "*").replace(" *", "*");
        texts.iter().any(|c| glob(p.as_bytes(), c.as_bytes()))
    })
}
/// Only `*`, in linear steps back.
fn glob(p: &[u8], s: &[u8]) -> bool {
    let (mut i, mut j, mut star) = (0, 0, None);
    while j < s.len() {
        if i < p.len() && p[i] == b'*' { star = Some((i, j)); i += 1; }
        else if i < p.len() && p[i] == s[j] { i += 1; j += 1; }
        else if let Some((pi, sj)) = star { i = pi + 1; j = sj + 1; star = Some((pi, sj + 1)); }
        else { return false; }
    }
    p[i..].iter().all(|c| *c == b'*')
}

#[cfg(test)]
#[allow(clippy::unwrap_used)] // a failing test may panic
mod tests {
    use super::*;
    fn dir() -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("package.json"), r#"{"scripts":{"test":"vitest run","build":"tsc -b","test:watch":"vitest watch","test:e2e":"playwright test","build:x":"docker build .","dev":"vite"}}"#).unwrap();
        std::fs::write(d.path().join("requirements.txt"), "pytest").unwrap();
        std::fs::write(d.path().join("Cargo.toml"), "[package]\nname='a'").unwrap();
        std::fs::write(d.path().join("a.csproj"), "<TargetFramework>net8.0</TargetFramework>").unwrap();
        std::fs::write(d.path().join("Makefile"), "all:\n").unwrap();
        std::fs::write(d.path().join("gradlew"), "#!/bin/sh\n").unwrap();
        d
    }
    fn moved(line: &str, sh: Shell, d: &Path) -> bool { split(line, sh).is_some_and(|p| kind(&p.words, d, "node test.js").is_some()) }

    #[test]
    fn heavy_commands_go() {
        let d = dir();
        for c in ["npm test", "npm run build", "npm test -- --watch=false", "pnpm test", "yarn build", "cargo test --release", "cargo build", "pytest -q tests/a.py", "python -m pytest", "go test ./...", "dotnet test", "dotnet build",
            "make", "make test", "./gradlew test", "gradle :app:test", "mvn clean test", "node test.js", "node test.js fail", "npx vitest run", "npm test 2>&1 | tail -20", "npm test | grep -E 'fail'", "cd sub && npm test", "cd \"C:\\a b\" && npm test 2>&1", "  npm test  ",
            "npm test; echo \"exit code: $?\"", "npm test 2>&1 | tail -5; echo \"EXIT=${PIPESTATUS[0]}\"", "npm test && echo OK", "npm test || echo failed", "npm test | grep -E 'a||b'"] {
            assert!(moved(c, Shell::Bash, d.path()), "should go: {c}");
        }
        for c in ["npm test", "cd C:\\x\\y; npm test", "npm test 2>&1 | Select-Object -Last 20", "Set-Location 'C:\\a b'; cargo test", "npm test; echo \"exit $LASTEXITCODE\""] { assert!(moved(c, Shell::PowerShell, d.path()), "should go: {c}"); }
    }
    #[test]
    fn all_others_stay() {
        let d = dir();
        for c in ["echo hello", "echo npm test", "ls", "git status", "git commit -m 'npm test'", "npm install", "npm ci", "npm run dev", "npm start", "npm run test:watch", "npm run test:e2e", "npm run build:x", "npm run missing", "npm test -- --watch", "npm test -- --ui",
            "npx vitest", "npx create-app", "cargo run", "cargo install x", "cargo add x", "cargo test --target x86_64-pc-windows-msvc", "pytest --pdb", "node server.js", "node test.js $X", "node test.js `x`", "npm test && git push", "npm test; ls", "npm test &", "npm test > out.txt", "npm test < in.txt",
            "npm test | xargs rm", "npm test | tail -f", "npm test | sh", "FOO=1 npm test", "VOY_LOCAL=1 npm test", "cd .. ; npm test", "cd $HOME && npm test", "npm test -- /etc/x", "npm test -- ../other", "npm test -- C:/x", "npm test -- 'a\\b'", "npm test -- \"a!b\"", "npm test -- src/*.ts", "npm test\nls",
            "docker build .", "make install", "mvn deploy", "gradle publish", "mvn clean", "bash -c 'npm test'", "npm test \"x", "(npm test)", "! npm test", "npm test -- --out=/x", "node test.jsx", "", " ", "|", "cd && npm test", "npm test |", "npm test 2>&1 >x", "npm test --prefix=../x",
            "npm test; echo $(rm x)", "npm test; echo a > b", "npm test; echo $HOME", "npm test; echo a; rm x", "npm test; echo `x`", "npm test; echo \"a", "npm test && echo a | sh", "npm test & echo a", "npm test || echo a && rm x"] {
            assert!(!moved(c, Shell::Bash, d.path()), "must stay: {c}");
        }
        for c in ["npm test -- @args", "npm test; ls", "npm test -- a,b", "npm --% test", "npm test -- $env:X", "npm test | Remove-Item", "npm test | % { $_ }"] { assert!(!moved(c, Shell::PowerShell, d.path()), "must stay: {c}"); }
    }
    #[test]
    fn windows_only_projects_stay() {
        let d = dir();
        std::fs::write(d.path().join("Cargo.toml"), "[target.'cfg(windows)'.dependencies]\n").unwrap();
        std::fs::write(d.path().join("a.csproj"), "<TargetFramework>net8.0-windows</TargetFramework>").unwrap();
        std::fs::write(d.path().join("gradlew"), "#!/bin/sh\r\n").unwrap();
        for c in ["cargo test", "dotnet build", "./gradlew test"] { assert!(!moved(c, Shell::Bash, d.path()), "{c}"); }
    }
    #[test]
    fn parts_put_together_are_the_line() {
        let l = "cd 'a b' && npm test -- -t2 2>&1 | tail -5";
        let p = split(l, Shell::Bash).unwrap();
        assert_eq!(format!("{}{}{}", p.before, p.command, p.after), l);
        assert_eq!((p.command, p.cd.as_deref()), ("npm test -- -t2", Some("a b")));
    }
    #[test]
    fn rules_of_the_user_are_seen() {
        let r = |s: &str| vec![s.to_string()];
        for (rule, hit) in [("Bash(npm test:*)", true), ("Bash(npm test *)", true), ("Bash(npm *)", true), ("Bash", true), ("Bash(npm test)", true), ("Bash(* test)", true), ("Bash(rm:*)", false), ("Read(npm test)", false), ("PowerShell(npm test)", true),
            ("Bash(npm  test)", true), ("Bash( npm test )", true), ("Bash(\"npm\" 'test')", true), ("Bash(NPM test:*)", true), ("Bash (npm test)", true), ("Bash(npm test", true), ("*", true), ("B*", true), ("BashOutput", false), ("Bash(cd x && *)", true), ("Bash(npm test 2>&1)", true), ("Bash(npm tests)", false), ("Bash(npm:*test)", true)] {
            assert_eq!(named_by_rule(&r(rule), &["cd x && npm test", "npm test", "npm test 2>&1"]), hit, "{rule}");
        }
        // The same command, written in another way.
        for text in ["npm  test", "npm \"test\"", "\"npm\" test", "npm\ttest", "NPM test"] { assert!(named_by_rule(&r("Bash(npm test:*)"), &[text]), "{text}"); }
        assert!(!glob(b"*a*a*a*a*a*b", "a".repeat(2000).as_bytes()));
    }
}
