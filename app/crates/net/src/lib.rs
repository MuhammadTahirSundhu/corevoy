//! Encrypted connections between PCs (iroh), pairing, and tunnels. See docs/ARCHITECTURE.md.
//!
//! - The caller of a request is always the key that the connection proved, never a message field.
//! - Without the relay setting there is no relay transport in the endpoint at all, and no public
//!   address lookup service is ever added: only direct addresses and, if wanted, mDNS.
//! - Nothing here logs codes, keys, secrets or contents.
mod addr;
mod discover;
mod net;
mod pair;
mod tunnel;
mod wire;

pub use net::{Net, NetConfig, PeerHandler};
pub use pair::{InviteKind, PairAnswer, PairEvent};
pub use tunnel::Tunnel;
pub use wire::{Frames, PeerIo};

use ps_core::types::{PeerId, PsError, Result};
use std::sync::{Mutex, MutexGuard};

/// A panic in one task must not take the others down.
pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}
pub(crate) fn to_peer(id: &iroh::EndpointId) -> PeerId {
    PeerId(hex::encode(id.as_bytes()))
}
pub(crate) fn to_endpoint(p: &PeerId) -> Result<iroh::EndpointId> {
    let bad = || PsError::BadInput("this is not a PC id".into());
    let mut b = [0u8; 32];
    hex::decode_to_slice(&p.0, &mut b).map_err(|_| bad())?;
    // One spelling per key, so a map can never hold the same PC twice.
    if p.0.bytes().any(|c| c.is_ascii_uppercase()) {
        return Err(bad());
    }
    iroh::EndpointId::from_bytes(&b).map_err(|_| bad())
}
/// Start of a PC id, for logs.
pub(crate) fn short(p: &PeerId) -> &str {
    p.0.get(..8).unwrap_or("?")
}
