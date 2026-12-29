//! The local connection for the window and the command line: only the current user of this PC, no
//! remote clients, one JSON object per line. See `os::Door`.
use crate::{app::App, state::*, os::{Conn, Door}};
use ps_core::{api::*, peer::StreamFrame, types::*};
use serde_json::{json, Value};
use std::{
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc,
    },
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt, ReadHalf},
    sync::{mpsc, Semaphore},
    time::{sleep, timeout},
};
use tokio_util::sync::CancellationToken;

pub(crate) const MAX_CLIENTS: usize = 32;
const MAX_LINE: usize = 1 << 20;
/// Messages that wait for one client. Output comes in pieces of at most 64 KiB.
const QUEUE: usize = 256;
const MAX_OPEN: usize = 32;
const WRITE_TIME: Duration = Duration::from_secs(15);

pub async fn serve(mut door: Door, app: Arc<App>) -> Result<()> {
    let slots = Arc::new(Semaphore::new(MAX_CLIENTS));
    let next_id = AtomicU64::new(1);
    loop {
        let slot = slots.clone().acquire_owned().await.map_err(|_| PsError::Internal("closing".into()))?;
        let conn = door.next().await;
        let (app2, id) = (app.clone(), next_id.fetch_add(1, Ordering::Relaxed));
        app.spawn("client", async move {
            let _slot = slot;
            client(app2, id, conn).await
        });
    }
}

async fn client(app: Arc<App>, id: u64, conn: Conn) -> Result<()> {
    let (mut rd, mut wr) = tokio::io::split(conn);
    let (tx, mut rx) = mpsc::channel::<Arc<str>>(QUEUE);
    let kill = CancellationToken::new();
    let (tx2, kill2) = (tx.clone(), kill.clone());
    app.hub
        .read(move |s| {
            s.clients.insert(id, Client { tx: tx2, subscribed: false, kill: kill2 });
            Ok(())
        })
        .await?;
    let write = async {
        while let Some(m) = rx.recv().await {
            let line = async {
                wr.write_all(m.as_bytes()).await?;
                wr.write_all(b"\n").await
            };
            // A client that stands still is dropped, it never holds up the others.
            match timeout(WRITE_TIME, line).await {
                Ok(Ok(())) => {}
                _ => return,
            }
        }
    };
    tokio::select! {
        () = read(&app, id, &mut rd, &tx) => {}
        () = write => {}
        _ = kill.cancelled() => {}
    }
    app.hub
        .with(move |s| {
            s.clients.remove(&id);
            s.client_gone(id)
        })
        .await?;
    app.jobs_wake.notify_one();
    Ok(())
}

async fn read(app: &Arc<App>, client: u64, rd: &mut ReadHalf<Conn>, tx: &mpsc::Sender<Arc<str>>) {
    let open = Arc::new(Semaphore::new(MAX_OPEN));
    let mut buf: Vec<u8> = Vec::with_capacity(8192);
    let (mut seen, mut wrong) = (0usize, 0u32);
    loop {
        if let Some(n) = buf[seen..].iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = buf.drain(..=seen + n).collect();
            seen = 0;
            if line.trim_ascii().is_empty() {
                continue;
            }
            match parse(&line) {
                Ok((id, req)) => {
                    let Ok(slot) = open.clone().acquire_owned().await else { return };
                    if let Some(rest) = in_order(app, client, id, req).await {
                        let (app, tx) = (app.clone(), tx.clone());
                        tokio::spawn(async move {
                            let _slot = slot;
                            let r = crate::api::call(&app, client, rest).await;
                            let _ = tx.send(answer(id, r)).await;
                        });
                    }
                }
                Err((id, m)) => {
                    wrong += 1;
                    if tx.send(answer(id, Err(PsError::BadInput(m)))).await.is_err() || wrong > 100 {
                        return;
                    }
                }
            }
            continue;
        }
        seen = buf.len();
        if buf.len() > MAX_LINE {
            let _ = tx.send(answer(0, Err(PsError::BadInput("The message is too long".into())))).await;
            // Let the answer go out before the end.
            sleep(Duration::from_millis(200)).await;
            return;
        }
        match rd.read_buf(&mut buf).await {
            Ok(n) if n > 0 => {}
            _ => return,
        }
    }
}

