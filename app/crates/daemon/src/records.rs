//! Records this PC keeps. All `serde` types here are stored as JSON documents.
use ps_core::{api::*, peer::*, trust::*, types::*};
use serde::{Deserialize, Serialize};
use std::{path::PathBuf, sync::Arc};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

/// Settings and facts that belong to this PC.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Meta {
    pub person: String,
    pub pc_name: String,
    pub borrow: bool,
    pub lend: bool,
    pub paused: bool,
    /// Running jobs may end first.
    pub pause_finish: bool,
    pub paused_until: Option<Time>,
    pub settings: Settings,
    pub policy: SharePolicy,
    pub first_run: Time,
    /// The latest time ever seen, so turning the clock back does not make a permission last longer.
    pub clock_max: Time,
    /// Last entry that was removed because of its age: (seq, hash). The log starts after it.
    pub audit_base: Option<(u64, String)>,
    pub claude_asked: bool,
    /// PCs whose owner may read what goes there; the person at this PC said so, once for each.
    pub agreed: Vec<PeerId>,
    /// What went to and came from other PCs, by day. Only what this PC saw itself.
    pub uses: Vec<Use>,
    /// The one PC that may use all of this one, without a space.
    pub direct: Option<DirectGrant>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DirectGrant {
    pub peer: PeerId,
    /// AI agents there may do it too.
    pub agents: bool,
    pub since: Time,
}
/// The work of one day between this PC and one other.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Use {
    pub day: u64,
    pub peer: PeerId,
    /// Kept, so a PC that left still has a name.
    pub name: String,
    /// This PC gave the power.
    pub gave: bool,
    pub done: u32,
    pub failed: u32,
    pub secs: f32,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct PeerRec {
    pub addr: Vec<u8>,
    pub facts: PcFacts,
    pub person: String,
    pub pc_name: String,
    pub last_seen: Option<Time>,
    /// That PC's log about us changed after we had read it.
    pub log_differs: bool,
}
#[derive(Clone, Debug, Default)]
pub struct Peer {
    pub rec: PeerRec,
    pub online: bool,
    pub offer: Offer,
    pub jobs: Vec<SharedJob>,
    pub metrics: Option<PcMetrics>,
    /// Steady time, see `clock`.
    pub lost_since: Option<Time>,
    /// Its clock is this many seconds ahead of ours. Only set when that is too much.
    pub clock_diff: Option<i64>,
    /// A comparison of the clocks is on its way.
    pub comparing: bool,
    /// Jobs of ours that are being placed there and that its offer does not show yet.
    pub placing: Vec<(JobId, Power)>,
    /// Steady time.
    pub avoid_until: Time,
    /// What it was told about our waiting jobs, and when (steady time).
    pub told: Option<(Power, u32, Time)>,
    /// Its answer: why we still wait.
    pub turn: Option<String>,
    /// It answers, but does not let this PC in: why.
    pub refused: Option<String>,
    pub link: Option<ps_core::api::LinkView>,
    /// Mbit/s, measured while files were copied.
    pub mbit: Option<f32>,
    pub why_off: Option<ps_core::api::WhyOff>,
    pub version: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Project {
    pub id: ProjectId,
    pub name: String,
    pub path: PathBuf,
    pub tool: AiTool,
    pub test_command: String,
    pub copy_env: bool,
    pub has_env: bool,
    pub size_mb: f32,
    pub files: u32,
    pub copies: Vec<(PeerId, f32)>,
    pub last_run: Option<Time>,
    /// (day number since 1970, processor seconds)
    pub cpu_days: Vec<(u64, f32)>,
}

/// Where the work on one of my jobs stands. Written before and after each step, so a restart
/// can go on from here.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Phase {
    Waiting,
    /// Reserved, files on the way. After a restart: start over.
    Placing,
    /// Start was sent, or is about to be. After a restart: ask the sharer.
    Running,
    /// The program ended; files are on the way back.
    Returning,
    Ended,
}
/// A record of an older version does not tell: count it as started.
fn yes() -> bool {
    true
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Job {
    pub spec: JobSpec,
    pub created: Time,
    pub started: Option<Time>,
    pub ended: Option<Time>,
    pub want: Option<PeerId>,
    pub sharer: Option<PeerId>,
    pub state: JobState,
    pub phase: Phase,
    pub sent_mb: f32,
    pub changed: u32,
    pub parent: Option<JobId>,
    pub frames: Option<(u32, u32)>,
    pub tries: u8,
    pub stop: bool,
    /// How it ended, kept while the files come back.
    pub outcome: Option<JobState>,
    /// The sharer could not be reached any more; look again when it comes back.
    pub lost: bool,
    /// With `lost`: the PC was there, but the files could not come in here. `state` tells why.
    #[serde(default)]
    pub local: bool,
    pub with_client: bool,
    /// Saved before the start request goes to a sharer, never taken back. False: nothing of this
    /// job ran anywhere and no file came back, so a command line may run it here instead.
    #[serde(default = "yes")]
    pub start_sent: bool,
    pub cpu_secs: f32,
    /// Already added to the week of the project: a job can end twice, when its files come later.
    #[serde(default)]
    pub cpu_counted: f32,
    /// The user named no size: this is the usual one, and `spec.need` is what the chosen PC lends
    /// of it.
    #[serde(default)]
    pub usual: Option<Power>,
    #[serde(skip)]
    pub live: LiveJob,
}
/// Not stored.
#[derive(Clone, Debug, Default)]
pub struct LiveJob {
    /// Not worked on before this moment.
    pub not_before: Option<std::time::Instant>,
    /// A task works on this job now.
    pub busy: bool,
    pub stop: CancellationToken,
    pub input: Option<mpsc::Sender<StreamFrame>>,
    pub tail: String,
    pub ram_mib: Option<u64>,
    pub ports: Vec<(u16, u16)>,
    pub reconnecting: bool,
    pub client: Option<u64>,
    /// Why the last PC could not take the job, if that was not a lack of room.
    pub last_no: Option<String>,
    /// How often a space did not start for this job.
    pub faults: u8,
    /// Somebody waits at a command line, and a PC said no the first time at this moment.
    pub first_no: Option<std::time::Instant>,
    pub secs_left: Option<u32>,
}
impl Job {
    /// A render that is divided into parts; its parts do the work.
    pub fn is_parent(&self) -> bool {
        self.frames.is_some() && self.parent.is_none()
    }
}

/// A job of someone else on this PC.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Shared {
    pub spec: JobSpec,
    pub user: PeerId,
    pub giver: Option<PeerId>,
    /// The folder used for its project, see `State::free_slot`.
    pub slot: Option<ProjectId>,
    pub state: JobState,
    pub created: Time,
    pub started: Option<Time>,
    pub ended: Option<Time>,
    /// The program was started. Until then it is only a reservation.
    pub running: bool,
    /// The user has fetched the results.
    pub released: bool,
    pub cpu_secs: f32,
    #[serde(skip)]
    pub ram_mib: Option<u64>,
}

