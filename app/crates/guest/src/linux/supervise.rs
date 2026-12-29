//! One process per job: starts the program in the container of the user, keeps its output, gives
//! it to viewers, stops it, and writes down how it ended.
//!
//! Its control group has two children: `sup` (this process) and `job` (everything of the job).
//! Programs cannot leave `job`, so ending the group ends everything.
use super::{jobs::Job, space::{stat, Space}, sys::*};
use ps_core::{peer::StreamFrame, types::*};
use ps_guest::{follow::{follow, Sink, Tick}, mux::Mux, outlog::{Kind, Writer}, proto::{Msg, Req, Resp}};
use rustix::process::{kill_process, Pid, Signal};
use std::{fs::{self, File}, io::{Read, Write}, os::unix::process::{CommandExt, ExitStatusExt}, path::{Path, PathBuf}, process::{Command, ExitStatus, Stdio}, sync::{atomic::{AtomicBool, AtomicUsize, Ordering}, Arc}, time::Duration};
use tokio::sync::{mpsc, watch};

const GRACE: Duration = Duration::from_secs(10);

pub fn run(short: &str, id: &str) -> Result<()> {
    let s = Space::find(short)?;
    let j = Job::new(&s, &JobId(id.into()))?;
    // Waits: someone who looks at the state holds the lock for a moment. systemd allows each unit
    // name only once, so no other supervisor can have it.
    let Some(_alive) = lock(&j.dir.join("lock"), true)? else { return Err(int("This job runs already.")) };
    let spec: JobSpec = load_json(&j.spec_file())?.ok_or_else(|| int("The job has no text."))?;
    let _ = fs::remove_file(j.spec_file());
    ps_guest::check::spec(&spec)?;
    let r = small_runtime()?.block_on(work(&s, &j, &spec));
    if let Err(e) = &r { let _ = save_json(&j.dir.join("state.json"), &JobState::Failed { exit_code: None, message: format!("The job could not be started: {e}") }); }
    let _ = fs::remove_file(j.sock());
    r
}

/// Makes `sup` and `job` and gives the path of `job`.
fn groups() -> Result<PathBuf> {
    let me = fs::read_to_string("/proc/self/cgroup").map_err(int)?;
    let me = me.lines().find_map(|l| l.strip_prefix("0::/")).ok_or_else(|| int("no control group"))?;
    if !me.starts_with("corevoy.slice/corevoy-") || !me.ends_with(".service") { return Err(int("wrong control group")); }
    let g = Path::new("/sys/fs/cgroup").join(me);
    for d in ["sup", "job"] { fs::create_dir(g.join(d)).map_err(int)?; }
    fs::write(g.join("sup/cgroup.procs"), "0").map_err(int)?;
    fs::write(g.join("cgroup.subtree_control"), "+memory +pids").map_err(int)?;
    Ok(g.join("job"))
}
fn notify_ready() {
    let Ok(p) = std::env::var("NOTIFY_SOCKET") else { return };
    if let Ok(s) = std::os::unix::net::UnixDatagram::unbound() { let _ = s.send_to(b"READY=1", p); }
}

fn podman_exec(s: &Space, spec: &JobSpec) -> Vec<String> {
    let mut a = vec!["/usr/bin/podman".to_string()];
    a.extend(s.podman());
    a.extend(["exec", "--interactive", "--user", "1000:1000", "--detach-keys="].map(String::from));
    if spec.interactive { a.push("--tty".into()); }
    let mut dir = "/home/dev".to_string();
    if let Some(p) = &spec.project { dir = format!("{dir}/projects/{}", p.0); if !spec.cwd.is_empty() { dir = format!("{dir}/{}", spec.cwd); } }
    a.push(format!("--workdir={dir}"));
    let std = [("HOME", "/home/dev"), ("USER", "dev"), ("LOGNAME", "dev"), ("SHELL", "/bin/bash"), ("LANG", "C.UTF-8"), ("TERM", if spec.interactive { "xterm-256color" } else { "dumb" }), ("NPM_CONFIG_PREFIX", "/home/dev/.npm-global"),
        // The system is read-only, so pip can only write to the home folder anyway.
        ("PIP_BREAK_SYSTEM_PACKAGES", "1"),
        ("PATH", "/home/dev/.local/bin:/home/dev/.npm-global/bin:/home/dev/.cargo/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin")];
    for (k, v) in std { if !spec.env.iter().any(|(n, _)| n == k) { a.push(format!("--env={k}={v}")); } }
    for (k, v) in &spec.env { a.push(format!("--env={k}={v}")); }
    a.push("box".into());
    a.extend(spec.argv.iter().cloned());
    a
}

