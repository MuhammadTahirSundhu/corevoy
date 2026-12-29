//! Append-only log. Each entry holds the hash of the one before it.
//! Never in here: passwords, sign-ins, file contents, output of commands, prompts.
use crate::{api::AuditCheck, types::*};
use serde::{Deserialize, Serialize};
use ts_rs::TS;
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum Kind { Access, Job, Power, File, Problem }
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Entry {
    pub seq: u64, pub at: Time, pub kind: Kind,
    /// Person or "App"; the PC the actor used; the PC it happened on.
    pub who: String, pub who_peer: Option<PeerId>, pub pc: PeerId,
    pub what: String, pub detail: String, pub ok: bool, pub job: Option<JobId>,
    pub cpu_pct: u8, pub ram_pct: u8, pub app_version: String,
    /// Hex blake3 of the previous entry, and of this one without `hash`.
    pub prev: String, pub hash: String,
}

/// Every field with its length in front, so no two different entries give the same bytes. Written
/// out by hand: a new field in `Entry` must not change the hash of old entries.
fn digest(e: &Entry) -> String {
    let mut h = blake3::Hasher::new_derive_key("Corevoy 2026 audit entry v1");
    let mut put = |b: &[u8]| { h.update(&(b.len() as u64).to_le_bytes()); h.update(b); };
    put(&e.seq.to_le_bytes());
    put(&e.at.to_le_bytes());
    put(match e.kind { Kind::Access => b"access", Kind::Job => b"job", Kind::Power => b"power", Kind::File => b"file", Kind::Problem => b"problem" });
    put(e.who.as_bytes());
    put(&[u8::from(e.who_peer.is_some())]);
    put(e.who_peer.as_ref().map_or("", |p| &p.0).as_bytes());
    put(e.pc.0.as_bytes());
    put(e.what.as_bytes());
    put(e.detail.as_bytes());
    put(&[u8::from(e.ok), u8::from(e.job.is_some())]);
    put(e.job.as_ref().map_or("", |j| &j.0).as_bytes());
    put(&[e.cpu_pct, e.ram_pct]);
    put(e.app_version.as_bytes());
    put(e.prev.as_bytes());
    h.finalize().to_hex().to_string()
}
/// Links `e` to the entry before it (`prev` = its hash, "" for the very first) and fills in the
/// hash. The caller sets `seq`: one more each time.
pub fn seal(prev: &str, mut e: Entry) -> Entry {
    e.prev = prev.to_string();
    e.hash = digest(&e);
    e
}
/// Checks a log from the first given entry on: own hashes, links and numbers. It may start in the
/// middle (old days are deleted): the caller compares the first `prev` with what it stored. A cut
/// at the very end cannot be seen here: compare the last hash with the other PC.
pub fn check<'a>(it: impl Iterator<Item = &'a Entry>) -> AuditCheck {
    let mut entries = 0;
    let mut before: Option<&Entry> = None;
    for e in it {
        entries += 1;
        let linked = before.is_none_or(|b| b.seq.checked_add(1) == Some(e.seq) && b.hash == e.prev);
        if !linked || digest(e) != e.hash { return AuditCheck { ok: false, entries, first_bad: Some(e.seq) }; }
        before = Some(e);
    }
    AuditCheck { ok: true, entries, first_bad: None }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn log(n: u64) -> Vec<Entry> {
        let mut v: Vec<Entry> = vec![];
        for seq in 1..=n {
            let e = Entry { seq, at: 1000 + seq, kind: Kind::Job, who: "Ann".into(), who_peer: Some(PeerId("aa".into())), pc: PeerId("bb".into()), what: "Started".into(), detail: format!("job {seq}"),
                ok: true, job: None, cpu_pct: 3, ram_pct: 4, app_version: "0.1.0".into(), prev: String::new(), hash: String::new() };
            v.push(seal(v.last().map_or("", |x| &x.hash), e));
        }
        v
    }
    #[test]
    fn finds_every_change() {
        let good = log(20);
        assert!(check(good.iter()).ok);
        assert!(check(good[5..].iter()).ok);
        assert!(check(good[5..6].iter()).ok);
        assert!(check([].iter()).ok);
        let bad = |f: &dyn Fn(&mut Vec<Entry>)| { let mut l = log(20); f(&mut l); check(l.iter()).first_bad };
        assert_eq!(bad(&|l| l[7].detail.push('x')), Some(8));
        assert_eq!(bad(&|l| l[7].ok = false), Some(8));
        assert_eq!(bad(&|l| l[7].who_peer = None), Some(8));
        assert_eq!(bad(&|l| { l.remove(7); }), Some(9));
        assert_eq!(bad(&|l| l.swap(3, 4)), Some(5));
        // Re-hashing the changed entry breaks the next one.
        assert_eq!(bad(&|l| { let mut e = l[7].clone(); e.what = "x".into(); l[7] = seal(&l[6].hash.clone(), e); }), Some(9));
        // Moving text between fields changes the hash.
        assert_eq!(bad(&|l| { l[7].what = "Star".into(); l[7].detail = "tedjob 8".into(); }), Some(8));
        let mut one = good[5].clone(); one.detail.clear();
        assert_eq!(check([one].iter()).first_bad, Some(6));
    }
}
