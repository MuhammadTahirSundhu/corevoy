//! Client for the local API (`ps_core::api`): one JSON object per line over the local connection.
use ps_core::{api::*, types::*};
use serde::de::DeserializeOwned;
use serde_json::Value;
use crate::os::Conn;
use std::{collections::VecDeque, time::Duration};
use tokio::{io::{AsyncReadExt, AsyncWriteExt}, time::timeout};

/// A line longer than this ends the connection.
const MAX_LINE: usize = 32 << 20;

#[derive(Debug)]
pub enum Event { State(Box<StateView>), Metrics(MetricsEvent), Output(OutputEvent), Notice(Notice) }

/// Why a call failed: only `Refused` is certain to have changed nothing.
#[derive(Debug)]
pub enum Fail { /** The background program said no. */ Refused(PsError), /** No clear answer: the request may have worked. */ Unknown(PsError) }
impl From<Fail> for PsError { fn from(f: Fail) -> Self { match f { Fail::Refused(e) | Fail::Unknown(e) => e } } }

pub struct Client { conn: Conn, buf: Vec<u8>, seen: usize, id: u64, waiting: VecDeque<Event> }

pub fn address(instance: &str) -> Result<String> {
    if instance.is_empty() || instance.len() > 40 || !instance.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') {
        return Err(PsError::BadInput("the instance name may have only letters, digits, - and _".into()));
    }
    ps_core::pc::address(instance).ok_or_else(|| PsError::NotReady("the home folder of this user is not known".into()))
}
pub(crate) fn cannot_reach(e: &std::io::Error) -> PsError {
    use std::io::ErrorKind::{ConnectionRefused, NotFound};
    if matches!(e.kind(), NotFound | ConnectionRefused) { return PsError::NotReady("Corevoy is not running on this PC. Open the Corevoy window first".into()); }
    PsError::NotReady(format!("cannot reach Corevoy on this PC: {e}"))
}
fn lost() -> PsError { PsError::NotReady("the connection to Corevoy on this PC ended".into()) }

impl Client {
    /// Fails quickly if the background program does not run. Refuses a program of another user.
    pub async fn connect(instance: &str, wait: Duration) -> Result<Self> {
        let name = address(instance)?;
        let conn = crate::os::connect(&name, wait).await?;
        Ok(Self { conn, buf: Vec::with_capacity(8192), seen: 0, id: 0, waiting: VecDeque::new() })
    }

    /// Sends a request and waits for its answer. Events that arrive meanwhile are kept for `event`.
    pub async fn call<T: DeserializeOwned>(&mut self, r: &Request, wait: Duration) -> Result<T> { Ok(self.call_sure(r, wait).await?) }
    /// Like `call`, for requests where it matters whether they may have worked in spite of the error.
    pub async fn call_sure<T: DeserializeOwned>(&mut self, r: &Request, wait: Duration) -> std::result::Result<T, Fail> {
        let v = timeout(wait, self.call_value(r)).await.map_err(|_| Fail::Unknown(PsError::NotReady("Corevoy did not answer in time".into())))??;
        serde_json::from_value(v).map_err(|e| Fail::Unknown(PsError::Internal(format!("answer not understood (is Corevoy up to date?): {e}"))))
    }
    async fn call_value(&mut self, r: &Request) -> std::result::Result<Value, Fail> {
        self.id += 1;
        let mut v = serde_json::to_value(r).map_err(|e| Fail::Refused(PsError::Internal(e.to_string())))?;
        v["id"] = self.id.into();
        let mut line = v.to_string().into_bytes();
        line.push(b'\n');
        self.conn.write_all(&line).await.map_err(|_| Fail::Unknown(lost()))?;
        loop {
            let mut v = self.line().await.map_err(Fail::Unknown)?;
            if v.get("id").and_then(Value::as_u64) == Some(self.id) {
                if let Some(e) = v.get_mut("err") {
                    return Err(match serde_json::from_value(e.take()) {
                        // `Internal`: something broke in the middle, so nothing is certain.
                        Ok(PsError::Internal(m)) => Fail::Unknown(PsError::Internal(m)),
                        Ok(e) => Fail::Refused(e),
                        Err(_) => Fail::Unknown(PsError::Internal("unknown error".into())),
                    });
                }
                return Ok(v.get_mut("ok").map(Value::take).unwrap_or(Value::Null));
            }
            if let Some(e) = event(v).map_err(Fail::Unknown)? { self.waiting.push_back(e); }
        }
    }
    /// Next event after `Subscribe`. May be cancelled (in `select!`) without losing data.
    pub async fn event(&mut self) -> Result<Event> {
        loop {
            if let Some(e) = self.waiting.pop_front() { return Ok(e); }
            if let Some(e) = event(self.line().await?)? { return Ok(e); }
        }
    }
    /// Events that already arrived; used after `JobOutput`, whose text contains them.
    pub fn drop_waiting_output(&mut self) { self.waiting.retain(|e| !matches!(e, Event::Output(_))); }

    async fn line(&mut self) -> Result<Value> {
        loop {
            if let Some(n) = self.buf[self.seen..].iter().position(|b| *b == b'\n') {
                let end = self.seen + n;
                let v = serde_json::from_slice(&self.buf[..end]).map_err(|e| PsError::Internal(format!("bad data from Corevoy: {e}")));
                self.buf.drain(..=end);
                self.seen = 0;
                return v;
            }
            self.seen = self.buf.len();
            if self.seen > MAX_LINE { return Err(PsError::Internal("too much data from Corevoy".into())); }
            // read_buf is safe to cancel: either nothing or everything read is in `buf`.
            if self.conn.read_buf(&mut self.buf).await.map_err(|_| lost())? == 0 { return Err(lost()); }
        }
    }
}
/// None = an event of a newer version that we do not know.
fn event(mut v: Value) -> Result<Option<Event>> {
    let data = v.get_mut("data").map(Value::take).unwrap_or(Value::Null);
    let bad = |e: serde_json::Error| PsError::Internal(format!("event not understood (is Corevoy up to date?): {e}"));
    Ok(match v.get("event").and_then(Value::as_str) {
        Some("state") => Some(Event::State(serde_json::from_value(data).map_err(bad)?)),
        Some("metrics") => Some(Event::Metrics(serde_json::from_value(data).map_err(bad)?)),
        Some("output") => Some(Event::Output(serde_json::from_value(data).map_err(bad)?)),
        Some("notice") => Some(Event::Notice(serde_json::from_value(data).map_err(bad)?)),
        _ => None,
    })
}