fn answer(id: u64, r: Result<Value>) -> Arc<str> {
    match r {
        Ok(v) => json!({ "id": id, "ok": v }),
        Err(e) => json!({ "id": id, "err": e }),
    }
    .to_string()
    .into()
}
fn parse(line: &[u8]) -> std::result::Result<(u64, Request), (u64, String)> {
    let mut v: Value = serde_json::from_slice(line).map_err(|_| (0, "This is not one JSON object per line".to_string()))?;
    let o = v.as_object_mut().ok_or((0, "This is not a JSON object".to_string()))?;
    let id = o.remove("id").and_then(|i| i.as_u64()).ok_or((0, "The number `id` is missing".to_string()))?;
    // Requests without parameters may come with an empty object.
    if o.get("params").is_some_and(|p| p.is_null() || p.as_object().is_some_and(|p| p.is_empty())) {
        o.remove("params");
    }
    serde_json::from_value(v).map(|r| (id, r)).map_err(|e| (id, format!("Unknown request: {e}")))
}

/// Requests where the order counts are done before the next line is read. Their answers are
/// queued inside the state thread, so events and answers never overtake each other.
async fn in_order(app: &Arc<App>, client: u64, id: u64, req: Request) -> Option<Request> {
    let reply = move |s: &mut State, r: Result<Value>| {
        if let Some(c) = s.clients.get(&client) {
            c.push(answer(id, r));
        }
        Ok(())
    };
    let r = match req {
        Request::Subscribe => {
            let r = app
                .hub
                .with(move |s| {
                    if let Some(c) = s.clients.get_mut(&client) {
                        c.subscribed = true;
                    }
                    let v = serde_json::to_value(s.view()).map_err(|e| PsError::Internal(e.to_string()));
                    reply(s, v)
                })
                .await;
            app.limit_wake.notify_one();
            app.watch_rev.send_modify(|v| *v += 1);
            r
        }
        Request::JobOutput { job } => {
            app.hub
                .read(move |s| {
                    let r = s.output_text(&job).map(Value::String);
                    reply(s, r)
                })
                .await
        }
        Request::JobInput { job, data } => {
            app.hub
                .read(move |s| {
                    let r = s.job_input(&job, StreamFrame::In(data.into_bytes())).map(|_| Value::Null);
                    reply(s, r)
                })
                .await
        }
        Request::ResizeJob { job, cols, rows } => {
            app.hub
                .read(move |s| {
                    let r = s.job_input(&job, StreamFrame::Resize { cols: cols.clamp(1, 1000), rows: rows.clamp(1, 1000) }).map(|_| Value::Null);
                    reply(s, r)
                })
                .await
        }
        other => return Some(other),
    };
    if let Err(e) = r {
        tracing::warn!("client request: {e}");
    }
    None
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    #[test]
    fn lines() {
        assert!(matches!(parse(br#"{"id":3,"method":"get_state"}"#), Ok((3, Request::GetState))));
        assert!(matches!(parse(br#"{"id":3,"method":"get_state","params":{}}"#), Ok((3, Request::GetState))));
        assert!(matches!(parse(br#"{"id":4,"method":"set_roles","params":{"borrow":true,"lend":false}}"#), Ok((4, Request::SetRoles { .. }))));
        for (bad, id) in [("x", 0), ("[]", 0), (r#"{"method":"get_state"}"#, 0), (r#"{"id":9,"method":"format_disk"}"#, 9), (r#"{"id":9,"method":"set_roles"}"#, 9)] {
            assert_eq!(parse(bad.as_bytes()).unwrap_err().0, id);
        }
    }
}
