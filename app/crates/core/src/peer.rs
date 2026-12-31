//! Messages between two PCs. One iroh bi-stream per request: a length-prefixed postcard
//! `PeerRequest`, then `PeerReply`, then raw data where noted. Frames <= 1 MiB.
//! The caller is ALWAYS the authenticated iroh endpoint id, never a field in a message.
use crate::{trust::*, types::*};
use serde::{Deserialize, Serialize};

pub const ALPN: &[u8] = b"corevoy/1";
pub const ALPN_PAIR: &[u8] = b"corevoy-pair/1";
pub const MAX_FRAME: usize = 1 << 20;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum PeerRequest {
    /// Exchange rosters, passes, facts and offer. Sent on connect and every 30 s.
    Hello { rosters: Vec<Signed>, passes: Vec<Signed>, cancels: Vec<Signed>, facts: PcFacts, person: String, pc_name: String, version: String },
    /// Server keeps the stream open and sends `Live` frames once a second.
    Watch,
    /// The sharer reserves first, then answers. A reservation without Start ends after 60 s.
    Reserve { spec: JobSpec },
    Release { job: JobId },
    /// Which of these blobs (blake3) does the space of the caller miss?
    Missing { job: JobId, hashes: Vec<[u8; 32]> },
    /// After the reply: raw blobs, each `u64 len || bytes`. The receiver checks every hash.
    PutBlobs { job: JobId, hashes: Vec<[u8; 32]> },
    GetBlobs { job: JobId, hashes: Vec<[u8; 32]> },
    /// Puts the project in place from blobs. `manifest` = postcard of ps_files::Manifest.
    PlaceProject { job: JobId, manifest: Vec<u8> },
    Start { job: JobId },
    /// Bi-directional `StreamFrame`s. Can be re-opened after a cut: `from` = output offset.
    Attach { job: JobId, from: u64 },
    Stop { job: JobId },
    /// The files after the job: reply `Manifest`.
    ResultManifest { job: JobId },
    JobStatus { job: JobId },
    /// Raw bytes both ways to 127.0.0.1:port INSIDE the caller's space; only ports in the spec.
    Tunnel { job: JobId, port: u16 },
    /// Delete the caller's copy of a project, or everything of the caller.
    Forget { project: Option<ProjectId> },
    /// Audit entries on the peer that concern the caller, for comparing both logs.
    AuditSince { seq: u64 },
    /// The caller leaves this group. Group owners then sign a roster without the caller.
    Leave { group: GroupId },
    /// What time is it there? Answered to every known PC, also when its permission is not good.
    Time,
    /// Where are the other members of our common groups? Reply `Addrs`.
    Addrs,
    /// Files with their size. Reply `Have`, then pieces from there on, each confirmed; see `parts` of the daemon.
    PutParts { job: JobId, files: Vec<([u8; 32], u64)> },
    /// Files, and from which byte on.
    GetParts { job: JobId, files: Vec<([u8; 32], u64)> },
    /// Jobs of the caller wait and could run here: what the next one needs, and the threads of all
    /// together. `None` = nothing waits any more. Said again every few seconds. Reply `Turn`.
    Waiting { next: Option<Power>, threads: u32 },
    /// Use this PC directly, without a space: only for a PC of the same person that was chosen here.
    Direct { /** An AI agent asks, not a person. */ agent: bool, ask: DirectAsk },
}
/// One thing at a time, like SSH. Paths are those of the PC that is asked. Reply `Direct`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum DirectAsk {
    /// May I, and as whom?
    Hello,
    /// After the reply `Go`: `StreamFrame`s both ways. `None` = a terminal. `size` = (columns, rows) of the terminal.
    /// Without `input` the command gets none.
    Run { command: Option<String>, folder: Option<String>, size: (u16, u16), input: bool },
    /// `None` = the home folder. An empty path = the disks (Windows).
    List { path: Option<String> },
    /// After the reply `File`: the raw bytes.
    Get { path: String },
    /// After the reply `Go`: the raw bytes. Then the reply `Done`. `Exists` = the name is taken and nothing was changed.
    Put { folder: String, name: String, size: u64, replace: bool },
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum DirectReply {
    Hello(crate::api::DirectHello),
    Folder(crate::api::DirectFolder),
    File { size: u64 },
    Go, Done, Exists,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[allow(clippy::large_enum_variant)] // short-lived, never kept in lists
pub enum PeerReply {
    Ok, Err(PsError),
    Hello { rosters: Vec<Signed>, passes: Vec<Signed>, cancels: Vec<Signed>, facts: PcFacts, person: String, pc_name: String, version: String },
    Reserved { until: Time }, Missing(Vec<[u8; 32]>), Manifest(Vec<u8>), Status(JobState), Audit(Vec<crate::audit::Entry>),
    Time { now: Time },
    /// Address data as `Net::addr_of` gives it. Only a hint: the id is checked at the connection.
    Addrs(Vec<(PeerId, Vec<u8>)>),
    /// So many bytes of each file are here already.
    Have(Vec<u64>),
    /// Why the caller still waits, if others are the reason.
    Turn(Option<String>),
    Direct(DirectReply),
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Live { pub metrics: PcMetrics, pub offer: Offer, pub jobs: Vec<SharedJob> }
/// What the caller may start now on this sharer.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, ts_rs::TS)]
#[ts(export)]
pub struct Offer { pub sharing: bool, pub why_not: Option<String>, pub limit: Power, pub free: Power, pub internet: bool }
/// A job of anyone on a sharer. For jobs of others `name` is empty: work stays private.
/// `ram_used_mib` and `cpu_secs` (so far) are only given for the caller's own jobs.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, ts_rs::TS)]
#[ts(export)]
pub struct SharedJob { pub id: JobId, pub user: PeerId, pub person: String, pub name: String, pub kind: JobKind, pub power: Power, pub state: JobState, pub started: Option<Time>, pub ram_used_mib: Option<u64>, pub cpu_secs: Option<f32> }
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum StreamFrame {
    Out(Vec<u8>), Err(Vec<u8>), In(Vec<u8>), InEnd, Resize { cols: u16, rows: u16 }, State(JobState), Exit(i32),
    /// Attach only: this many output bytes are no longer kept. Add them to your output offset.
    Skipped(u64),
}

/// Pairing (ALPN_PAIR). SPAKE2 on the code, bound to both endpoint ids; then both sides show
/// three words from the shared key and the owner approves. 10 minutes, 5 tries, one use.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum PairMsg { Start { spake: Vec<u8>, /** true = secret of a link, false = 6 digits */ link: bool }, Reply { spake: Vec<u8>, confirm: [u8; 32] }, Confirm { confirm: [u8; 32], person: String, pc_name: String }, Wait, Approved { roster: Option<Signed>, pass: Option<Signed>, sharer_addr: Option<Vec<u8>> }, Refused { reason: String }, Wrong { tries_left: u8 } }

#[cfg(test)]
#[path = "peer_tests.rs"]
mod tests;
