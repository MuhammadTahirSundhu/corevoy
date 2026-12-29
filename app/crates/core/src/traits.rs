//! Seams between the parts, so each part can be tested alone with a fake.
use crate::{peer::*, types::*};
use async_trait::async_trait;
use tokio::sync::mpsc;

#[derive(Clone, Debug, PartialEq)]
pub struct SpaceLimits { pub power: Power, pub weight: u8, pub internet: bool }
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SpaceUse { pub cpu_secs: f64, pub ram_mib: u64, pub disk_mib: u64, pub tasks: u32 }
/// A running program in a space.
pub struct Proc { pub input: mpsc::Sender<StreamFrame>, pub output: mpsc::Receiver<StreamFrame> }

/// The closed boxes on a sharer. Real: ps-box (own Ubuntu in WSL). Fake: in ps-box, feature "fake".
/// One space per user PC. `job` keeps running when nobody is attached.
#[async_trait]
pub trait Spaces: Send + Sync {
    async fn ready(&self) -> Result<String>;
    async fn ensure(&self, user: &PeerId, limits: &SpaceLimits) -> Result<()>;
    /// Works while jobs run (Automatic mode calls it often).
    async fn set_limits(&self, user: &PeerId, limits: &SpaceLimits) -> Result<()>;
    /// The most all spaces together may use.
    async fn set_total(&self, total: &Power) -> Result<()>;
    async fn missing_blobs(&self, user: &PeerId, hashes: &[[u8; 32]]) -> Result<Vec<[u8; 32]>>;
    async fn put_blob(&self, user: &PeerId, hash: [u8; 32], data: Vec<u8>) -> Result<()>;
    async fn get_blob(&self, user: &PeerId, hash: [u8; 32]) -> Result<Vec<u8>>;
    /// manifest = postcard of ps_files::Manifest. Removes files that are not in it, except
    /// the folders ps_files skips (node_modules and so on), which stay as a cache.
    async fn place(&self, user: &PeerId, project: &ProjectId, manifest: &[u8]) -> Result<()>;
    async fn manifest(&self, user: &PeerId, project: &ProjectId) -> Result<Vec<u8>>;
    async fn start(&self, user: &PeerId, spec: &JobSpec) -> Result<()>;
    /// from = output offset in bytes; the last 8 MiB are kept.
    async fn attach(&self, user: &PeerId, job: &JobId, from: u64) -> Result<Proc>;
    async fn stop(&self, user: &PeerId, job: &JobId) -> Result<()>;
    async fn status(&self, user: &PeerId, job: &JobId) -> Result<JobState>;
    async fn tunnel(&self, user: &PeerId, job: &JobId, port: u16) -> Result<Proc>;
    async fn usage(&self) -> Result<Vec<(PeerId, SpaceUse)>>;
    /// All jobs that still run, also those we may have forgotten.
    async fn jobs(&self) -> Result<Vec<(PeerId, JobId)>>;
    /// Wipes AI sign-ins now.
    async fn wipe_secrets(&self, user: &PeerId) -> Result<()>;
    async fn forget(&self, user: &PeerId, project: Option<&ProjectId>) -> Result<()>;
    async fn clean(&self) -> Result<u64>;
}
