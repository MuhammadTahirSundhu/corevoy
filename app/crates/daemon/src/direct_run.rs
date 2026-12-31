//! Terminals and commands that another PC of the same person starts here. They run as the
//! person of this PC, without a space and without limits.
use crate::os::Tree;
use ps_core::{peer::StreamFrame, traits::Proc, types::*};
use std::{
    io::{Read, Write},
    path::Path,
    process::Stdio,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering::SeqCst},
        Arc, Mutex,
    },
    thread,
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWriteExt},
    sync::mpsc,
    time::timeout,
};
use tokio_util::sync::CancellationToken;

const WAITING: usize = 64;
/// A program that ended may have left others that hold its output open. Quiet for so long = the end.
const QUIET: Duration = Duration::from_millis(700);

/// Ends the program and all it started when it is dropped, unless it ended by itself before.
pub struct Running(Arc<Tree>);
impl Drop for Running {
    fn drop(&mut self) {
        self.0.end();
    }
}
fn bad(e: impl std::fmt::Display) -> PsError {
    PsError::Internal(format!("The program could not start: {e}"))
}

#[cfg(windows)]
fn shell() -> std::path::PathBuf {
    // The whole path: a file with this name in the start folder must not be taken.
    let root = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
    Path::new(&root).join("System32\\WindowsPowerShell\\v1.0\\powershell.exe")
}
#[cfg(unix)]
fn shell() -> std::path::PathBuf {
    std::env::var_os("SHELL").map(std::path::PathBuf::from).filter(|p| p.is_absolute() && p.is_file()).unwrap_or_else(|| "/bin/bash".into())
}
#[cfg(windows)]
fn args(command: &str) -> Vec<String> {
    // Text as UTF-8, and the exit code of the last program like in a terminal.
    let text = format!(
        "[Console]::OutputEncoding=[Text.Encoding]::UTF8;$OutputEncoding=[Text.Encoding]::UTF8;$ProgressPreference='SilentlyContinue'\n{command}\nif(-not $?){{if($LASTEXITCODE){{exit $LASTEXITCODE}}exit 1}}"
    );
    ["-NoLogo", "-NoProfile", "-NonInteractive", "-Command"].into_iter().map(String::from).chain([text]).collect()
}
#[cfg(unix)]
fn args(command: &str) -> Vec<String> {
    vec!["-lc".into(), command.into()]
}

/// One command, through the shell of this PC.
pub fn command(command: &str, folder: &Path, input: bool) -> Result<(Proc, Running)> {
    let mut c = tokio::process::Command::new(shell());
    c.args(args(command)).current_dir(folder).stdout(Stdio::piped()).stderr(Stdio::piped());
    c.stdin(if input { Stdio::piped() } else { Stdio::null() });
    crate::os::quiet(&mut c);
    let mut child = c.spawn().map_err(bad)?;
    let tree = Arc::new(Tree::of(child.id().ok_or_else(|| bad("it ended at once"))?)?);
    let (in_tx, mut in_rx) = mpsc::channel::<StreamFrame>(WAITING);
    let (out_tx, output) = mpsc::channel::<StreamFrame>(WAITING);
    let mut stdin = child.stdin.take();
    tokio::spawn(async move {
        while let Some(f) = in_rx.recv().await {
            match (f, &mut stdin) {
                (StreamFrame::In(b), Some(w)) => {
                    if w.write_all(&b).await.is_err() {
                        stdin = None;
                    }
                }
                (StreamFrame::InEnd, _) => stdin = None,
                _ => {}
            }
        }
    });
    let ended = CancellationToken::new();
    let out = child.stdout.take().map(|r| tokio::spawn(copy(r, out_tx.clone(), ended.clone(), StreamFrame::Out)));
    let err = child.stderr.take().map(|r| tokio::spawn(copy(r, out_tx.clone(), ended.clone(), StreamFrame::Err)));
    let t = tree.clone();
    tokio::spawn(async move {
        let code = child.wait().await.ok().and_then(|s| s.code()).unwrap_or(-1);
        t.let_go();
        ended.cancel();
        for x in [out, err].into_iter().flatten() {
            let _ = x.await;
        }
        let _ = out_tx.send(StreamFrame::Exit(code)).await;
    });
    Ok((Proc { input: in_tx, output }, Running(tree)))
}
async fn copy(mut from: impl AsyncRead + Unpin, to: mpsc::Sender<StreamFrame>, ended: CancellationToken, frame: fn(Vec<u8>) -> StreamFrame) {
    let mut buf = vec![0u8; 32 * 1024];
    loop {
        let n = tokio::select! {
            r = from.read(&mut buf) => r,
            _ = ended.cancelled() => match timeout(QUIET, from.read(&mut buf)).await { Ok(r) => r, Err(_) => return },
        };
        match n {
            Ok(n) if n > 0 => {
                if to.send(frame(buf[..n].to_vec())).await.is_err() {
                    return;
                }
            }
            _ => return,
        }
    }
}