/// Runs between us and podman, as a new process: joins the job's group, takes the terminal,
/// gives up root, and becomes podman.
pub fn enter(group: &str, uid: &str, tty: &str, rest: &[&str]) -> Result<()> {
    let uid: u32 = uid.parse().map_err(int)?;
    fs::write(Path::new(group).join("cgroup.procs"), "0").map_err(int)?;
    let _ = fs::write("/proc/self/oom_score_adj", "300");
    rustix::process::setsid().map_err(int)?;
    if tty == "1" { rustix::process::ioctl_tiocsctty(std::io::stdin()).map_err(int)?; }
    become_user(uid)?;
    let (prog, args) = rest.split_first().ok_or_else(|| int("nothing to run"))?;
    Err(int(Command::new(prog).args(args).exec()))
}

enum Input { Pty(File), Pipe(Option<std::process::ChildStdin>) }
struct Shared { tick: watch::Sender<Tick>, input: mpsc::Sender<StreamFrame>, stop: watch::Sender<bool>, viewers: AtomicUsize, dir: PathBuf }

async fn work(s: &Space, j: &Job, spec: &JobSpec) -> Result<()> {
    let group = groups()?;
    let mut log = Writer::create(&j.dir).map_err(int)?;
    let _ = fs::remove_file(j.sock());
    let old = rustix::process::umask(rustix::fs::Mode::from_raw_mode(0o077));
    let listener = tokio::net::UnixListener::bind(j.sock()).map_err(int)?;
    rustix::process::umask(old);

    let mut c = Command::new(SELF);
    c.args(["enter", &group.display().to_string(), &s.uid().to_string(), if spec.interactive { "1" } else { "0" }]).args(podman_exec(s, spec));
    c.env_clear().env("PATH", "/usr/bin:/bin").env("XDG_RUNTIME_DIR", s.run_dir()).env("HOME", s.run_dir()).env("TERM", "xterm-256color").current_dir("/");
    let (tx, mut out) = mpsc::channel::<(Kind, Vec<u8>)>(16);
    let input;
    let mut child;
    if spec.interactive {
        use rustix::pty::*;
        let m = openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY | OpenptFlags::CLOEXEC).map_err(int)?;
        grantpt(&m).map_err(int)?;
        unlockpt(&m).map_err(int)?;
        let name = ptsname(&m, Vec::new()).map_err(int)?;
        let name = name.to_str().map_err(int)?.to_string();
        let slave = || { use std::os::unix::fs::OpenOptionsExt; fs::OpenOptions::new().read(true).write(true).custom_flags(libc::O_NOCTTY).open(&name).map_err(int) };
        let m = File::from(m);
        size(&m, 120, 32);
        std::os::unix::fs::chown(&name, Some(s.uid()), None).map_err(int)?;
        c.stdin(slave()?).stdout(slave()?).stderr(slave()?);
        child = c.spawn().map_err(int)?;
        reader(m.try_clone().map_err(int)?, Kind::Out, tx.clone());
        input = Input::Pty(m);
    } else {
        c.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        child = c.spawn().map_err(int)?;
        if let Some(o) = child.stdout.take() { reader(o, Kind::Out, tx.clone()); }
        if let Some(e) = child.stderr.take() { reader(e, Kind::Err, tx.clone()); }
        input = Input::Pipe(child.stdin.take());
    }
    // Our copies of the terminal's other end must go, or the end is never seen.
    drop((c, tx));
    save_json(&j.dir.join("state.json"), &JobState::Running)?;
    notify_ready();

    let (itx, irx) = mpsc::channel(64);
    writer(input, irx);
    let sh = Arc::new(Shared { tick: watch::Sender::new(Tick { total: 0, state: JobState::Running }), input: itx, stop: watch::Sender::new(false), viewers: AtomicUsize::new(0), dir: j.dir.clone() });
    let sh2 = sh.clone();
    tokio::spawn(async move { while let Ok((c, _)) = listener.accept().await { let (r, w) = c.into_split(); tokio::spawn(viewer(sh2.clone(), Mux::start(r, w))); } });

    let (etx, mut ended) = tokio::sync::oneshot::channel::<Option<ExitStatus>>();
    std::thread::spawn(move || { let _ = etx.send(child.wait().ok()); });
    let stopped = Arc::new(AtomicBool::new(false));
    let (g, st) = (group.clone(), stopped.clone());
    let mut want = sh.stop.subscribe();
    tokio::spawn(async move {
        if want.wait_for(|w| *w).await.is_err() { return; }
        st.store(true, Ordering::Relaxed);
        term(&g);
        tokio::time::sleep(GRACE).await;
        let _ = fs::write(g.join("cgroup.kill"), "1");
    });

    // Output until the program has ended, then what is still on the way.
    let mut status = None;
    let mut full = false;
    loop {
        let limit = async { if status.is_some() { tokio::time::sleep(Duration::from_secs(2)).await } else { std::future::pending().await } };
        tokio::select! {
            o = out.recv() => match o {
                Some((k, b)) => {
                    // A full disk must not end the job: the output is lost, the job goes on.
                    if !full { if let Err(e) = log.add(k, &b) { eprintln!("output of a job is not kept: {e}"); full = true; } }
                    let total = log.total();
                    sh.tick.send_modify(|t| t.total = total);
                }
                None => { if status.is_none() { status = Some((&mut ended).await.ok().flatten()); } break; }
            },
            e = &mut ended, if status.is_none() => { status = Some(e.ok().flatten()); let _ = fs::write(group.join("cgroup.kill"), "1"); }
            () = limit => break,
        }
    }
    let _ = fs::write(group.join("cgroup.kill"), "1");
    let state = end_state(status.flatten(), stopped.load(Ordering::Relaxed), stat(&group.join("memory.events"), "oom_kill ") > 0, &s.cgroup(), shell(spec));
    save_json(&j.dir.join("state.json"), &state)?;
    sh.tick.send_modify(|t| t.state = state);
    // Give viewers a moment to read the rest; later ones read the files.
    for _ in 0..50 { if sh.viewers.load(Ordering::Relaxed) == 0 { break; } tokio::time::sleep(Duration::from_millis(100)).await; }
    Ok(())
}

