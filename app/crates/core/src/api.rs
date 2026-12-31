//! Local API: the window and the command line talk to the background program over the named
//! pipe `\\.\pipe\corevoy-<instance>` (current Windows user only, no remote clients).
//! One JSON object per line. Client: `{"id":1,"method":"...","params":{...}}`.
//! Server: `{"id":1,"ok":<value>}` or `{"id":1,"err":{"code":..,"detail":..}}`, and after
//! Subscribe also `{"event":"state"|"metrics"|"output"|"notice","data":...}`.
use crate::{audit, peer::*, trust::*, types::*};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

#[derive(Clone, Debug, Serialize, Deserialize, TS)]
#[serde(tag = "method", content = "params", rename_all = "snake_case")]
#[ts(export)]
pub enum Request {
    /// -> StateView, then events until the pipe closes.
    Subscribe, GetState,
    SetProfile { person: String, pc_name: String },
    SetRoles { borrow: bool, lend: bool },
    SetPolicy { policy: SharePolicy },
    /// finish = true: running jobs may end first.
    Pause { finish: bool, until: Option<Time> }, Resume,
    SetSettings { settings: Settings },
    /// Setup. -> SetupCheck / progress comes in StateView.setup.
    CheckPc, InstallSpace, RemoveSpace,
    /// InstallSpace on this disk ("D:"). Counts only while there is no space yet: it is never moved later.
    InstallSpaceOn { disk: String },
    // groups
    CreateGroup { name: String, personal: bool }, // -> GroupCreated
    /// -> InviteView. 6 digits work in the same network; `link` works everywhere.
    Invite { group: GroupId }, CancelInvite,
    Join { code_or_link: String }, // -> PairView
    ApprovePair { pair: String, yes: bool },
    RemoveMember { group: GroupId, peer: PeerId }, RestoreMember { group: GroupId, peer: PeerId },
    SetOwner { group: GroupId, peer: PeerId, owner: bool },
    LeaveGroup { group: GroupId }, UseRecovery { group: GroupId, code: String },
    CreatePass { group: GroupId, sharer: PeerId, limit: Power, expires: Time }, // -> InviteView
    CancelPass { pass: PassId },
    // projects
    AddProject { path: String }, RemoveProject { project: ProjectId },
    SetProject { project: ProjectId, tool: AiTool, test_command: String, copy_env: bool },
    DeleteCopy { project: ProjectId, sharer: PeerId },
    /// The person at this PC knows that the owner of that PC can read what goes there. Before this, no files and no AI sign-in go to it.
    AgreePc { peer: PeerId, yes: bool },
    ListChanges { job: JobId }, // -> Vec<FileChange>
    ListConflicts, // -> Vec<Conflict>
    ResolveConflict { conflict: String, choice: Choice },
    ListVersions { project: ProjectId }, // -> Vec<FileVersion>
    RestoreVersion { version: String },
    /// Files marked for review (programs, hooks): write them, or leave them out.
    ReviewFile { job: JobId, path: String, accept: bool },
    /// One answer for many files, at most 1,000 for each call. -> ReviewDone
    ReviewFiles { job: JobId, paths: Vec<String>, accept: bool },
    // jobs
    /// sharer None = best PC. -> JobId
    StartJob { name: String, kind: JobKind, project: Option<ProjectId>, argv: Vec<String>, need: Option<Power>, sharer: Option<PeerId>, interactive: bool, tool: Option<AiTool>, ports: Vec<u16>, frames: Option<Frames>,
        /// Folder inside the project where the command starts, with `/`. None = the project's root.
        #[serde(default)] #[ts(optional)] cwd: Option<String>,
        /// Some(true): the job belongs to this pipe connection. If it closes before the job ended, stop the job.
        #[serde(default)] #[ts(optional)] with_client: Option<bool> },
    StopJob { job: JobId }, RerunJob { job: JobId },
    /// Opens the last conversation of an ended AI agent again, on the PC where it was. -> JobId
    ContinueJob { job: JobId },
    /// Text so far -> String (last 64 KiB). Live output arrives as `output` events.
    JobOutput { job: JobId }, JobInput { job: JobId, data: String }, ResizeJob { job: JobId, cols: u16, rows: u16 },
    // log
    ListAudit { kind: Option<audit::Kind>, before: Option<u64>, limit: u32 }, // -> Vec<audit::Entry>
    CheckAudit, // -> AuditCheck
    MakeReport, // -> String, cleaned
    // disk
    DiskUse, CleanDisk, // -> DiskView
    // open Claude session
    ClaudeHook { enable: bool, project: Option<ProjectId> },
    /// May coding agents use Corevoy? Cheap: open agents ask every few seconds. -> bool
    AgentsOn,
    // direct use: this PC and one other PC of the same person, without a space and without limits
    /// That PC may use all of this one. One PC at a time; `agents` = AI agents there may do it too.
    DirectOn { peer: PeerId, agents: bool }, DirectOff,
    /// May this PC use that one directly? -> DirectHello
    DirectHello { peer: PeerId, #[serde(default)] agent: bool },
    /// Opens a terminal, or runs one command, on that PC. Ends with this connection. -> JobId, good for JobOutput, JobInput and ResizeJob
    DirectRun { peer: PeerId, #[serde(default)] command: Option<String>, #[serde(default)] folder: Option<String>, cols: u16, rows: u16, #[serde(default)] agent: bool },
    /// Empty path = the disks. -> DirectFolder
    DirectList { peer: PeerId, path: Option<String>, #[serde(default)] agent: bool },
    /// `to` = folder here, None = Downloads. Never replaces a file. -> String, the path of the new file
    DirectGet { peer: PeerId, path: String, #[serde(default)] to: Option<String>, #[serde(default)] agent: bool },
    /// -> bool. false: a file with this name is there and `replace` was not set. Nothing was changed.
    DirectPut { peer: PeerId, path: String, folder: String, #[serde(default)] replace: bool, #[serde(default)] agent: bool },
    /// Ends one direct use, on either of the two PCs.
    DirectStop { id: JobId },
}
/// What the other PC says when it may be used directly.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct DirectHello { /** The account that commands run as. */ pub user: String, pub home: String, pub windows: bool, /** AI agents may use it too. */ pub agents: bool }
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct DirectFolder { /** Empty: the disks. */ pub path: String, /** One step up. None at the top. */ pub up: Option<String>, pub items: Vec<DirectItem>, /** Not all fit. */ pub more: bool }
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct DirectItem { pub name: String, /** The whole path. */ pub path: String, pub folder: bool, pub size: u64, pub changed: Option<Time> }
/// Direct use of this PC and by this PC.
#[derive(Clone, Debug, Default, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct DirectView { /** The PC that may use all of this one. */ pub allowed: Option<DirectAllowed>, /** Open ones, and what ended in the last minutes. */ pub uses: Vec<DirectUse> }
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct DirectAllowed { pub peer: PeerId, pub agents: bool, pub since: Time }
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum DirectKind { Terminal, Command, /** A file goes from the used PC to the other one. */ Get, /** A file comes to the used PC. */ Put }
#[derive(Clone, Debug, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct DirectUse {
    pub id: JobId, /** The other PC. */ pub peer: PeerId, /** true: the other PC uses this one. */ pub here: bool, pub kind: DirectKind,
    /** The command or the file. */ pub text: String, pub agent: bool, pub since: Time, pub ended: Option<Time>,
    /** Exit code of a command, if it ended by itself. */ pub code: Option<i32>, /** Why it ended early. */ pub why: Option<String>,
    /** Of a file, 0 to 100. */ pub percent: Option<u8>,
}
#[derive(Clone, Debug, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Frames { pub first: u32, pub last: u32 }
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Settings { pub start_with_windows: bool, pub notices: bool, pub auto_update: bool, pub theme: Theme, pub audit_days: u32, pub relay: Relay, /** Coding agents on this PC (Claude Code, Codex, Cursor, …) may find and use Corevoy. */ #[serde(default = "yes")] pub agents: bool }
impl Default for Settings { fn default() -> Self { Self { start_with_windows: false, notices: true, auto_update: true, theme: Theme::System, audit_days: 90, relay: Relay::Off, agents: true } } }
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum Theme { System, Dark, Light }
/// Off: only direct connections (same network, VPN). A relay is used only if the user turns it on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case", tag = "kind", content = "url")]
#[ts(export)]
pub enum Relay { Off, Public, Custom(String) }

#[derive(Clone, Debug, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct StateView {
    pub me: PeerId, pub person: String, pub pc_name: String, pub version: String,
    pub borrow: bool, pub lend: bool, pub paused_until: Option<Time>, pub paused: bool,
    pub setup: SetupView, pub settings: Settings, pub policy: SharePolicy,
    pub groups: Vec<GroupView>, pub passes: Vec<PassView>, pub invite: Option<InviteView>, pub pairs: Vec<PairView>,
    pub pcs: Vec<PcView>, pub jobs: Vec<JobView>, pub projects: Vec<ProjectView>,
    pub conflicts: u32, pub alerts: Vec<Alert>, pub plan: PlanView, pub claude: ClaudeView,
    /// The coding agents found on this PC.
    #[serde(default)] pub agents: Vec<AgentView>,
    /// Work between this PC and others in this week.
    #[serde(default)] pub week: Vec<WeekUse>,
    #[serde(default)] pub direct: DirectView,
}
/// Counted by this PC when a job ends. A stopped job adds only its processor time.
#[derive(Clone, Debug, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct WeekUse { pub peer: PeerId, pub name: String, /** This PC gave the power. */ pub gave: bool, pub done: u32, pub failed: u32, /** CPU seconds per day, Monday first. */ pub cpu_secs: [u32; 7] }
#[derive(Clone, Debug, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct GroupView { pub id: GroupId, pub name: String, pub personal: bool, pub i_am_owner: bool, pub members: Vec<Member>, pub valid_until: Time }
#[derive(Clone, Debug, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct GroupCreated { pub id: GroupId, /** Shown once, never stored. */ pub recovery_code: String }
#[derive(Clone, Debug, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct PassView { pub pass: Pass, pub giver: String, pub sharer_name: String, pub cancelled: bool, pub used: Power }
#[derive(Clone, Debug, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct InviteView { pub code: String, pub link: String, /** Of the code. */ pub expires: Time, #[serde(default)] pub link_expires: Time, /** The link works from other networks too. */ #[serde(default)] pub everywhere: bool, pub for_pass: bool }
#[derive(Clone, Debug, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct PairView { pub id: String, pub words: [String; 3], pub person: String, pub pc_name: String, /** I must decide. */ pub mine_to_approve: bool, pub state: PairState }
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum PairState { Connecting, Compare, Approved, Refused(String) }
#[derive(Clone, Debug, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct PcView {
    pub peer: PeerId, pub name: String, pub person: String, pub mine: bool, pub online: bool, pub last_seen: Option<Time>, pub facts: PcFacts, pub offer: Offer, pub jobs: Vec<SharedJob>,
    /** How it is connected now. */ #[serde(default)] pub link: Option<LinkView>,
    /** Why it cannot be reached. */ #[serde(default)] pub why_off: Option<WhyOff>,
    /** Files and AI sign-ins may go there: it is my own, or I agreed. */ #[serde(default)] pub agreed: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct LinkView { /** Through a server in the middle, which cannot read anything. */ pub relay: bool, /** In the same network. */ pub near: bool, pub delay_ms: u32, /** Measured at the last copy. */ pub mbit: Option<f32> }
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum WhyOff {
    /// Not in this network, and "Over the internet" is off here.
    OnlyHere,
    /// "Over the internet" is on, but no server on the internet answers this PC.
    NoInternet,
    /// It never said that it can be reached over the internet.
    OffThere,
    /// Everything is fine here: that PC is off, or has no internet.
    Gone,
}
#[derive(Clone, Debug, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct JobView {
    pub spec: JobSpec, /** Who uses the power. */ pub user: PeerId, pub user_name: String,
    /** Who gives it; None while waiting. */ pub sharer: Option<PeerId>, pub sharer_name: Option<String>,
    pub state: JobState, pub created: Time, pub started: Option<Time>, pub ended: Option<Time>,
    pub ram_used_mib: Option<u64>, pub sent_mb: f32, pub changed_files: u32, pub review_files: u32, pub local_ports: Vec<(u16, u16)>,
    pub parts: Option<(u32, u32)>, // render: frames done, all
    /// Our daemon has sent the start request to a sharer, so something may have run there or files
    /// may have come back. Never goes back to false. Data without this field counts as true.
    #[serde(default = "yes")] pub start_sent: bool,
    /** While files are copied. None = not known yet. */ #[serde(default)] pub secs_left: Option<u32>,
    /** Processor time so far, all parts together. */ #[serde(default)] pub cpu_secs: u32,
}
fn yes() -> bool { true }
#[derive(Clone, Debug, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ProjectView { pub id: ProjectId, pub name: String, pub path: String, pub tool: AiTool, pub test_command: String, pub copy_env: bool, pub has_env: bool, pub size_mb: f32, pub files: u32, pub copies: Vec<(PeerId, f32)>, /** CPU seconds per day, Monday first, this week. */ pub week_cpu_secs: [u32; 7], pub last_run: Option<Time>, pub conflicts: u32 }
#[derive(Clone, Debug, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct FileChange { pub path: String, pub kind: ChangeKind, pub needs_review: bool, pub added: Option<u32>, pub removed: Option<u32> }
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ChangeKind { Added, Changed, Deleted, Merged, Conflict }
#[derive(Clone, Debug, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Conflict { pub id: String, pub job: JobId, pub project: ProjectId, pub path: String, /** None = binary or deleted. */ pub mine: Option<String>, pub theirs: Option<String>, pub at: Time }
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum Choice { Mine, Theirs, Both }
#[derive(Clone, Debug, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct FileVersion { pub id: String, pub path: String, pub at: Time, pub size: u64, pub job: Option<JobId> }
#[derive(Clone, Debug, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case", tag = "state")]
#[ts(export)]
pub enum SetupView { Unknown, Missing { wsl: bool, virtualization: bool, disk_ok: bool }, Installing { step: String, pct: u8 }, Ready { space_version: String }, NeedsRestart, Failed { message: String }, /** The disk with the space is not connected. Nothing is lost. */ DiskAway { disk: String } }
#[derive(Clone, Debug, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SetupCheck { pub windows_ok: bool, pub wsl: bool, pub virtualization: bool, pub disk_free_mb: u64, pub ready: bool, /** Built-in disks that can hold the space, most room first. Empty: no choice on this system. */ #[serde(default)] pub disks: Vec<DiskChoice> }
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct DiskChoice { /** "D:" */ pub letter: String, pub name: String, pub total_mb: u64, pub free_mb: u64, /** The app itself is on this disk. */ pub here: bool }
#[derive(Clone, Debug, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case", tag = "kind")]
#[ts(export)]
pub enum Alert {
    JoinRequest { pair: String, name: String }, Conflict { count: u32 }, PcOff { peer: PeerId, name: String, jobs: u32 }, Reconnecting { peer: PeerId, name: String },
    DiskLow { free_mb: u64 }, Hot { cpu_c: f32 }, Nonstop { peer: PeerId, name: String, hours: f32 }, RestartPlanned { at: Option<Time> }, OnBattery, OwnerBusy,
    LeaseOld { group: GroupId }, WslStopped, ReviewFiles { job: JobId, count: u32 }, LogChanged,
    /** The clocks of two PCs differ. `secs` > 0: the other one is ahead. */ ClockWrong { peer: PeerId, name: String, secs: i32 },
}
#[derive(Clone, Debug, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct PlanView { pub kind: String, pub trial_ends: Option<Time>, pub team_allowed: bool }
#[derive(Clone, Debug, Default, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ClaudeView { /** Claude Code settings folder exists. */ pub installed: bool, pub hook_on: bool, pub asked: bool, pub open_sessions: u32 }
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AgentView { pub name: String, /** It finds Corevoy. */ pub added: bool, /** Why Corevoy could not add itself. */ pub problem: Option<String> }
/// Answer to ReviewFiles. The files in `failed` were not changed and still wait.
#[derive(Clone, Debug, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ReviewDone { pub done: u32, pub failed: Vec<ReviewFailed> }
#[derive(Clone, Debug, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ReviewFailed { pub path: String, pub error: PsError }
#[derive(Clone, Debug, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AuditCheck { pub ok: bool, pub entries: u64, pub first_bad: Option<u64> }
#[derive(Clone, Debug, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct DiskView { pub total_mb: u64, pub free_mb: u64, pub space_file_mb: u64, pub people: Vec<(PeerId, String, f32)>, pub cleanable_mb: u64 }
#[derive(Clone, Debug, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Notice { pub text: String, pub good: bool, pub at: Time }
#[derive(Clone, Debug, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct OutputEvent { pub job: JobId, pub data: String, /** true = error output (stderr). */ #[serde(default)] pub err: bool }
#[derive(Clone, Debug, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct MetricsEvent { pub pcs: Vec<(PeerId, PcMetrics)> }

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn start_sent_missing_counts_as_true() {
        let spec = JobSpec { id: JobId("1".into()), name: String::new(), kind: JobKind::Render, need: Power { threads: 1, ram_mib: 1, vram_mib: 0, disk_mib: 0 }, argv: vec![], env: vec![], cwd: String::new(), project: None, interactive: false, tool: None, ports: vec![] };
        let j = JobView { spec, user: PeerId("a".into()), user_name: String::new(), sharer: None, sharer_name: None, state: JobState::Running, created: 1, started: None, ended: None, ram_used_mib: None, sent_mb: 0.0, changed_files: 0, review_files: 0, local_ports: vec![], parts: None, start_sent: false, secs_left: None, cpu_secs: 0 };
        let mut v = serde_json::to_value(&j).unwrap();
        assert!(!serde_json::from_value::<JobView>(v.clone()).unwrap().start_sent);
        assert!(v.as_object_mut().unwrap().remove("start_sent").is_some());
        assert!(serde_json::from_value::<JobView>(v).unwrap().start_sent);
    }
}
