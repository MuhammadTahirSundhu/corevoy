//! One thread owns the whole state and the database. Everybody else sends it small jobs.
//! So there is no lock that could be held over an await, and changes happen one after another.
use crate::state::State;
use ps_core::types::{PsError, Result};
use std::panic::{catch_unwind, AssertUnwindSafe};
use tokio::sync::{mpsc, oneshot};

type Work = Box<dyn FnOnce(&mut State) + Send>;

#[derive(Clone)]
pub struct Hub {
    tx: mpsc::Sender<Work>,
}
impl Hub {
    /// `wake` is called after work that may have changed what the window shows.
    pub fn start(mut state: State, wake: impl Fn() + Send + 'static) -> Result<(Self, std::thread::JoinHandle<()>)> {
        let (tx, mut rx) = mpsc::channel::<Work>(1024);
        let thread = std::thread::Builder::new()
            .name("state".into())
            .spawn(move || {
                while let Some(work) = rx.blocking_recv() {
                    // A bug in one request must not take the program and running jobs down.
                    if catch_unwind(AssertUnwindSafe(|| work(&mut state))).is_err() {
                        tracing::error!("a request failed inside the state thread");
                    }
                    if std::mem::take(&mut state.dirty) {
                        wake();
                    }
                }
                state.close();
            })
            .map_err(|e| PsError::Internal(format!("state thread: {e}")))?;
        Ok((Self { tx }, thread))
    }
    /// Work that may change the state.
    pub async fn with<R: Send + 'static>(&self, f: impl FnOnce(&mut State) -> Result<R> + Send + 'static) -> Result<R> {
        self.run(move |s| {
            s.dirty = true;
            f(s)
        })
        .await
    }
    /// Work that only looks.
    pub async fn read<R: Send + 'static>(&self, f: impl FnOnce(&mut State) -> Result<R> + Send + 'static) -> Result<R> {
        self.run(f).await
    }
    async fn run<R: Send + 'static>(&self, f: impl FnOnce(&mut State) -> Result<R> + Send + 'static) -> Result<R> {
        let gone = || PsError::Internal("the background program is closing".into());
        let (tx, rx) = oneshot::channel();
        let work: Work = Box::new(move |s| {
            let _ = tx.send(f(s));
        });
        self.tx.send(work).await.map_err(|_| gone())?;
        rx.await.map_err(|_| gone())?
    }
}
