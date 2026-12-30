//! Basic types. Units are in the field names: `_mib`, `_mb` (10^6 bytes), `_pct`, `_mhz`, `_c`, `_ms`.
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// Public key of a PC (ed25519, 32 bytes, lower-case hex). The same key iroh uses.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct PeerId(pub String);
/// 128-bit random id, lower-case hex. One job has the same id on both PCs.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct JobId(pub String);
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct GroupId(pub String);
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct PassId(pub String);
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ProjectId(pub String);
/// Unix time in seconds.
pub type Time = u64;

/// An amount of power: a need, a limit or a use.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Power { pub threads: u32, pub ram_mib: u64, pub vram_mib: u64, pub disk_mib: u64 }

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum JobKind { Agent, Tests, Command, Render, Model }
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum AiTool { Claude, Codex }
impl AiTool {
    /// Opens the tool, or its last conversation in this folder.
    pub fn argv(self, last: bool) -> Vec<String> {
        let v: &[&str] = match (self, last) {
            (Self::Claude, false) => &["claude"],
            (Self::Claude, true) => &["claude", "--continue"],
            (Self::Codex, false) => &["codex"],
            (Self::Codex, true) => &["codex", "resume", "--last"],
        };
        v.iter().map(|s| (*s).to_string()).collect()
    }
}

/// Fixed facts of a PC. `None` = this PC cannot report it: show "not available", never a guess.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct PcFacts {
    pub cpu_name: String, pub cores: u32, pub threads: u32, pub cpu_max_mhz: Option<u32>,
    pub ram_mib: u64, pub ram_mts: Option<u32>,
    pub gpu_name: Option<String>, pub vram_mib: Option<u64>,
    pub disk_total_mb: u64, pub disk_kind: Option<String>,
    pub net_kind: Option<String>, pub net_link_mbit: Option<u32>, pub is_laptop: bool,
}
/// Live numbers, once a second.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct PcMetrics {
    pub at: Time,
    pub cpu_pct: f32, pub cpu_shared_pct: f32, pub cpu_mhz: Option<u32>, pub cpu_c: Option<f32>,
    pub ram_used_mib: u64, pub ram_shared_mib: u64,
    pub gpu_pct: Option<f32>, pub vram_used_mib: Option<u64>, pub gpu_c: Option<f32>,
    pub disk_free_mb: u64, pub disk_read_mbs: f32, pub disk_write_mbs: f32,
    pub net_down_mbit: f32, pub net_up_mbit: f32, pub delay_ms: Option<u32>,
    pub power_w: Option<f32>, pub battery_pct: Option<u8>, pub on_battery: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ShareMode { Automatic, Fixed }
/// What the owner allows. The owner's work always comes first.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SharePolicy {
    pub enabled: bool, pub mode: ShareMode,
    pub max: Power, pub gpu_pct: u8,
    /// Never lent, in RAM.
    pub reserve_ram_mib: u64,
    pub internet: bool, pub stay_awake: bool, pub only_plugged_in: bool,
    /// 24 entries, local hours in which others may use this PC.
    pub hours: Vec<bool>,
    /// New jobs wait below this free disk space.
    pub min_disk_free_mb: u64,
    /// Weight per person, 1..=10, default 5.
    pub weights: Vec<(PeerId, u8)>,
    /// People without internet inside their space.
    pub no_internet: Vec<PeerId>,
}
impl Default for SharePolicy {
    fn default() -> Self {
        Self { enabled: false, mode: ShareMode::Automatic,
            max: Power { threads: 4, ram_mib: 4096, vram_mib: 0, disk_mib: 20_480 }, gpu_pct: 0,
            reserve_ram_mib: 4096, internet: true, stay_awake: true, only_plugged_in: true,
            hours: vec![true; 24], min_disk_free_mb: 15_000, weights: vec![], no_internet: vec![] }
    }
}

