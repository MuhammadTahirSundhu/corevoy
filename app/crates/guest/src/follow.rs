//! Sends the kept output of a job to one viewer and goes on with new output until the job ends.
use crate::{mux::{gone, Tx}, outlog::{Kind, Piece, Reader}, proto::Msg};
use ps_core::{peer::StreamFrame, types::*};
use std::path::Path;
use tokio::sync::{mpsc, watch};

/// What a job tells its viewers: how much output there is, and its state.
#[derive(Clone, Debug, PartialEq)]
pub struct Tick { pub total: u64, pub state: JobState }

pub enum Sink { Mux(Tx), Chan(mpsc::Sender<StreamFrame>) }
impl Sink {
    pub async fn send(&self, f: StreamFrame) -> Result<()> {
        match self { Sink::Mux(t) => t.send(Msg::Frame(f)).await, Sink::Chan(c) => c.send(f).await.map_err(|_| gone()) }
    }
    async fn closed(&self) { match self { Sink::Mux(t) => t.closed().await, Sink::Chan(c) => c.closed().await } }
}

/// Order: output, then `State` with the end state, then `Exit` (-1 when there is no code).
/// Ends also when the viewer goes away or the job's own process disappears.
pub async fn follow(dir: &Path, from: u64, mut tick: watch::Receiver<Tick>, sink: &Sink) -> Result<()> {
    let mut r = Reader::open(dir, from);
    loop {
        let now = tick.borrow_and_update().clone();
        while let Some(p) = r.piece().map_err(|e| PsError::Internal(format!("The output cannot be read: {e}")))? {
            sink.send(match p { Piece::Data(Kind::Out, b) => StreamFrame::Out(b), Piece::Data(Kind::Err, b) => StreamFrame::Err(b), Piece::Skipped(n) => StreamFrame::Skipped(n) }).await?;
        }
        if now.state.ended() {
            let code = exit_code(&now.state);
            sink.send(StreamFrame::State(now.state)).await?;
            return sink.send(StreamFrame::Exit(code)).await;
        }
        tokio::select! {
            c = tick.changed() => if c.is_err() { return Err(gone()) },
            _ = sink.closed() => return Ok(()),
        }
    }
}
pub fn exit_code(s: &JobState) -> i32 { match s { JobState::Done { exit_code } | JobState::Failed { exit_code: Some(exit_code), .. } => *exit_code, _ => -1 } }
