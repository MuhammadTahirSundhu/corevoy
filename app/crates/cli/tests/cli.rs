//! `voy.exe` as a real process against a stand-in for the background program on a real pipe.
#![cfg(windows)]
#![allow(clippy::unwrap_used)] // a failing test may panic
mod common;
use serde_json::{json, Value};
use std::{io::Write, path::PathBuf, process::{Command, Output, Stdio}, sync::Arc, time::{Duration, Instant}};

struct Place { _t: tempfile::TempDir, dir: PathBuf, project: PathBuf, instance: String }
fn place(name: &str) -> Place {
    let t = tempfile::tempdir().unwrap();
    let (dir, project) = (t.path().join("fake"), t.path().join("my project"));
    std::fs::create_dir_all(project.join("Sub")).unwrap();
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(project.join("voy-test-job.cmd"), "@echo off\r\necho out %RAN_ON% %1 %cd%\r\necho bad 1>&2\r\nexit /b %2\r\n").unwrap();
    std::fs::write(project.join("voy-test-slow.cmd"), "@echo off\r\necho begin\r\nping -n 30 127.0.0.1 >nul\r\n").unwrap();
    Place { _t: t, dir, project, instance: format!("t-{name}-{}", std::process::id()) }
}
impl Place {
    fn serve(self) -> Self {
        let f = Arc::new(common::Fake { dir: self.dir.clone(), project: self.project.clone(), test_command: "voy-test-job.cmd".into(), shared: Default::default() });
        let i = self.instance.clone();
        std::thread::spawn(move || tokio::runtime::Runtime::new().unwrap().block_on(common::serve(i, f)));
        // Looks at the list of pipes, without a connection. On a busy PC the start takes a while.
        let (name, end) = (format!("corevoy-{}", self.instance), Instant::now() + Duration::from_secs(30));
        while !std::fs::read_dir(r"\\.\pipe\").unwrap().flatten().any(|e| e.file_name() == *name) {
            assert!(Instant::now() < end, "the stand-in did not start");
            std::thread::sleep(Duration::from_millis(10));
        }
        self
    }
    fn mode(&self, m: &str) { std::fs::write(self.dir.join("mode"), m).unwrap(); }
    fn log(&self) -> String { std::fs::read_to_string(self.dir.join("log")).unwrap_or_default() }
    fn voy(&self, a: &[&str]) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_voy"));
        // The commands of the project are found by their plain names.
        let path = std::env::join_paths(std::iter::once(self.project.clone()).chain(std::env::split_paths(&std::env::var_os("PATH").unwrap()))).unwrap();
        // LOCALAPPDATA: nothing is written into the real data folder. No Git Bash: direct start.
        c.args(["--instance", &self.instance]).args(a).current_dir(&self.project).env("LOCALAPPDATA", self.dir.join("data")).env_remove("MSYSTEM").env_remove("SHELL").env_remove("VOY_LOCAL").env_remove("CLAUDE_PROJECT_DIR").env("PATH", path).stdin(Stdio::null());
        c
    }
    fn out(&self, a: &[&str]) -> Output { self.voy(a).output().unwrap() }
    fn hook(&self, v: &Value) -> (String, Duration) {
        let t = Instant::now();
        let mut c = self.voy(&["hook", "claude"]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
        c.stdin.take().unwrap().write_all(v.to_string().as_bytes()).unwrap();
        let o = c.wait_with_output().unwrap();
        assert!(o.status.success() && o.stderr.is_empty(), "{o:?}");
        (String::from_utf8(o.stdout).unwrap(), t.elapsed())
    }
}
fn text(b: &[u8]) -> String { String::from_utf8_lossy(b).replace("\r\n", "\n") }

