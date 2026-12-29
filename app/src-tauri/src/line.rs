//! The line to the background program: JSON lines (see `ps_core::api`).
//! It connects by itself, again and again, and starts the program beside us when nobody answers.
use crate::os::{self, Conn};
use ps_core::{api::Request, types::PsError};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    path::PathBuf,
    process::Stdio,
    sync::{atomic::{AtomicBool, AtomicU64, Ordering}, Mutex, MutexGuard},
    time::{Duration, Instant},
};
use tokio::{
    io::{split, AsyncReadExt, AsyncWriteExt, ReadHalf},
    sync::{mpsc, oneshot},
    time::{sleep, timeout},
};

const MAX_LINE: usize = 32 << 20;
/// Long enough for a clean-up of the disk; every other call answers in moments.
const ANSWER_TIME: Duration = Duration::from_secs(180);
const START_AGAIN: Duration = Duration::from_secs(15);
type Answer = Result<Value, PsError>;

pub struct Line {
    instance: String,
    /// Tests start the background program themselves.
    may_start: bool,
    open: AtomicBool,
    next: AtomicU64,
    waiting: Mutex<HashMap<u64, oneshot::Sender<Answer>>>,
    out: Mutex<Option<mpsc::Sender<Vec<u8>>>>,
}
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}
fn gone() -> PsError {
    PsError::NotReady("the background program does not answer".into())
}
pub fn good_instance(s: &str) -> bool {
    !s.is_empty() && s.len() <= 32 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

impl Line {
    pub fn new(instance: String, may_start: bool) -> Self {
        Self { instance, may_start, open: false.into(), next: 1.into(), waiting: Mutex::default(), out: Mutex::default() }
    }
    pub fn is_open(&self) -> bool {
        self.open.load(Ordering::Acquire)
    }

    /// Sends one request and waits for its answer. Only requests that the contract knows leave this program.
    pub async fn call(&self, method: &str, params: Value) -> Answer {
        let mut request = json!({ "method": method });
        if !params.is_null() {
            request["params"] = params;
        }
        let request: Request = serde_json::from_value(request).map_err(|e| PsError::BadInput(e.to_string()))?;
        let mut line = serde_json::to_value(&request).map_err(|e| PsError::Internal(e.to_string()))?;
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        line["id"] = id.into();
        let mut line = line.to_string().into_bytes();
        line.push(b'\n');
        let out = lock(&self.out).clone().ok_or_else(gone)?;
        let (tx, rx) = oneshot::channel();
        lock(&self.waiting).insert(id, tx);
        // The line may have been lost between the two locks; then nobody else would take the entry away.
        if out.send(line).await.is_err() || !self.is_open() {
            lock(&self.waiting).remove(&id);
            return Err(gone());
        }
        match timeout(ANSWER_TIME, rx).await {
            Ok(Ok(answer)) => answer,
            Ok(Err(_)) => Err(gone()),
            Err(_) => {
                lock(&self.waiting).remove(&id);
                Err(PsError::NotReady("no answer in time".into()))
            }
        }
    }

    /// Runs as long as the window program. `on` hears every event, and `line` events made here.
    pub async fn run(&self, on: impl Fn(Value) + Send + Sync) {
        let (mut started, mut told) = (None::<Instant>, false);
        loop {
            match self.connect().await {
                Ok(pipe) => {
                    let (rd, mut wr) = split(pipe);
                    let (tx, mut rx) = mpsc::channel::<Vec<u8>>(64);
                    *lock(&self.out) = Some(tx);
                    self.open.store(true, Ordering::Release);
                    on(json!({ "event": "line", "data": "open" }));
                    let write = async {
                        while let Some(l) = rx.recv().await {
                            if !matches!(timeout(Duration::from_secs(10), wr.write_all(&l)).await, Ok(Ok(()))) {
                                return;
                            }
                        }
                    };
                    tokio::select! { () = self.read(rd, &on) => {}, () = write => {} }
                    self.open.store(false, Ordering::Release);
                    *lock(&self.out) = None;
                    // Dropping the senders tells every waiting call that the line is gone.
                    lock(&self.waiting).clear();
                    on(json!({ "event": "line", "data": "lost" }));
                    told = true;
                }
                Err(missing) => {
                    if !told {
                        told = true;
                        on(json!({ "event": "line", "data": "lost" }));
                    }
                    if missing && self.may_start && started.is_none_or(|t| t.elapsed() > START_AGAIN) {
                        started = Some(Instant::now());
                        self.start();
                    }
                }
            }
            sleep(Duration::from_millis(if started.is_some_and(|t| t.elapsed() < Duration::from_secs(5)) { 200 } else { 1000 })).await;
        }
    }

    /// Err(true): there is no such line, so the program does not run.
    async fn connect(&self) -> Result<Conn, bool> {
        let name = ps_core::pc::address(&self.instance).ok_or(false)?;
        for _ in 0..50 {
            match os::connect(&name).await {
                Ok(p) => return Ok(p),
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => sleep(Duration::from_millis(20)).await,
                Err(e) => return Err(e.kind() == std::io::ErrorKind::NotFound),
            }
        }
        Err(false)
    }

    async fn read(&self, mut rd: ReadHalf<Conn>, on: &(impl Fn(Value) + Send + Sync)) {
        let (mut buf, mut seen) = (Vec::with_capacity(64 << 10), 0);
        loop {
            while let Some(n) = buf[seen..].iter().position(|b| *b == b'\n') {
                let line: Vec<u8> = buf.drain(..=seen + n).collect();
                seen = 0;
                if let Ok(v) = serde_json::from_slice::<Value>(&line) {
                    self.take(v, on);
                }
            }
            seen = buf.len();
            if seen > MAX_LINE || !matches!(rd.read_buf(&mut buf).await, Ok(n) if n > 0) {
                return;
            }
        }
    }
    fn take(&self, mut v: Value, on: &impl Fn(Value)) {
        if v.get("event").is_some() {
            return on(v);
        }
        let Some(tx) = v.get("id").and_then(Value::as_u64).and_then(|id| lock(&self.waiting).remove(&id)) else { return };
        let answer = match v.get_mut("err") {
            Some(e) => Err(serde_json::from_value(e.take()).unwrap_or_else(|_| PsError::Internal("an unknown error".into()))),
            None => Ok(v.get_mut("ok").map(Value::take).unwrap_or_default()),
        };
        let _ = tx.send(answer);
    }

    fn start(&self) {
        let Some(exe) = service() else { return };
        let mut c = std::process::Command::new(exe);
        if self.instance != "main" {
            c.args(["--instance", &self.instance]);
        }
        // It goes on when this window ends. A failure shows as "does not answer", and it is tried again.
        let _ = os::start_apart(c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()));
    }
}
/// Only the program in our own folder, never one from the search path.
fn service() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?.with_file_name(ps_core::pc::program("corevoy-service"));
    exe.is_file().then_some(exe)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use tokio::io::{AsyncBufReadExt, BufReader};
    #[cfg(windows)]
    use tokio::net::windows::named_pipe::ServerOptions;

    #[test]
    fn names() {
        assert!(good_instance("main") && good_instance("a-1_b"));
        assert!(!good_instance("") && !good_instance(r"a\b") && !good_instance(&"x".repeat(33)));
    }

    #[tokio::test]
    async fn unknown_requests_stay_here() {
        let l = Line::new("test-none".into(), false);
        assert!(matches!(l.call("format_disk", Value::Null).await, Err(PsError::BadInput(_))));
        assert!(matches!(l.call("stop_job", json!({ "job": 5 })).await, Err(PsError::BadInput(_))));
        assert!(matches!(l.call("get_state", Value::Null).await, Err(PsError::NotReady(_))));
    }

    /// Answers in another order, an event, a refusal, a cut line and a new connection.
    #[cfg(windows)]
    #[tokio::test]
    async fn talks_and_connects_again() {
        let inst = format!("test-ui-{}", std::process::id());
        let name = format!(r"\\.\pipe\corevoy-{inst}");
        let first = ServerOptions::new().first_pipe_instance(true).create(&name).unwrap();
        let line = Arc::new(Line::new(inst, false));
        let (tx, mut events) = mpsc::unbounded_channel();
        let l2 = line.clone();
        let task = tokio::spawn(async move { l2.run(move |v| { let _ = tx.send(v); }).await });
        first.connect().await.unwrap();
        assert_eq!(events.recv().await.unwrap()["data"], "open");
        let (rd, mut wr) = split(first);
        let mut rd = BufReader::new(rd).lines();
        let (a, b) = (line.clone(), line.clone());
        let a = tokio::spawn(async move { a.call("get_state", Value::Null).await });
        let b = tokio::spawn(async move { b.call("stop_job", json!({ "job": "j1" })).await });
        let mut ids = HashMap::new();
        for _ in 0..2 {
            let v: Value = serde_json::from_str(&rd.next_line().await.unwrap().unwrap()).unwrap();
            ids.insert(v["method"].as_str().unwrap().to_string(), v["id"].as_u64().unwrap());
        }
        let text = format!("{}\n{}\n{}\n", json!({"id": ids["stop_job"], "err": {"code": "not_found", "detail": "x"}}), json!({"event": "notice", "data": 1}), json!({"id": ids["get_state"], "ok": 7}));
        let (x, y) = text.as_bytes().split_at(30);
        wr.write_all(x).await.unwrap();
        sleep(Duration::from_millis(20)).await;
        wr.write_all(y).await.unwrap();
        assert_eq!(a.await.unwrap().unwrap(), 7);
        assert!(matches!(b.await.unwrap(), Err(PsError::NotFound(_))));
        assert_eq!(events.recv().await.unwrap()["event"], "notice");
        // The line is cut while a call waits.
        let c = line.clone();
        let c = tokio::spawn(async move { c.call("get_state", Value::Null).await });
        rd.next_line().await.unwrap();
        let second = ServerOptions::new().create(&name).unwrap();
        drop((rd, wr));
        assert!(matches!(c.await.unwrap(), Err(PsError::NotReady(_))));
        assert_eq!(events.recv().await.unwrap()["data"], "lost");
        timeout(Duration::from_secs(5), second.connect()).await.unwrap().unwrap();
        assert_eq!(events.recv().await.unwrap()["data"], "open");
        task.abort();
    }
}
