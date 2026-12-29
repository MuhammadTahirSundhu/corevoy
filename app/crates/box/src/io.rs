//! Small helpers for running programs' channels.
use ps_core::{peer::StreamFrame, traits::Proc};
use tokio::sync::mpsc;

/// Frames that wait for a slow reader. Each is at most 64 KiB.
const QUEUE: usize = 16;

/// The caller's end and our end.
pub fn proc() -> (Proc, mpsc::Receiver<StreamFrame>, mpsc::Sender<StreamFrame>) {
    let ((itx, irx), (otx, orx)) = (mpsc::channel(QUEUE), mpsc::channel(QUEUE));
    (Proc { input: itx, output: orx }, irx, otx)
}