/// An open terminal with nothing but a shell in it.
fn shell(s: &JobSpec) -> bool {
    s.interactive && s.argv.first().is_some_and(|p| ["bash", "sh", "zsh", "dash"].contains(&p.rsplit('/').next().unwrap_or(p))) && s.argv[1..].iter().all(|a| a.starts_with('-') && a != "-c" && a != "-lc")
}
fn end_state(st: Option<ExitStatus>, stopped: bool, oom: bool, slice: &Path, shell: bool) -> JobState {
    let code = st.and_then(|s| s.code());
    if stopped { return JobState::Stopped { message: "Stopped on request.".into() }; }
    if oom && code != Some(0) {
        let max = fs::read_to_string(slice.join("memory.max")).ok().and_then(|s| s.trim().parse::<u64>().ok()).map_or(String::new(), |b| format!(" of {} MB", b >> 20));
        return JobState::Failed { exit_code: code, message: format!("The job needed more RAM than its limit{max}, so it was ended. Other jobs were not touched.") };
    }
    match code {
        // A shell leaves with the code of the last thing typed; that is no failure of the shell.
        Some(exit_code) if shell && exit_code < 128 && exit_code != 125 => JobState::Done { exit_code },
        Some(125) => JobState::Failed { exit_code: code, message: "The space could not start the job. See the output.".into() },
        Some(126) => JobState::Failed { exit_code: code, message: "The command cannot be run. See the output.".into() },
        Some(127) => JobState::Failed { exit_code: code, message: "The command was not found. See the output.".into() },
        Some(137) => JobState::Failed { exit_code: code, message: "The program was ended by force.".into() },
        Some(exit_code) => JobState::Done { exit_code },
        None => JobState::Failed { exit_code: st.and_then(|s| s.signal()).map(|n| 128 + n), message: "The program was ended by the system.".into() },
    }
}
/// TERM to every program in the container, not to our helpers around it.
fn term(group: &Path) {
    let Ok(ours) = fs::read_link("/proc/self/ns/pid") else { return };
    for p in fs::read_to_string(group.join("cgroup.procs")).unwrap_or_default().lines().filter_map(|l| l.parse::<i32>().ok()) {
        if fs::read_link(format!("/proc/{p}/ns/pid")).is_ok_and(|n| n != ours) { if let Some(p) = Pid::from_raw(p) { let _ = kill_process(p, Signal::TERM); } }
    }
}
fn size(m: &File, cols: u16, rows: u16) { let _ = rustix::termios::tcsetwinsize(m, rustix::termios::Winsize { ws_col: cols.clamp(1, 1000), ws_row: rows.clamp(1, 1000), ws_xpixel: 0, ws_ypixel: 0 }); }
fn reader(mut r: impl Read + Send + 'static, k: Kind, tx: mpsc::Sender<(Kind, Vec<u8>)>) {
    std::thread::spawn(move || {
        let mut b = vec![0u8; 32 << 10];
        loop {
            match r.read(&mut b) { Ok(0) => break, Ok(n) => if tx.blocking_send((k, b[..n].to_vec())).is_err() { break }, Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}, Err(_) => break }
        }
    });
}
/// Writes what viewers type. A program that does not read only blocks this thread.
fn writer(mut to: Input, mut rx: mpsc::Receiver<StreamFrame>) {
    std::thread::spawn(move || while let Some(f) = rx.blocking_recv() {
        match (f, &mut to) {
            (StreamFrame::In(b), Input::Pty(m)) => { let _ = m.write_all(&b); }
            (StreamFrame::In(b), Input::Pipe(Some(p))) => if p.write_all(&b).and_then(|()| p.flush()).is_err() { to = Input::Pipe(None); },
            (StreamFrame::InEnd, Input::Pty(m)) => { let _ = m.write_all(&[4]); }
            (StreamFrame::InEnd, Input::Pipe(_)) => to = Input::Pipe(None),
            (StreamFrame::Resize { cols, rows }, Input::Pty(m)) => size(m, cols, rows),
            _ => {}
        }
    });
}

