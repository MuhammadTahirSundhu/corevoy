//! Everything sent between PCs must survive postcard, which cannot read tagged enums.
use super::*;
use crate::audit::{Entry, Kind};
fn same<T: Serialize + serde::de::DeserializeOwned + std::fmt::Debug>(v: &T) {
    let b = postcard::to_stdvec(v).unwrap();
    let back: T = postcard::from_bytes(&b).unwrap_or_else(|e| panic!("{v:?}: {e}"));
    assert_eq!(format!("{v:?}"), format!("{back:?}"));
}
fn states() -> Vec<JobState> {
    vec![JobState::Waiting { reason: "r".into() }, JobState::Copying { sent_mb: 1, total_mb: 2 }, JobState::Running, JobState::Returning,
        JobState::Done { exit_code: -1 }, JobState::Failed { exit_code: Some(3), message: "m".into() }, JobState::Failed { exit_code: None, message: String::new() }, JobState::Stopped { message: "s".into() }]
}
fn errors() -> Vec<PsError> {
    use PsError::*;
    vec![NotAllowed("a".into()), NoRoom("b".into()), NotReachable("c".into()), NotFound("d".into()), BadInput("e".into()), WrongCode { tries_left: 3 }, Expired("f".into()), NotReady("g".into()), Internal("h".into())]
}
#[test]
fn json_shape_stays() {
    for s in states() { assert_eq!(serde_json::from_str::<JobState>(&serde_json::to_string(&s).unwrap()).unwrap(), s); }
    for e in errors() { assert_eq!(serde_json::from_str::<PsError>(&serde_json::to_string(&e).unwrap()).unwrap(), e); }
    assert_eq!(serde_json::to_string(&JobState::Running).unwrap(), r#"{"state":"running"}"#);
    assert_eq!(serde_json::to_string(&JobState::Copying { sent_mb: 1, total_mb: 2 }).unwrap(), r#"{"state":"copying","sent_mb":1,"total_mb":2}"#);
    assert_eq!(serde_json::to_string(&PsError::WrongCode { tries_left: 3 }).unwrap(), r#"{"code":"wrong_code","detail":{"tries_left":3}}"#);
}
#[test]
fn every_message_on_the_wire() {
    let (job, project, group, peer) = (JobId("j".into()), ProjectId("p".into()), GroupId("g".into()), PeerId("aa".into()));
    let signed = Signed { signer: peer.clone(), bytes: vec![1, 2, 255], sig: vec![0; 64] };
    let facts = PcFacts { cpu_name: "C".into(), ram_mts: Some(3200), vram_mib: Some(1), ..Default::default() };
    let spec = JobSpec { id: job.clone(), name: "n".into(), kind: JobKind::Render, need: Power { threads: 1, ram_mib: u64::MAX, vram_mib: 0, disk_mib: 3 }, argv: vec!["a b".into()], env: vec![("K".into(), "V".into())],
        cwd: String::new(), project: Some(project.clone()), interactive: true, tool: Some(AiTool::Codex), ports: vec![3000] };
    let l = || vec![signed.clone()];
    for r in [
        PeerRequest::Hello { rosters: l(), passes: l(), cancels: l(), facts: facts.clone(), person: "P".into(), pc_name: "N".into(), version: "1".into() },
        PeerRequest::Watch, PeerRequest::Reserve { spec }, PeerRequest::Release { job: job.clone() },
        PeerRequest::Missing { job: job.clone(), hashes: vec![[7; 32]] }, PeerRequest::PutBlobs { job: job.clone(), hashes: vec![[7; 32]] }, PeerRequest::GetBlobs { job: job.clone(), hashes: vec![] },
        PeerRequest::PlaceProject { job: job.clone(), manifest: vec![1] }, PeerRequest::Start { job: job.clone() }, PeerRequest::Attach { job: job.clone(), from: 9 }, PeerRequest::Stop { job: job.clone() },
        PeerRequest::ResultManifest { job: job.clone() }, PeerRequest::JobStatus { job: job.clone() }, PeerRequest::Tunnel { job: job.clone(), port: 80 },
        PeerRequest::Forget { project: None }, PeerRequest::Forget { project: Some(project) }, PeerRequest::AuditSince { seq: 1 }, PeerRequest::Leave { group }, PeerRequest::Time, PeerRequest::Addrs,
        PeerRequest::PutParts { job: job.clone(), files: vec![([7; 32], u64::MAX)] }, PeerRequest::GetParts { job: job.clone(), files: vec![] },
    ] { same(&r); }
    let entry = Entry { seq: 1, at: 2, kind: Kind::Problem, who: "w".into(), who_peer: None, pc: peer.clone(), what: "x".into(), detail: "y".into(), ok: false, job: Some(job.clone()), cpu_pct: 1, ram_pct: 2, app_version: "v".into(), prev: "p".into(), hash: "h".into() };
    for r in [PeerReply::Ok, PeerReply::Hello { rosters: l(), passes: l(), cancels: l(), facts, person: "P".into(), pc_name: "N".into(), version: "1".into() },
        PeerReply::Reserved { until: 5 }, PeerReply::Missing(vec![[1; 32]]), PeerReply::Manifest(vec![1]), PeerReply::Audit(vec![entry]), PeerReply::Time { now: 5 }, PeerReply::Addrs(vec![(peer.clone(), vec![1])]), PeerReply::Have(vec![0, u64::MAX])] { same(&r); }
    for e in errors() { same(&PeerReply::Err(e)); }
    for s in states() {
        same(&PeerReply::Status(s.clone()));
        same(&StreamFrame::State(s.clone()));
        let j = SharedJob { id: job.clone(), user: peer.clone(), person: "P".into(), name: String::new(), kind: JobKind::Agent, power: Power::default(), state: s, started: None, ram_used_mib: Some(1), cpu_secs: Some(1.5) };
        same(&Live { metrics: PcMetrics { cpu_c: Some(50.5), battery_pct: Some(9), ..Default::default() }, offer: Offer { why_not: Some("w".into()), ..Default::default() }, jobs: vec![j] });
    }
    for f in [StreamFrame::Out(vec![0, 255]), StreamFrame::Err(vec![]), StreamFrame::In(vec![1]), StreamFrame::InEnd, StreamFrame::Resize { cols: 80, rows: 24 }, StreamFrame::Exit(-9), StreamFrame::Skipped(7)] { same(&f); }
    for m in [PairMsg::Start { spake: vec![1], link: true }, PairMsg::Reply { spake: vec![2], confirm: [3; 32] }, PairMsg::Confirm { confirm: [4; 32], person: "P".into(), pc_name: "N".into() }, PairMsg::Wait,
        PairMsg::Approved { roster: Some(signed), pass: None, sharer_addr: Some(vec![1]) }, PairMsg::Refused { reason: "r".into() }, PairMsg::Wrong { tries_left: 4 }] { same(&m); }
}