/// A person who has, or had, a space here.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SpaceRec {
    pub person: String,
    pub last_use: Time,
    pub removed: Option<Time>,
    pub secrets_wiped: bool,
    #[serde(skip)]
    /// Steady time.
    pub busy_since: Option<Time>,
}
/// A file that came back and waits for a yes or no.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Review {
    pub path: String,
    pub meta: Option<ps_files::FileMeta>,
}
/// A PC this one let in. If another owner changes the group at the same moment and wins, it is
/// added again. (Removals survive by themselves, see `TrustBook`.)
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Intent {
    pub group: GroupId,
    pub member: Member,
    pub until: Time,
}
/// What an approved person will get.
#[derive(Clone, Debug)]
pub enum InviteFor {
    Group(GroupId),
    Pass { group: GroupId, sharer: PeerId, limit: Power, expires: Time },
}
#[derive(Clone, Debug)]
pub struct PairRec {
    pub view: PairView,
    pub peer: Option<PeerId>,
    pub invite: Option<InviteFor>,
    /// Steady time.
    pub at: Time,
}

/// One program connected to the pipe.
pub struct Client {
    pub tx: mpsc::Sender<Arc<str>>,
    pub subscribed: bool,
    pub kill: CancellationToken,
}
impl Client {
    /// Never waits. A client that does not read is cut off instead of losing single messages.
    pub fn push(&self, msg: Arc<str>) {
        if self.tx.try_send(msg).is_err() {
            self.kill.cancel();
        }
    }
    pub fn slow(&self) -> bool {
        self.tx.capacity() <= self.tx.max_capacity() / 2
    }
}

/// What a peer request needs. Rule 14: lend off or paused refuses everything that uses power.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Need {
    /// Hello, Watch, status, release, stop, log, and files of a job that ended.
    Info,
    /// A new reservation.
    NewWork,
    /// Goes on with work that was accepted.
    Power,
}

/// Work outside the state thread that follows from a change.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    StopJob { user: PeerId, job: JobId },
    WipeSecrets(PeerId),
    /// Deletes the whole space. `State::forget_due` says why.
    Forget(PeerId),
    Disconnect(PeerId),
}