async fn viewer(sh: Arc<Shared>, (mux, mut reqs): (Mux, mpsc::Receiver<(Req, ps_guest::mux::Stream)>)) {
    let first = tokio::select! { r = reqs.recv() => r, () = mux.ended() => None };
    if let Some((req, st)) = first {
        match req {
            Req::Attach { from, .. } => {
                sh.viewers.fetch_add(1, Ordering::Relaxed);
                let total = sh.tick.borrow().total;
                if from > total { let _ = st.tx.reply(Err(PsError::BadInput("There is not so much output.".into()))).await; }
                else if st.tx.reply(Ok(Resp::Ok)).await.is_ok() {
                    let ps_guest::mux::Stream { tx, mut rx } = st;
                    let to = sh.input.clone();
                    let input = tokio::spawn(async move { while let Some(m) = rx.recv().await { if let Msg::Frame(f) = m { if to.send(f).await.is_err() { break; } } } });
                    let _ = follow(&sh.dir, from, sh.tick.subscribe(), &Sink::Mux(tx)).await;
                    input.abort();
                }
                // The other side closes when it has read everything.
                let _ = tokio::time::timeout(Duration::from_secs(5), mux.ended()).await;
                sh.viewers.fetch_sub(1, Ordering::Relaxed);
            }
            Req::Stop { .. } => {
                sh.stop.send_replace(true);
                sh.viewers.fetch_add(1, Ordering::Relaxed);
                let _ = sh.tick.subscribe().wait_for(|t| t.state.ended()).await;
                let _ = st.tx.reply(Ok(Resp::Ok)).await;
                let _ = tokio::time::timeout(Duration::from_secs(5), mux.ended()).await;
                sh.viewers.fetch_sub(1, Ordering::Relaxed);
            }
            _ => {}
        }
    }
    mux.close();
}
