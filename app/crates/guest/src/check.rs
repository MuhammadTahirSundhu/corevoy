//! Checks for everything that comes in. Both sides use them; the Linux side never trusts the Windows side.
use ps_core::types::*;

/// Output and arguments are limited so one request can never take much memory.
pub const MAX_ARGS: usize = 1024;
pub const MAX_ARG_BYTES: usize = 128 * 1024 - 1;
pub const MAX_ARGS_TOTAL: usize = 512 * 1024;
pub const MAX_ENV: usize = 512;
pub const MAX_PORTS: usize = 64;

fn bad<T>(m: &str) -> Result<T> { Err(PsError::BadInput(m.into())) }

pub fn peer(p: &PeerId) -> Result<()> {
    if p.0.len() == 64 && p.0.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) { Ok(()) } else { bad("This is not a PC id.") }
}
fn id(s: &str, what: &str) -> Result<()> {
    if (8..=64).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit() || b.is_ascii_lowercase()) { Ok(()) } else { bad(what) }
}
pub fn job(j: &JobId) -> Result<()> { id(&j.0, "This is not a job id.") }
pub fn project(p: &ProjectId) -> Result<()> { id(&p.0, "This is not a project id.") }

/// Short name of a user PC inside our Ubuntu: 12 hex characters of blake3 of its key.
pub fn short(p: &PeerId) -> Result<String> {
    peer(p)?;
    let raw = hex::decode(&p.0).map_err(|_| PsError::BadInput("This is not a PC id.".into()))?;
    Ok(hex::encode(&blake3::hash(&raw).as_bytes()[..6]))
}

pub fn env_name(n: &str) -> bool {
    !n.is_empty() && n.len() <= 256 && !n.as_bytes()[0].is_ascii_digit() && n.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

pub fn spec(s: &JobSpec) -> Result<()> {
    job(&s.id)?;
    if let Some(p) = &s.project { project(p)?; }
    if s.argv.is_empty() || s.argv[0].is_empty() { return bad("There is no command to run."); }
    if s.argv.len() > MAX_ARGS || s.env.len() > MAX_ENV || s.ports.len() > MAX_PORTS || s.name.len() > 1024 { return bad("The command is too long."); }
    let mut total = 0usize;
    for a in &s.argv {
        if a.contains('\0') { return bad("The command contains a character that is not allowed."); }
        if a.len() > MAX_ARG_BYTES { return bad("The command is too long."); }
        total += a.len();
    }
    for (k, v) in &s.env {
        if !env_name(k) || v.contains('\0') { return bad("An environment variable has a name or value that is not allowed."); }
        if v.len() > MAX_ARG_BYTES - 300 { return bad("An environment variable is too long."); }
        total += k.len() + v.len();
    }
    if total > MAX_ARGS_TOTAL { return bad("The command is too long."); }
    if s.ports.contains(&0) { return bad("Port 0 cannot be opened."); }
    if !s.cwd.is_empty() {
        if s.project.is_none() { return bad("A folder needs a project."); }
        ps_files::path::check(&s.cwd)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    fn ok() -> JobSpec {
        JobSpec { id: JobId("0".repeat(32)), name: "t".into(), kind: JobKind::Command, need: Power::default(), argv: vec!["ls".into()], env: vec![],
            cwd: String::new(), project: None, interactive: false, tool: None, ports: vec![] }
    }
    #[test]
    fn specs() {
        assert!(spec(&ok()).is_ok());
        let breaks: Vec<fn(&mut JobSpec)> = vec![
            |s| s.argv.clear(), |s| s.argv = vec!["a\0b".into()], |s| s.env = vec![("A=B".into(), "x".into())], |s| s.env = vec![("1A".into(), "x".into())],
            |s| s.id = JobId("../../../etc".into()), |s| s.id = JobId("a.service".into()), |s| s.project = Some(ProjectId("..".into())),
            |s| s.cwd = "x".into(), |s| { s.project = Some(ProjectId("a".repeat(32))); s.cwd = "../x".into() },
            |s| { s.project = Some(ProjectId("a".repeat(32))); s.cwd = "/etc".into() },
            |s| s.argv = vec!["a".repeat(200_000)], |s| s.argv = vec!["a".repeat(100_000); 6], |s| s.ports = vec![0],
        ];
        for (i, b) in breaks.iter().enumerate() { let mut s = ok(); b(&mut s); assert!(spec(&s).is_err(), "case {i}"); }
    }
    #[test]
    fn peers() {
        assert!(short(&PeerId("ab".repeat(32))).unwrap().len() == 12);
        for p in ["", "../..", &"AB".repeat(32), &"ab".repeat(33)] { assert!(short(&PeerId(p.into())).is_err()); }
    }
}
