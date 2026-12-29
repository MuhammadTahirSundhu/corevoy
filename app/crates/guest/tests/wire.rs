#![allow(clippy::unwrap_used)]
use ps_core::{peer::*, types::*};
#[test]
fn job_state_and_errors_survive_postcard() {
    for s in [JobState::Running, JobState::Done { exit_code: 3 }, JobState::Failed { exit_code: None, message: "x".into() }] {
        let f = postcard::to_stdvec(&StreamFrame::State(s.clone())).unwrap();
        match postcard::from_bytes(&f) { Ok(StreamFrame::State(b)) => assert_eq!(b, s), o => panic!("{o:?}") }
    }
    let e = PsError::WrongCode { tries_left: 2 };
    assert_eq!(postcard::from_bytes::<PsError>(&postcard::to_stdvec(&e).unwrap()).unwrap(), e);
}
#[test]
fn job_state_json_keeps_the_tag() {
    let s = JobState::Done { exit_code: 3 };
    let j = serde_json::to_string(&s).unwrap();
    assert_eq!(j, r#"{"state":"done","exit_code":3}"#);
    assert_eq!(serde_json::from_str::<JobState>(&j).unwrap(), s);
}