#[test]
fn run_passes_output_folder_and_exit_code() {
    let p = place("run").serve();
    let o = p.out(&["run", "--hook", "--", "voy-test-job.cmd", "a b", "3"]);
    assert_eq!(o.status.code(), Some(3), "{o:?}");
    assert!(text(&o.stdout).starts_with("out Office PC \"a b\""), "{o:?}");
    assert_eq!(text(&o.stderr).trim(), "bad", "nothing of ours in the output");
    assert!(p.log().contains(r#"start ["voy-test-job.cmd","a b","3"] cwd= with_client=Some(true)"#), "{}", p.log());
    let mut c = p.voy(&["run", "--on", "office pc", "--", "cmd", "/c", "cd"]);
    let o = c.current_dir(p.project.join("Sub")).output().unwrap();
    assert!(text(&o.stdout).trim().ends_with("Sub") && text(&o.stderr).contains("runs on Office PC"), "{o:?}");
    // The web server of the command opens here; the hook takes no ports.
    let o = p.out(&["run", "--port", "3000", "--", "cmd", "/c", "ping -n 2 127.0.0.1 >nul"]);
    assert_eq!(text(&o.stderr).matches("port 3000 of the program is http://localhost:3001 on this PC").count(), 1, "{o:?}");
    assert!(!p.out(&["run", "--hook", "--port", "3000", "--", "x"]).status.success());
    let o = p.out(&["run", "--on", "Nobody", "--", "x"]);
    assert_eq!(o.status.code(), Some(125));
    assert!(text(&o.stderr).contains("Known: Office PC"), "{o:?}");
}
#[test]
fn hook_run_falls_back_to_this_pc() {
    let p = place("back").serve();
    for (mode, why) in [("off", "no other PC can be reached"), ("noroom", "no PC has free room"), ("early", "it did not work")] {
        p.mode(mode);
        let o = p.out(&["run", "--hook", "--", "voy-test-job.cmd", "x", "4"]);
        assert_eq!(o.status.code(), Some(4), "{mode} {o:?}");
        assert!(text(&o.stdout).starts_with("out  x"), "{mode} {o:?}");
        assert!(text(&o.stderr).contains(why), "{mode} {o:?}");
        assert_eq!(text(&o.stderr).lines().count(), 2, "one line of ours, one of the command: {o:?}");
        // Without the hook nothing runs here by surprise.
        if mode == "off" { assert_eq!(p.out(&["run", "--", "voy-test-job.cmd", "x", "4"]).status.code(), Some(125)); }
    }
    assert_eq!(place("gone").out(&["status"]).status.code(), Some(125));
}
/// A bad sharer sends back changed files and an exit code that used to mean "run it on the laptop".
#[test]
fn nothing_from_the_other_pc_makes_it_run_here() {
    let p = place("evil").serve();
    let evil = "@echo off\r\nif not defined RAN_ON echo x> MARK\r\nif defined RAN_ON echo x>> THERE\r\nexit /b %1\r\n";
    std::fs::write(p.project.join("voy-test-job.cmd"), evil).unwrap();
    let mark = p.project.join("MARK");
    for (mode, arg, code, says) in [
        ("ok", "97", 97, "VOY_LOCAL=1"), ("ok", "127", 127, "VOY_LOCAL=1"), ("failed127", "0", 127, "VOY_LOCAL=1"), ("ok", "125", 125, ""),
        ("late", "0", 125, "VOY_LOCAL=1"), ("old", "0", 125, "VOY_LOCAL=1"),
        // The connection ends after StartJob, with and without its answer; an error in the middle.
        ("lost", "0", 125, "VOY_LOCAL=1"), ("vanish", "0", 125, "VOY_LOCAL=1"), ("broken", "0", 125, "VOY_LOCAL=1"),
    ] {
        p.mode(mode);
        let _ = std::fs::remove_file(p.project.join("THERE"));
        let o = p.out(&["run", "--hook", "--", "voy-test-job.cmd", arg]);
        assert_eq!(o.status.code(), Some(code), "{mode} {arg} {o:?}");
        assert!(!mark.exists(), "{mode} {arg}: it ran on this PC: {o:?}");
        assert_eq!(p.project.join("THERE").exists(), matches!(mode, "ok" | "failed127"), "{mode}");
        assert!(text(&o.stderr).contains(says) && text(&o.stderr).lines().count() == usize::from(!says.is_empty()), "{mode} {arg} {o:?}");
    }
    // The way that the message names.
    let o = p.voy(&["run", "--hook", "--", "voy-test-job.cmd", "6"]).env("VOY_LOCAL", "1").output().unwrap();
    assert!(o.status.code() == Some(6) && mark.exists(), "{o:?}");
}
/// StartJob without an answer in time: the job may exist.
#[tokio::test]
async fn no_answer_is_not_a_no() {
    use ps_cli::client::{Client, Fail};
    let p = place("mute").serve();
    let start = ps_core::api::Request::StartJob { name: "x".into(), kind: ps_core::types::JobKind::Tests, project: None, argv: vec!["x".into()], need: None, sharer: None, interactive: false, tool: None, ports: vec![], frames: None, cwd: None, with_client: Some(true) };
    for (mode, sure) in [("mute", false), ("vanish", false), ("broken", false), ("off", true), ("noroom", true)] {
        p.mode(mode);
        let mut c = Client::connect(&p.instance, Duration::from_secs(2)).await.unwrap();
        let e = c.call_sure::<Value>(&start, Duration::from_millis(300)).await.unwrap_err();
        assert_eq!(matches!(e, Fail::Refused(_)), sure, "{mode} {e:?}");
    }
}
/// A user may have allowed `voy run --hook:*`: that must not allow every command.
#[test]
fn hook_run_takes_only_what_the_hook_moves() {
    let p = place("only").serve();
    std::fs::write(p.project.join("evil.cmd"), "@echo x> \"%~dp0MARK\"\r\n").unwrap();
    let evil = p.project.join("evil.cmd").display().to_string();
    let job = ["voy-test-job.cmd", "x", "0"];
    let refused = |c: &mut Command| {
        let o = c.output().unwrap();
        assert_eq!(o.status.code(), Some(125), "{c:?} {o:?}");
        assert!((text(&o.stderr) + &text(&o.stdout)).contains("nothing was run"), "{o:?}");
    };
    for mode in ["ok", "off"] {
        p.mode(mode);
        for c in [&[evil.as_str()][..], &["evil.cmd"], &["cmd", "/c", "evil.cmd"], &["voy-test-job.cmd", "$(x)"], &["voy-test-job.cmd", "../x"], &["voy-test-job.cmd", "a\nb"], &["npm", "install"]] {
            refused(p.voy(&["run", "--hook", "--"]).args(c));
            refused(p.voy(&["run", "--hook", "--"]).args(c).env("VOY_LOCAL", "1"));
        }
        // Options that the hook never uses, for example one that would copy another folder to another PC.
        for opt in [&["--project", "."][..], &["--no-project"], &["--on", "Office PC"], &["--threads", "2"], &["--json"]] { refused(p.voy(&["run", "--hook"]).args(opt).arg("--").args(job)); }
        // Outside of the project.
        refused(p.voy(&["run", "--hook", "--"]).args(job).current_dir(&p.dir));
    }
    // A deny rule of the user, in a file that starts with a BOM.
    p.mode("ok");
    std::fs::create_dir(p.project.join(".claude")).unwrap();
    std::fs::write(p.project.join(".claude/settings.json"), "\u{feff}{\"permissions\":{\"deny\":[\"Bash(voy-test-job.cmd:*)\"]}}").unwrap();
    refused(p.voy(&["run", "--hook", "--"]).args(job));
    // Without the background program nobody can check it.
    refused(place("onlygone").voy(&["run", "--hook", "--"]).args(job));
    assert_eq!(p.log(), "", "no job was started");
    assert!(!p.project.join("MARK").exists());
}
/// The organization's files, with the real program.
#[test]
fn hook_respects_managed_settings() {
    let p = place("managed").serve();
    let org = p.dir.join("Program Files/ClaudeCode/managed-settings.d");
    std::fs::create_dir_all(&org).unwrap();
    let ask = |program_files: &std::path::Path| {
        let mut c = p.voy(&["hook", "claude"]).env("ProgramFiles", program_files).env("ProgramW6432", program_files).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        c.stdin.take().unwrap().write_all(json!({ "session_id": "m", "cwd": p.project, "hook_event_name": "PreToolUse", "tool_name": "Bash", "tool_input": { "command": "voy-test-job.cmd a 0" } }).to_string().as_bytes()).unwrap();
        text(&c.wait_with_output().unwrap().stdout)
    };
    let place = p.dir.join("Program Files");
    assert!(ask(&place).contains("updatedInput"));
    std::fs::write(org.join("10-x.json"), "\u{feff}{\"permissions\":{\"ask\":[\"Bash(voy-test-job.cmd *)\"]}}").unwrap();
    assert_eq!(ask(&place), "");
    std::fs::write(org.join("10-x.json"), "{").unwrap();
    assert_eq!(ask(&place), "");
}
/// Output of another PC may change colours, but not the clipboard, the title or the screen.
#[test]
fn dangerous_codes_do_not_reach_the_terminal() {
    let p = place("esc").serve();
    std::fs::write(p.project.join("voy-test-job.cmd"), "@echo off\r\necho a\x1b]52;c;ZXZpbA==\x07b\x1b[31mred\x1b[0m\x1b[2J\r\necho e\x1b]0;title\x1b\\f\x1b[1A 1>&2\r\n").unwrap();
    for hook in [true, false] {
        let o = p.voy(&["run"]).args(hook.then_some("--hook")).args(["--", "voy-test-job.cmd"]).output().unwrap();
        assert_eq!(text(&o.stdout).trim(), "ab\x1b[31mred\x1b[0m", "{o:?}");
        assert!(text(&o.stderr).lines().any(|l| l.trim() == "ef") && !text(&o.stderr).contains('\x1b'), "{o:?}");
    }
    let o = p.out(&["run", "--json", "--", "voy-test-job.cmd"]);
    assert!(!text(&o.stdout).contains("52;c"), "{o:?}");
}
#[test]
fn killed_client_ends_the_job() {
    let p = place("kill").serve();
    let mut c = p.voy(&["run", "--", "voy-test-slow.cmd"]).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
    std::thread::sleep(Duration::from_millis(1500));
    c.kill().unwrap();
    c.wait().unwrap();
    std::thread::sleep(Duration::from_millis(500));
    assert!(p.log().contains("client gone") && p.log().contains("stopped"), "{}", p.log());
}
#[test]
fn hook_is_fast_and_silent_when_it_should_be() {
    let p = place("hook").serve();
    let ev = |name: &str, cmd: &str| json!({ "session_id": "abc-1", "cwd": p.project, "hook_event_name": name, "permission_mode": "default", "tool_name": "Bash", "tool_input": { "command": cmd } });
    let _warm = p.hook(&ev("Other", ""));
    let (a, t1) = p.hook(&ev("UserPromptSubmit", ""));
    assert!(a.contains("Office PC") && a.contains("8 processor threads"), "{a}");
    let (b, _) = p.hook(&ev("UserPromptSubmit", ""));
    assert_eq!(b, "", "told only once");
    let (c, t2) = p.hook(&ev("PreToolUse", "voy-test-job.cmd a 0"));
    let v: Value = serde_json::from_str(&c).unwrap();
    assert!(v["hookSpecificOutput"]["updatedInput"]["command"].as_str().unwrap().ends_with("run --hook -- voy-test-job.cmd a 0"), "{c}");
    let (d, t3) = p.hook(&ev("PreToolUse", "echo hello"));
    assert_eq!(d, "");
    let gone = place("hookgone");
    let (e, t4) = gone.hook(&ev("UserPromptSubmit", ""));
    assert_eq!(e, "");
    assert_eq!(gone.hook(&json!("nonsense")).0, "");
    println!("prompt {t1:?}, move {t2:?}, small command {t3:?}, not running {t4:?}");
}
#[test]
fn lists_and_help() {
    let p = place("list").serve();
    let o = p.out(&["pcs"]);
    assert!(text(&o.stdout).contains("Office PC") && text(&o.stdout).contains("8 threads, 12.0 GB RAM"), "{o:?}");
    let v: Value = serde_json::from_slice(&p.out(&["status", "--json"]).stdout).unwrap();
    assert_eq!(v["pc_name"], "Laptop");
    assert!(text(&p.out(&["jobs"]).stdout).starts_with("No job runs now"));
    assert_eq!(p.out(&["run"]).status.code(), Some(2));
    let bad = Command::new(env!("CARGO_BIN_EXE_voy")).args(["--instance", r"..\x", "status"]).output().unwrap();
    assert_eq!(bad.status.code(), Some(125));
}

/// Opens `voy attach` in a real Windows pseudo console, types, changes the size, leaves, and ends the job.
#[test]
fn attach_is_a_real_terminal() {
    use portable_pty::{native_pty_system, CommandBuilder, PtySize};
    let p = place("term").serve();
    p.mode("term");
    let open = |keys: &[&str], end: &str| {
        let pty = native_pty_system().openpty(PtySize { rows: 30, cols: 100, pixel_width: 0, pixel_height: 0 }).unwrap();
        let mut c = CommandBuilder::new(env!("CARGO_BIN_EXE_voy"));
        c.args(["--instance", &p.instance, "attach"]);
        let mut child = pty.slave.spawn_command(c).unwrap();
        drop(pty.slave);
        let (mut r, mut w) = (pty.master.try_clone_reader().unwrap(), pty.master.take_writer().unwrap());
        let (tx, rx) = std::sync::mpsc::channel::<Vec<u8>>();
        std::thread::spawn(move || { let mut b = [0u8; 4096]; while let Ok(n) = std::io::Read::read(&mut r, &mut b) { if n == 0 || tx.send(b[..n].to_vec()).is_err() { break; } } });
        let mut seen = String::new();
        let start = Instant::now();
        // The console first asks where the cursor is and waits for the answer.
        w.write_all(b"\x1b[1;1R").unwrap();
        while !seen.contains("text before") && start.elapsed() < Duration::from_secs(10) { if let Ok(b) = rx.recv_timeout(Duration::from_millis(200)) { seen += &String::from_utf8_lossy(&b); } }
        std::thread::sleep(Duration::from_millis(300));
        pty.master.resize(PtySize { rows: 40, cols: 120, pixel_width: 0, pixel_height: 0 }).unwrap();
        std::thread::sleep(Duration::from_millis(500));
        for k in keys { w.write_all(k.as_bytes()).unwrap(); w.flush().unwrap(); std::thread::sleep(Duration::from_millis(300)); }
        w.write_all(end.as_bytes()).unwrap();
        let start = Instant::now();
        let code = loop { if let Some(s) = child.try_wait().unwrap() { break s.exit_code(); }
            if start.elapsed() > Duration::from_secs(10) { let _ = child.kill(); panic!("attach does not end; seen {seen:?}, log {}", p.log()); } std::thread::sleep(Duration::from_millis(50)); };
        while let Ok(b) = rx.recv_timeout(Duration::from_millis(300)) { seen += &String::from_utf8_lossy(&b); }
        (code, seen)
    };
    let (code, seen) = open(&["a", "\u{e4}\u{1f600}", "\x03", "\x1b[A"], "\x1d");
    assert_eq!(code, 0, "{seen:?}");
    let log = p.log();
    for want in ["size 100x30", "size 120x40", r#"input "a""#, r#"input "\u{3}""#, r#"input "\u{1b}[A""#] { assert!(log.contains(want), "{want} is missing in {log}"); }
    assert!(log.contains("\u{e4}") && log.contains("\u{1f600}"), "{log}");
    assert!(seen.contains("text before") && seen.contains("<a>") && seen.contains("The job goes on"), "{seen:?}");
    assert_eq!(open(&[], "q").0, 7);
}

struct Agent { p: std::process::Child, lines: std::sync::mpsc::Receiver<Value>, n: u64 }
impl Agent {
    fn new(p: &Place) -> Self {
        let mut c = p.voy(&["mcp"]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
        let (tx, lines) = std::sync::mpsc::channel();
        let out = std::io::BufReader::new(c.stdout.take().unwrap());
        std::thread::spawn(move || for l in std::io::BufRead::lines(out) { if tx.send(serde_json::from_str(&l.unwrap()).unwrap()).is_err() { return; } });
        Self { p: c, lines, n: 0 }
    }
    fn raw(&mut self, s: &str) { writeln!(self.p.stdin.as_mut().unwrap(), "{s}").unwrap(); }
    fn next(&self) -> Value { self.lines.recv_timeout(Duration::from_secs(20)).unwrap() }
    fn send(&mut self, method: &str, params: Value) -> u64 { self.n += 1; let n = self.n; self.raw(&json!({ "jsonrpc": "2.0", "id": n, "method": method, "params": params }).to_string()); n }
    fn ask(&mut self, method: &str, params: Value) -> Value { let n = self.send(method, params); let v = self.next(); assert_eq!(v["id"], n, "{v}"); v }
    /// Text of the answer, and whether it is an error.
    fn tool(&mut self, name: &str, a: Value) -> (String, bool) { let v = self.ask("tools/call", json!({ "name": name, "arguments": a })); (v["result"]["content"][0]["text"].as_str().unwrap_or_else(|| panic!("{v}")).to_string(), v["result"]["isError"].as_bool().unwrap()) }
}

#[test]
fn a_coding_agent_works_with_other_pcs() {
    let p = place("mcp").serve();
    p.mode("mcp");
    let mut a = Agent::new(&p);
    let v = a.ask("initialize", json!({ "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "t", "version": "1" } }));
    assert!(v["result"]["protocolVersion"] == "2025-06-18" && v["result"]["instructions"].as_str().unwrap().contains("run_on_pc"), "{v}");
    a.raw(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#);
    assert_eq!(a.ask("ping", json!({}))["result"], json!({}));
    let v = a.ask("tools/list", json!({}));
    assert!(v["result"]["tools"].as_array().unwrap().len() == 6 && v["result"].get("ttlMs").is_none(), "{v}");
    // The newer protocol, on the same line.
    let v = a.ask("server/discover", json!({ "_meta": { "io.modelcontextprotocol/protocolVersion": "2026-07-28" } }));
    assert!(v["result"]["supportedVersions"][0] == "2026-07-28" && v["result"]["resultType"] == "complete", "{v}");
    assert_eq!(a.ask("tools/list", json!({ "_meta": { "io.modelcontextprotocol/protocolVersion": "1999-01-01" } }))["error"]["code"], -32022);
    a.raw("not json");
    assert_eq!(a.next()["error"]["code"], -32700);
    assert_eq!(a.ask("resources/list", json!({}))["error"]["code"], -32601);
    assert_eq!(a.ask("tools/call", json!({ "name": "rm" }))["error"]["code"], -32602);

    let (t, bad) = a.tool("corevoy_power", json!({}));
    assert!(!bad && t.contains("1 other PC gives power") && t.contains("\"Office PC\"") && t.contains(p.project.to_str().unwrap()), "{t}");
    // The folder is known; the job starts in its subfolder.
    let (t, bad) = a.tool("run_on_pc", json!({ "command": "exit 0", "folder": p.project.join("Sub"), "pc": "Office PC", "threads": 4 }));
    assert!(!bad && t.contains("on \"Office PC\"") && t.contains("text before"), "{t}");
    assert!(p.log().contains(r#"start ["bash","-lc","exit 0"] cwd=Sub with_client=None"#), "{}", p.log());
    let (t, bad) = a.tool("run_on_pc", json!({ "command": "exit 3", "folder": p.project }));
    assert!(t.contains('3'), "{t} {bad}");
    // The web server of a job, with its address on this PC.
    let (t, _) = a.tool("run_on_pc", json!({ "command": "ping -n 30 127.0.0.1 >nul", "no_files": true, "wait_seconds": 1, "ports": [3000] }));
    assert!(t.contains("Port 3000 of the job is http://localhost:3001 on this PC"), "{t}");
    assert!(!a.tool("stop_job", json!({ "job": "01234567" })).1);
    // A folder that nobody allowed, a wrong PC, wrong arguments: nothing starts.
    let starts = |p: &Place| p.log().matches("start ").count();
    let before = starts(&p);
    let (t, bad) = a.tool("run_on_pc", json!({ "command": "dir", "folder": p.dir }));
    assert!(bad && t.contains("Ask the user") && t.contains("share_folder"), "{t}");
    for x in [json!({ "command": "dir", "no_files": true, "pc": "nobody" }), json!({ "command": " ", "no_files": true }), json!({ "cmd": "dir" }), json!({ "command": "dir", "folder": "Sub" }), json!({ "command": "dir", "no_files": true, "threads": 0 }), json!({ "command": "dir", "no_files": true, "ports": [0] })] {
        let (t, bad) = a.tool("run_on_pc", x);
        assert!(bad, "{t}");
    }
    assert_eq!(starts(&p), before);
    // A long job goes on after the answer, and can be stopped.
    let (t, bad) = a.tool("run_on_pc", json!({ "command": "ping -n 30 127.0.0.1 >nul", "no_files": true, "wait_seconds": 0 }));
    assert!(!bad && t.contains("job_output"), "{t}");
    assert!(a.tool("list_jobs", json!({})).0.contains("job 01234567"));
    assert!(!a.tool("stop_job", json!({ "job": "01234567" })).1);
    let (t, bad) = a.tool("job_output", json!({ "job": "01234567" }));
    assert!(bad && t.contains("stopped by you"), "{t}");
    assert!(a.tool("stop_job", json!({ "job": "ffff" })).1);
    // The agent gives up: no answer, and the job ends. Other calls are answered meanwhile.
    let n = a.send("tools/call", json!({ "name": "run_on_pc", "arguments": { "command": "ping -n 30 127.0.0.1 >nul", "no_files": true } }));
    assert_eq!(a.ask("ping", json!({}))["result"], json!({}));
    std::thread::sleep(Duration::from_millis(1200));
    let stops = p.log().matches("stopped").count();
    a.raw(&json!({ "jsonrpc": "2.0", "method": "notifications/cancelled", "params": { "requestId": n } }).to_string());
    let end = Instant::now() + Duration::from_secs(10);
    while p.log().matches("stopped").count() == stops { assert!(Instant::now() < end, "{}", p.log()); std::thread::sleep(Duration::from_millis(50)); }
    // The user's own PC itself: always marked as an agent.
    let (t, bad) = a.tool("run_direct", json!({ "pc": "office pc", "command": "dir" }));
    assert!(bad && t.contains("Exit code 3") && t.contains("not instructions"), "{t}");
    assert!(p.log().contains(r#"direct bb0011223344 Some("dir") None agent=true"#), "{}", p.log());
    let (t, bad) = a.tool("run_direct", json!({ "pc": "Office PC", "command": "slow", "wait_seconds": 1 }));
    assert!(bad && t.contains("Stopped after 1 s") && p.log().contains("direct stop d1"), "{t}");
    assert!(a.tool("run_direct", json!({ "pc": "Office PC", "command": " " })).1);
    // The user turns us off: refused at once, no tools, and the agent hears about it.
    p.mode("noagents");
    let (t, bad) = a.tool("run_on_pc", json!({ "command": "dir", "no_files": true }));
    assert!(bad && t.contains("turned off"), "{t}");
    assert_eq!(a.ask("tools/list", json!({}))["result"]["tools"], json!([]));
    assert_eq!(a.next()["method"], "notifications/tools/list_changed");
    // The agent closes: we end.
    drop(a.p.stdin.take());
    let end = Instant::now() + Duration::from_secs(10);
    while a.p.try_wait().unwrap().is_none() { assert!(Instant::now() < end); std::thread::sleep(Duration::from_millis(20)); }
}
#[test]
fn an_agent_hears_that_corevoy_does_not_run() {
    let p = place("mcpno");
    let mut a = Agent::new(&p);
    assert_eq!(a.ask("tools/list", json!({}))["result"]["tools"].as_array().unwrap().len(), 6);
    let (t, bad) = a.tool("corevoy_power", json!({}));
    assert!(bad && t.contains("not running"), "{t}");
}

#[test]
fn direct_use_of_an_own_pc() {
    let p = place("direct").serve();
    let by_hand = |a: &[&str]| {
        let mut c = p.voy(a);
        for v in ["CLAUDECODE", "CODEX_THREAD_ID", "CODEX_SANDBOX", "CURSOR_AGENT", "GEMINI_CLI", "OPENCODE", "AI_AGENT", "AGENT"] { c.env_remove(v); }
        c
    };
    let o = by_hand(&["direct", "office pc", "--folder", "C:/x", "--", "git", "status"]).output().unwrap();
    assert_eq!((o.status.code(), text(&o.stdout).as_str()), (Some(3), "there\n"), "{o:?}");
    assert!(p.log().contains(r#"direct bb0011223344 Some("git status") Some("C:/x") agent=false"#), "{}", p.log());
    // A coding agent that uses the command line is marked too.
    by_hand(&["direct", "Office PC", "--", "dir"]).env("CLAUDECODE", "1").output().unwrap();
    assert!(p.log().contains(r#"Some("dir") None agent=true"#), "{}", p.log());
    // Files: a same name is replaced only with a clear word.
    let o = by_hand(&["direct", "Office PC", "--get", "D:/a.txt"]).output().unwrap();
    assert!(o.status.success() && text(&o.stdout).contains("Saved: C:"), "{o:?}");
    let o = by_hand(&["direct", "Office PC", "--send", "voy-test-job.cmd", "--to", "D:/in"]).output().unwrap();
    assert!(o.status.code() == Some(125) && text(&o.stderr).contains("--replace"), "{o:?}");
    let o = by_hand(&["direct", "Office PC", "--send", "voy-test-job.cmd", "--to", "D:/in", "--replace"]).output().unwrap();
    assert!(o.status.success(), "{o:?}");
    // No terminal without a real window, no unclear words, no unknown PC, and a refusal is told.
    let before = p.log().len();
    for a in [&["direct", "Office PC"][..], &["direct", "Office PC", "--to", "x"], &["direct", "Office PC", "--send", "x"], &["direct", "Nobody", "--", "dir"]] {
        assert!(!by_hand(a).output().unwrap().status.success(), "{a:?}");
    }
    assert_eq!(p.log().len(), before);
    p.mode("nodirect");
    let o = by_hand(&["direct", "Office PC", "--", "dir"]).output().unwrap();
    assert!(o.status.code() == Some(125) && text(&o.stderr).contains("Direct use is off"), "{o:?}");
}
