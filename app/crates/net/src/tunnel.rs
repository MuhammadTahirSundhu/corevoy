//! A port inside our space on another PC, reachable here as localhost.
use crate::Net;
use ps_core::{
    peer::PeerRequest,
    types::{JobId, PeerId, PsError, Result},
};
use std::sync::Arc;
use tokio::{net::TcpListener, sync::Semaphore};
use tokio_util::sync::{CancellationToken, DropGuard};

const MAX_OPEN: usize = 64;

/// Open while this value lives.
pub struct Tunnel {
    pub local_port: u16,
    _stop: DropGuard,
}

impl Net {
    /// Listens on 127.0.0.1 only: on the same port number if it is free here, else on another one.
    /// Each connection opens its own `Tunnel` request, so the sharer checks every one of them.
    pub async fn tunnel(self: &Arc<Self>, to: &PeerId, job: &JobId, port: u16) -> Result<Tunnel> {
        let l = match TcpListener::bind(("127.0.0.1", port)).await {
            Ok(l) => l,
            Err(_) => TcpListener::bind(("127.0.0.1", 0)).await.map_err(|_| PsError::Internal("no local port is free".into()))?,
        };
        let local_port = l.local_addr().map_err(|_| PsError::Internal("the local port cannot be read".into()))?.port();
        let stop = CancellationToken::new();
        let (token, net, to, job) = (stop.clone(), Arc::downgrade(self), to.clone(), job.clone());
        tokio::spawn(async move {
            let slots = Arc::new(Semaphore::new(MAX_OPEN));
            loop {
                let accepted = tokio::select! { a = l.accept() => a, _ = token.cancelled() => return };
                let Ok((tcp, _)) = accepted else {
                    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
                    continue;
                };
                let (Some(net), Ok(slot)) = (net.upgrade(), slots.clone().try_acquire_owned()) else { continue };
                let _ = tcp.set_nodelay(true);
                let (to, req, token) = (to.clone(), PeerRequest::Tunnel { job: job.clone(), port }, token.clone());
                tokio::spawn(async move {
                    let _slot = slot;
                    let work = async {
                        let (_, io) = net.open(&to, req).await?;
                        drop(net);
                        io.join_bytes(tcp).await
                    };
                    tokio::select! {
                        r = work => if let Err(e) = r { tracing::debug!(error = %e, "a tunnel connection ended") },
                        _ = token.cancelled() => {}
                    }
                });
            }
        });
        Ok(Tunnel { local_port, _stop: stop.drop_guard() })
    }
}