/// JSON (window, CLI) uses the tag `state`; binary formats (postcard between PCs) cannot read
/// tagged enums, so they use the plain form. See `job_state_serde`.
#[derive(Clone, Debug, PartialEq, Eq, TS)]
#[ts(export, tag = "state", rename_all = "snake_case")]
pub enum JobState {
    Waiting { reason: String }, Copying { sent_mb: u64, total_mb: u64 }, Running, Returning,
    Done { exit_code: i32 }, Failed { exit_code: Option<i32>, message: String }, Stopped { message: String },
}
mod job_state_serde {
    use super::*;
    #[derive(Serialize, Deserialize)]
    #[serde(remote = "JobState", rename_all = "snake_case", tag = "state")]
    enum Tagged {
        Waiting { reason: String }, Copying { sent_mb: u64, total_mb: u64 }, Running, Returning,
        Done { exit_code: i32 }, Failed { exit_code: Option<i32>, message: String }, Stopped { message: String },
    }
    #[derive(Serialize, Deserialize)]
    #[serde(remote = "JobState")]
    enum Plain {
        Waiting { reason: String }, Copying { sent_mb: u64, total_mb: u64 }, Running, Returning,
        Done { exit_code: i32 }, Failed { exit_code: Option<i32>, message: String }, Stopped { message: String },
    }
    impl Serialize for JobState {
        fn serialize<S: serde::Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
            if s.is_human_readable() { Tagged::serialize(self, s) } else { Plain::serialize(self, s) }
        }
    }
    impl<'de> Deserialize<'de> for JobState {
        fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
            if d.is_human_readable() { Tagged::deserialize(d) } else { Plain::deserialize(d) }
        }
    }
}
impl JobState { pub fn ended(&self) -> bool { matches!(self, Self::Done { .. } | Self::Failed { .. } | Self::Stopped { .. }) } }

/// What to run. `argv` is never joined into a shell line by us.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct JobSpec {
    pub id: JobId, pub name: String, pub kind: JobKind, pub need: Power,
    pub argv: Vec<String>, pub env: Vec<(String, String)>,
    /// Path inside the project, "" for its root. Checked with the path rules.
    pub cwd: String,
    pub project: Option<ProjectId>, pub interactive: bool, pub tool: Option<AiTool>,
    /// Ports inside the space that the user's PC may open as localhost.
    pub ports: Vec<u16>,
}

/// JSON: `{"code":..,"detail":..}`; postcard: the plain form, as with `JobState`.
#[derive(Debug, Clone, thiserror::Error, PartialEq, TS)]
#[ts(export, rename_all = "snake_case", tag = "code", content = "detail")]
pub enum PsError {
    #[error("not allowed: {0}")] NotAllowed(String),
    #[error("no room: {0}")] NoRoom(String),
    #[error("not reachable: {0}")] NotReachable(String),
    #[error("not found: {0}")] NotFound(String),
    #[error("bad input: {0}")] BadInput(String),
    #[error("wrong code, {tries_left} tries left")] WrongCode { tries_left: u8 },
    #[error("expired: {0}")] Expired(String),
    #[error("not ready: {0}")] NotReady(String),
    #[error("internal: {0}")] Internal(String),
}
impl PsError {
    /// Only the sentence, without the kind of error in front: for places where the window shows it alone.
    pub fn sentence(&self) -> String {
        match self {
            Self::NotAllowed(m) | Self::NoRoom(m) | Self::NotReachable(m) | Self::NotFound(m) | Self::BadInput(m) | Self::Expired(m) | Self::NotReady(m) | Self::Internal(m) => m.clone(),
            Self::WrongCode { .. } => self.to_string(),
        }
    }
}
/// How the error of a space that does not start begins. The other PC tells by it that this is a
/// fault, and not a lack of room that goes away.
pub const SPACE_FAULT: &str = "The space could not be started";
pub type Result<T> = std::result::Result<T, PsError>;
mod ps_error_serde {
    use super::*;
    macro_rules! mirror { ($name:ident $(, #[$m:meta])*) => {
        #[derive(Serialize, Deserialize)]
        #[serde(remote = "PsError")]
        $(#[$m])*
        enum $name {
            NotAllowed(String), NoRoom(String), NotReachable(String), NotFound(String), BadInput(String),
            WrongCode { tries_left: u8 }, Expired(String), NotReady(String), Internal(String),
        }
    } }
    mirror!(Tagged, #[serde(rename_all = "snake_case", tag = "code", content = "detail")]);
    mirror!(Plain);
    impl Serialize for PsError {
        fn serialize<S: serde::Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
            if s.is_human_readable() { Tagged::serialize(self, s) } else { Plain::serialize(self, s) }
        }
    }
    impl<'de> Deserialize<'de> for PsError {
        fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
            if d.is_human_readable() { Tagged::deserialize(d) } else { Plain::deserialize(d) }
        }
    }
}
