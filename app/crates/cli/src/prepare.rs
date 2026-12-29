//! Packages (node_modules, Python environments) are not copied. The daemon passes the argv of every
//! project job through `argv` before it goes to the sharer: the fixed script below installs them once
//! inside the space and then starts the command. Data stays in the argument list, never in the script.

/// The packages could not be prepared; the command did not start.
pub const EXIT_NOT_PREPARED: i32 = 97;

/// The first argument names the tool whose packages are needed, the second the folder of the package, the rest is the command.
const SCRIPT: &str = r#"
tool=$1 sub=$2 here=$PWD; shift 2
fail() { echo "[Corevoy] $1" >&2; exit 97; }
log=$(mktemp) || fail "no temporary file"
if command -v flock >/dev/null 2>&1; then exec 9>"${TMPDIR:-/tmp}/corevoy-prepare.lock" && flock -w 900 9 || fail "another job is still preparing"; fi
install() { ( cd "$1" && shift && "$@" ) >"$log" 2>&1 9>&- || { tail -n 20 "$log" >&2; rm -f "$log"; fail "installing the packages failed"; }; }
[ -d "$sub" ] && cd "$sub"
# A project may ask for another version than the one that is there: say it, do not fail for it.
asks() { # name, wanted, there
  w=$(printf %s "$2" | tr -d 'v \r\n'); case "$w" in [0-9]*) ;; *) return 0 ;; esac
  case "$3." in "$w".*) ;; *) echo "[Corevoy] this project asks for $1 $w; on this PC it runs with $1 $3" >&2 ;; esac
}
case "$tool" in
npm|npx|pnpm|yarn)
  command -v "$tool" >/dev/null 2>&1 || { echo "[Corevoy] $tool is not installed there" >&2; exit 127; }
  for f in .nvmrc .node-version; do [ -f "$f" ] && asks Node "$(head -n 1 "$f")" "$(node --version 2>/dev/null | tr -d v)" && break; done
  d=$PWD lock=
  while [ -n "$d" ]; do
    for f in pnpm-lock.yaml yarn.lock package-lock.json npm-shrinkwrap.json; do [ -f "$d/$f" ] && lock=$f && break 2; done
    d=${d%/*}
  done
  if [ -z "$lock" ]; then d=$PWD; fi
  if [ -f "$d/package.json" ] && { [ -n "$lock" ] || grep -Eq '"(devD|d)ependencies"' "$d/package.json"; }; then
    want=$( (cd "$d" && cat package.json; [ -n "$lock" ] && cat "$d/$lock"; node --version) 2>/dev/null | sha256sum)
    if [ "$(cat "$d/node_modules/.corevoy" 2>/dev/null)" != "$want" ]; then
      case "$lock" in
        pnpm-lock.yaml) install "$d" pnpm install --frozen-lockfile ;;
        yarn.lock) case "$(cd "$d" && yarn --version 2>/dev/null)" in 1.*) install "$d" yarn install --frozen-lockfile ;; *) install "$d" yarn install --immutable ;; esac ;;
        "") install "$d" npm install --no-package-lock --no-audit --no-fund ;;
        *) install "$d" npm ci --no-audit --no-fund ;;
      esac
      [ -d "$d/node_modules" ] && echo "$want" >"$d/node_modules/.corevoy"
    fi
  fi ;;
pytest)
  [ -f .python-version ] && asks Python "$(head -n 1 .python-version)" "$(python3 -c 'import platform; print(platform.python_version())' 2>/dev/null)"
  reqs=
  for f in requirements.txt requirements-dev.txt requirements-test.txt; do [ -f "$f" ] && reqs="$reqs $f"; done
  if [ -n "$reqs" ] || ! command -v pytest >/dev/null 2>&1; then
    v="${HOME:-/tmp}/.cache/corevoy/venv-$(pwd | sha256sum | cut -c1-16)"
    want=$( (cat $reqs /dev/null; python3 --version) | sha256sum)
    if [ "$(cat "$v/.corevoy" 2>/dev/null)" != "$want" ]; then
      install . python3 -m venv --clear "$v"
      args=
      for f in $reqs; do args="$args -r $f"; done
      install . "$v/bin/pip" install -q --disable-pip-version-check pytest $args
      echo "$want" >"$v/.corevoy"
    fi
    PATH="$v/bin:$PATH"; export PATH
  fi ;;
esac
rm -f "$log"
exec 9>&-
cd "$here" || exit 97
exec "$@"
"#;

const PACKAGES: [&str; 4] = ["npm", "npx", "pnpm", "yarn"];

/// What really starts on the sharer (Linux) for a command typed on Windows.
pub fn argv(argv: &[String]) -> Vec<String> {
    let Some(first) = argv.first() else { return vec![] };
    let mut v = argv.to_vec();
    match first.as_str() {
        // Ubuntu has only `python3`; `py` is Windows' own starter.
        "python" | "py" => v[0] = "python3".into(),
        // Windows does not keep the "may run" mark of these files.
        "./gradlew" | "gradlew" | "gradlew.bat" | "./gradlew.bat" => { v[0] = "./gradlew".into(); v.insert(0, "sh".into()); }
        "./mvnw" | "mvnw" | "mvnw.cmd" | "./mvnw.cmd" => { v[0] = "./mvnw".into(); v.insert(0, "sh".into()); }
        _ => {}
    }
    let pytest = v[0] == "pytest" || (v[0] == "python3" && v.get(1).is_some_and(|a| a == "-m") && v.get(2).is_some_and(|a| a == "pytest"));
    let mut sub = String::new();
    if let [bash, lc, line] = v.as_mut_slice() {
        if bash == "bash" && lc == "-lc" {
            let (dir, rest) = into_folder(line);
            sub = dir.into();
            // The script does exactly this and keeps the packages; doing it again would throw them away each time.
            if let Some(after) = rest.strip_prefix("npm ci").and_then(|r| r.trim_start().strip_prefix("&&")).filter(|r| r.trim_start().starts_with("np")) {
                *line = format!("{}{}", &line[..line.len() - rest.len()], after.trim_start());
            }
        }
    }
    // "with-db postgres -- npm test": the packages of the command behind it.
    let start = if v[0] == "with-db" { v.iter().position(|w| w == "--").map_or(0, |i| i + 1) } else { 0 };
    let tool = match v.as_slice() {
        // A line for the shell, as the window sends it: "npm test && npm run build".
        [bash, lc, line] if bash == "bash" && lc == "-lc" => {
            let mut words = line.split(|c: char| c.is_whitespace() || "|&;()".contains(c));
            words.find_map(|w| PACKAGES.into_iter().chain(["pytest"]).find(|t| *t == w))
        }
        _ if pytest => Some("pytest"),
        _ => v.get(start).and_then(|w| PACKAGES.into_iter().chain((start > 0).then_some("pytest")).find(|t| t == w)),
    };
    let Some(tool) = tool else { return v };
    if let Some(i) = v.iter().position(|w| matches!(w.as_str(), "--prefix" | "-C" | "--cwd" | "--dir")).filter(|i| *i < 3 && PACKAGES.contains(&v[0].as_str())) {
        sub = v.get(i + 1).cloned().unwrap_or_default();
    }
    if sub.is_empty() { sub.push('.'); }
    ["sh", "-c", SCRIPT, "corevoy", tool, &sub].into_iter().map(String::from).chain(v).collect()
}

/// "cd web && npm test" -> ("web", "npm test"). Only a plain folder name; anything else stays as it is.
fn into_folder(line: &str) -> (&str, &str) {
    let l = line.trim_start();
    let cut = || {
        let (dir, rest) = l.strip_prefix("cd ")?.trim_start().split_once(|c: char| c.is_whitespace() || c == ';' || c == '&')?;
        let rest = rest.trim_start_matches(|c: char| c.is_whitespace() || c == ';' || c == '&');
        let plain = !dir.is_empty() && !dir.starts_with(['/', '-', '~']) && dir.chars().all(|c| c.is_alphanumeric() || "._-/".contains(c));
        plain.then_some((dir, rest))
    };
    cut().unwrap_or(("", l))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)] // a failing test may panic
mod tests {
    use super::*;
    fn a(s: &str) -> Vec<String> { argv(&s.split(' ').map(String::from).collect::<Vec<_>>()) }
    #[test]
    fn only_commands_with_packages_are_wrapped() {
        assert_eq!(a("cargo test"), ["cargo", "test"]);
        assert_eq!(a("python x.py"), ["python3", "x.py"]);
        assert_eq!(a("gradlew.bat test"), ["sh", "./gradlew", "test"]);
        for c in ["npm test", "pytest -q", "py -m pytest"] { assert_eq!(a(c)[2], SCRIPT); }
        assert_eq!(a("npm test $(x)")[3..], ["corevoy", "npm", ".", "npm", "test", "$(x)"]);
        let line = |l: &str| argv(&["bash".into(), "-lc".into(), l.into()]);
        assert_eq!(line("cd web && npm test")[4..], ["npm", "web", "bash", "-lc", "cd web && npm test"]);
        // An own `npm ci` is what the script does anyway.
        assert_eq!(line("npm ci && npm test")[4..], ["npm", ".", "bash", "-lc", "npm test"]);
        assert_eq!(line("cd web && npm ci && npm run build")[4..], ["npm", "web", "bash", "-lc", "cd web && npm run build"]);
        assert_eq!(line("npm ci")[7..], ["-lc", "npm ci"]);
        assert_eq!(line("cd \"$X\" && npm test")[5], ".");
        assert_eq!(a("npm --prefix web test")[4..6], ["npm", "web"]);
        assert_eq!(line("cargo test | tee npm.txt"), ["bash", "-lc", "cargo test | tee npm.txt"]);
        // A database around it changes nothing.
        assert_eq!(a("with-db postgres redis -- npm test")[4..], ["npm", ".", "with-db", "postgres", "redis", "--", "npm", "test"]);
        assert_eq!(line("with-db postgres -- npm test")[4], "npm");
        assert_eq!(a("with-db postgres -- pytest")[4], "pytest");
        assert_eq!(a("with-db postgres -- cargo test")[0], "with-db");
        assert!(argv(&[]).is_empty());
    }
    /// The real script in a real shell, with a pretended npm that writes down what it is asked.
    #[test]
    fn packages_are_installed_once_and_kept() {
        use std::process::Command;
        if Command::new("sh").args(["-c", "command -v sha256sum mktemp"]).output().map_or(true, |o| !o.status.success()) { return; }
        let t = tempfile::tempdir().unwrap();
        let (bin, web) = (t.path().join("bin"), t.path().join("p/web"));
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::create_dir_all(&web).unwrap();
        let write = |p: &std::path::Path, s: &str| { std::fs::write(p, s).unwrap(); #[cfg(unix)] std::fs::set_permissions(p, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap(); };
        write(&bin.join("npm"), "#!/bin/sh\necho \"$@\" >>\"$NOTES\"\ncase $1 in ci) rm -rf node_modules; mkdir node_modules ;; esac\n");
        write(&bin.join("node"), "#!/bin/sh\necho v22.1.0\n");
        write(&web.join("package.json"), "{}");
        write(&web.join("package-lock.json"), "1");
        write(&web.join(".nvmrc"), "v20\n");
        let notes = t.path().join("notes");
        let run = |l: &str| {
            let v = argv(&["bash".into(), "-lc".into(), l.into()]);
            // A login shell would set its own PATH.
            let v: Vec<String> = v.into_iter().map(|w| if w == "-lc" { "-c".into() } else { w }).collect();
            let path = std::env::join_paths(std::iter::once(bin.clone()).chain(std::env::split_paths(&std::env::var_os("PATH").unwrap()))).unwrap();
            let o = Command::new(&v[0]).args(&v[1..]).current_dir(t.path().join("p")).env("PATH", path).env("NOTES", &notes).output().unwrap();
            assert!(o.status.success(), "{o:?}");
            let asked = std::fs::read_to_string(&notes).unwrap_or_default();
            let _ = std::fs::remove_file(&notes);
            (asked, String::from_utf8_lossy(&o.stderr).into_owned())
        };
        let (first, err) = run("cd web && npm ci && npm test");
        assert_eq!(first, "ci --no-audit --no-fund\ntest\n");
        assert!(err.contains("asks for Node 20; on this PC it runs with Node 22.1.0"), "{err}");
        assert_eq!(run("cd web && npm ci && npm test").0, "test\n", "the second time nothing is installed");
        write(&web.join("package-lock.json"), "2");
        assert_eq!(run("cd web && npm test").0, "ci --no-audit --no-fund\ntest\n", "another list of packages");
        write(&web.join(".nvmrc"), "22");
        assert_eq!(run("cd web && npm test"), ("test\n".into(), String::new()));
    }
}