/// A terminal with the shell of this PC.
pub fn terminal(folder: &Path, (cols, rows): (u16, u16)) -> Result<(Proc, Running)> {
    let size = |cols: u16, rows: u16| portable_pty::PtySize { cols: cols.clamp(1, 1000), rows: rows.clamp(1, 1000), pixel_width: 0, pixel_height: 0 };
    let pair = portable_pty::native_pty_system().openpty(size(cols, rows)).map_err(bad)?;
    let mut c = portable_pty::CommandBuilder::new(shell());
    c.cwd(folder);
    if cfg!(windows) {
        c.arg("-NoLogo");
    } else {
        c.arg("-l");
        c.env("TERM", "xterm-256color");
    }
    let mut reader = pair.master.try_clone_reader().map_err(bad)?;
    let mut writer = pair.master.take_writer().map_err(bad)?;
    let mut child = pair.slave.spawn_command(c).map_err(bad)?;
    drop(pair.slave);
    let tree = match child.process_id().ok_or_else(|| bad("it ended at once")).and_then(Tree::of) {
        Ok(t) => Arc::new(t),
        Err(e) => {
            let _ = child.kill();
            return Err(e);
        }
    };
    let master = Arc::new(Mutex::new(Some(pair.master)));
    let (in_tx, mut in_rx) = mpsc::channel::<StreamFrame>(WAITING);
    let (out_tx, output) = mpsc::channel::<StreamFrame>(WAITING);

    let m = master.clone();
    thread::spawn(move || {
        while let Some(f) = in_rx.blocking_recv() {
            match f {
                StreamFrame::In(b) => {
                    if writer.write_all(&b).and_then(|()| writer.flush()).is_err() {
                        return;
                    }
                }
                StreamFrame::Resize { cols, rows } => {
                    if let Some(m) = &*m.lock().unwrap_or_else(|e| e.into_inner()) {
                        let _ = m.resize(size(cols, rows));
                    }
                }
                _ => {}
            }
        }
    });
    // The reader goes on to the end even if nobody listens: Windows waits for that when it closes a terminal.
    let (reads, busy, done) = (Arc::new(AtomicU64::new(0)), Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
    let sender = Arc::new(Mutex::new(Some(out_tx.clone())));
    let (r, b, d, s) = (reads.clone(), busy.clone(), done.clone(), sender.clone());
    thread::spawn(move || {
        let mut buf = vec![0u8; 32 * 1024];
        while let Ok(n @ 1..) = reader.read(&mut buf) {
            b.store(true, SeqCst);
            r.fetch_add(1, SeqCst);
            let to = s.lock().unwrap_or_else(|e| e.into_inner()).clone();
            if let Some(to) = to {
                let _ = to.blocking_send(StreamFrame::Out(buf[..n].to_vec()));
            }
            b.store(false, SeqCst);
        }
        d.store(true, SeqCst);
        s.lock().unwrap_or_else(|e| e.into_inner()).take();
    });
    let t = tree.clone();
    thread::spawn(move || {
        let code = child.wait().map_or(-1, |s| s.exit_code() as i32);
        t.let_go();
        // Closes the terminal; the reader gets the rest and then its end.
        master.lock().unwrap_or_else(|e| e.into_inner()).take();
        while !done.load(SeqCst) {
            let n = reads.load(SeqCst);
            thread::sleep(QUIET);
            if n == reads.load(SeqCst) && !busy.load(SeqCst) {
                break;
            }
        }
        sender.lock().unwrap_or_else(|e| e.into_inner()).take();
        let _ = out_tx.blocking_send(StreamFrame::Exit(code));
    });
    Ok((Proc { input: in_tx, output }, Running(tree)))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use std::time::Instant;

    async fn all(p: &mut Proc) -> (String, String, Option<i32>) {
        let (mut out, mut err, mut code) = (vec![], vec![], None);
        while let Some(f) = timeout(Duration::from_secs(60), p.output.recv()).await.unwrap() {
            match f {
                StreamFrame::Out(b) => out.extend(b),
                StreamFrame::Err(b) => err.extend(b),
                StreamFrame::Exit(c) => code = Some(c),
                _ => {}
            }
        }
        (String::from_utf8_lossy(&out).into(), String::from_utf8_lossy(&err).into(), code)
    }
    #[tokio::test]
    async fn a_command_with_output_and_code() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("here.txt"), "x").unwrap();
        let text = if cfg!(windows) { "Write-Output \"häl lo\"; (Get-ChildItem).Name; cmd /c exit 3" } else { "echo \"häl lo\"; ls; exit 3" };
        let (mut p, _r) = command(text, d.path(), false).unwrap();
        let (out, _, code) = all(&mut p).await;
        assert!(out.contains("häl lo") && out.contains("here.txt"), "{out}");
        assert_eq!(code, Some(3));
        let (mut p, _r) = command("no-such-program-here", d.path(), false).unwrap();
        let (_, err, code) = all(&mut p).await;
        assert!(err.contains("no-such-program-here") && code != Some(0), "{err} {code:?}");
    }
    #[tokio::test]
    async fn a_command_reads_its_input() {
        let d = tempfile::tempdir().unwrap();
        let text = if cfg!(windows) { "$input | ForEach-Object { \"got $_\" }" } else { "sed 's/^/got /'" };
        let (mut p, _r) = command(text, d.path(), true).unwrap();
        p.input.send(StreamFrame::In(b"one\ntwo\n".to_vec())).await.unwrap();
        p.input.send(StreamFrame::InEnd).await.unwrap();
        let (out, err, code) = all(&mut p).await;
        assert!(out.contains("got one") && out.contains("got two"), "{out} {err}");
        assert_eq!(code, Some(0));
    }
    #[tokio::test]
    async fn dropping_ends_all_programs() {
        let d = tempfile::tempdir().unwrap();
        // A program inside a program writes on and on.
        let text = if cfg!(windows) { "cmd /c \"for /l %i in (1,1,600) do @(echo %i>>t.txt & ping -n 2 127.0.0.1 >nul)\"" } else { "sh -c 'while true; do echo 1 >> t.txt; sleep 0.3; done'" };
        let (p, r) = command(text, d.path(), false).unwrap();
        let file = d.path().join("t.txt");
        let start = Instant::now();
        while !file.exists() {
            assert!(start.elapsed() < Duration::from_secs(60));
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        drop((r, p));
        tokio::time::sleep(Duration::from_millis(500)).await;
        let len = std::fs::metadata(&file).unwrap().len();
        tokio::time::sleep(Duration::from_millis(2500)).await;
        assert_eq!(std::fs::metadata(&file).unwrap().len(), len, "it still runs");
    }
    #[tokio::test]
    async fn a_terminal_takes_typing_and_ends() {
        let d = tempfile::tempdir().unwrap();
        let (mut p, _r) = terminal(d.path(), (100, 30)).unwrap();
        p.input.send(StreamFrame::Resize { cols: 90, rows: 25 }).await.unwrap();
        // Windows asks the terminal where its cursor is and waits for the answer. A Linux shell does not ask and would take it as typing.
        if cfg!(windows) {
            p.input.send(StreamFrame::In(b"\x1b[1;1R".to_vec())).await.unwrap();
        }
        p.input.send(StreamFrame::In(b"echo ty''ped; exit 5\r".to_vec())).await.unwrap();
        let (out, _, code) = all(&mut p).await;
        assert!(out.contains("typed"), "{out}");
        assert_eq!(code, Some(5));
    }
}
