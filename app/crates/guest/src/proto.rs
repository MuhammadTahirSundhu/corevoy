//! Messages between `ps-box` (Windows) and `ps-guest serve` (Linux).
use ps_core::{peer::StreamFrame, traits::*, types::*};
use serde::{Deserialize, Serialize};

/// Raise it when a message changes. The Windows side replaces an older helper.
pub const VERSION: u32 = 1;
/// Raise it when the Ubuntu itself must change (packages, base image, users).
pub const SETUP_VERSION: u32 = 3;
/// The oldest Ubuntu that still works. A newer one is made in the background, jobs go on meanwhile.
pub const OLDEST_SETUP: u32 = 2;
/// Linux PCs: where systemd listens for us.
pub const HOST_SOCKET: &str = "/run/corevoy-door.sock";
/// The largest list of files we take.
pub const MAX_MANIFEST: u64 = 64 << 20;
/// The largest single file, the same limit as in ps_files.
pub const MAX_BLOB: u64 = 2 << 30;
/// Hashes in one `Missing` request.
pub const MAX_HASHES: usize = 8192;

pub type Hash = [u8; 32];

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Limits { pub power: Power, pub weight: u8, pub internet: bool }
impl From<&SpaceLimits> for Limits { fn from(l: &SpaceLimits) -> Self { Self { power: l.power, weight: l.weight, internet: l.internet } } }

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Req {
    /// `block`: addresses of this Windows PC that no space may reach.
    Hello { block: Vec<std::net::IpAddr> },
    Ensure { user: PeerId, limits: Limits },
    SetLimits { user: PeerId, limits: Limits },
    SetTotal { total: Power },
    Missing { user: PeerId, hashes: Vec<Hash> },
    /// Then `len` bytes from the caller.
    PutBlob { user: PeerId, hash: Hash, len: u64 },
    GetBlob { user: PeerId, hash: Hash },
    /// Then `len` bytes: postcard of ps_files::Manifest.
    Place { user: PeerId, project: ProjectId, len: u64 },
    Manifest { user: PeerId, project: ProjectId },
    Start { user: PeerId, spec: JobSpec },
    Attach { user: PeerId, job: JobId, from: u64 },
    Stop { user: PeerId, job: JobId },
    Status { user: PeerId, job: JobId },
    Tunnel { user: PeerId, job: JobId, port: u16 },
    Usage,
    WipeSecrets { user: PeerId },
    Forget { user: PeerId, project: Option<ProjectId> },
    Clean,
    /// Only between our own programs: makes the folder a job starts in, inside the project.
    Folder { user: PeerId, project: ProjectId, cwd: String },
    /// All jobs that run. New messages go to the end: the numbers of the others must stay.
    Jobs,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Use { pub user: PeerId, pub cpu_secs: f64, pub ram_mib: u64, pub disk_mib: u64, pub tasks: u32 }
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Resp {
    Ok,
    /// `build` = blake3 of the running helper, `setup` = version of the prepared Ubuntu (0 = not ready).
    Hello { version: u32, build: String, setup: u32 },
    Missing(Vec<Hash>),
    /// So many bytes follow.
    Len(u64),
    Status(JobState), Usage(Vec<Use>), Freed(u64), Jobs(Vec<(PeerId, JobId)>),
}
/// One message inside a request's stream.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Msg { Reply(std::result::Result<Resp, PsError>), Bytes(Vec<u8>), Frame(StreamFrame), End }
