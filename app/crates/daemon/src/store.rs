//! SQLite file of this PC. One connection, used only by the owner thread (see `hub`).
//! Records are JSON documents by (kind, id); the audit log has its own table.
use ps_core::{
    audit::{Entry, Kind},
    types::{PsError, Result},
};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{de::DeserializeOwned, Serialize};
use std::path::Path;

pub struct Store {
    db: Connection,
}
fn sql(e: rusqlite::Error) -> PsError {
    PsError::Internal(format!("data file: {e}"))
}
fn js(e: serde_json::Error) -> PsError {
    PsError::Internal(format!("data record: {e}"))
}

/// Each step runs once, in order. Never change an old step; add a new one.
const STEPS: &[&str] = &[
    "CREATE TABLE doc(kind TEXT NOT NULL, id TEXT NOT NULL, body TEXT NOT NULL, PRIMARY KEY(kind,id)) WITHOUT ROWID;
     CREATE TABLE blob(id TEXT PRIMARY KEY, body BLOB NOT NULL);
     CREATE TABLE audit(seq INTEGER PRIMARY KEY, at INTEGER NOT NULL, kind TEXT NOT NULL, peer TEXT, body TEXT NOT NULL);
     CREATE INDEX audit_kind ON audit(kind, seq);
     CREATE INDEX audit_peer ON audit(peer, seq);",
];

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        Self::setup(Connection::open(path).map_err(sql)?)
    }
    #[cfg(test)]
    pub fn memory() -> Result<Self> {
        Self::setup(Connection::open_in_memory().map_err(sql)?)
    }
    fn setup(mut db: Connection) -> Result<Self> {
        db.busy_timeout(std::time::Duration::from_secs(5)).map_err(sql)?;
        // FULL: a finished result stays finished even if the power goes off.
        db.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL; PRAGMA cache_size=-2000; PRAGMA journal_size_limit=4194304;").map_err(sql)?;
        let have: usize = db.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0)).map_err(sql)? as usize;
        if have > STEPS.len() {
            return Err(PsError::NotReady("The data on this PC was made by a newer version of the app. Please update the app.".into()));
        }
        for (i, step) in STEPS.iter().enumerate().skip(have) {
            let tx = db.transaction().map_err(sql)?;
            tx.execute_batch(step).map_err(sql)?;
            tx.pragma_update(None, "user_version", (i + 1) as i64).map_err(sql)?;
            tx.commit().map_err(sql)?;
        }
        Ok(Self { db })
    }

    /// Runs `f` as one unit: all of its writes are kept, or none.
    pub fn unit<R>(&self, f: impl FnOnce(&Self) -> Result<R>) -> Result<R> {
        if !self.db.is_autocommit() {
            return f(self);
        }
        self.db.execute_batch("BEGIN IMMEDIATE").map_err(sql)?;
        match f(self) {
            Ok(r) => self.db.execute_batch("COMMIT").map_err(sql).map(|_| r),
            Err(e) => {
                let _ = self.db.execute_batch("ROLLBACK");
                Err(e)
            }
        }
    }
    pub fn put<T: Serialize>(&self, kind: &str, id: &str, v: &T) -> Result<()> {
        let body = serde_json::to_string(v).map_err(js)?;
        self.db
            .prepare_cached("INSERT INTO doc VALUES(?1,?2,?3) ON CONFLICT(kind,id) DO UPDATE SET body=excluded.body")
            .and_then(|mut s| s.execute(params![kind, id, body]))
            .map_err(sql)?;
        Ok(())
    }
    pub fn get<T: DeserializeOwned>(&self, kind: &str, id: &str) -> Result<Option<T>> {
        let body: Option<String> =
            self.db.query_row("SELECT body FROM doc WHERE kind=?1 AND id=?2", params![kind, id], |r| r.get(0)).optional().map_err(sql)?;
        body.map(|b| serde_json::from_str(&b).map_err(js)).transpose()
    }
    pub fn all<T: DeserializeOwned>(&self, kind: &str) -> Result<Vec<(String, T)>> {
        let mut s = self.db.prepare_cached("SELECT id, body FROM doc WHERE kind=?1").map_err(sql)?;
        let rows = s.query_map([kind], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))).map_err(sql)?;
        rows.map(|r| {
            let (id, body) = r.map_err(sql)?;
            Ok((id, serde_json::from_str(&body).map_err(js)?))
        })
        .collect()
    }
    pub fn del(&self, kind: &str, id: &str) -> Result<()> {
        self.db.execute("DELETE FROM doc WHERE kind=?1 AND id=?2", params![kind, id]).map_err(sql)?;
        Ok(())
    }
    pub fn put_blob(&self, id: &str, body: &[u8]) -> Result<()> {
        self.db.execute("INSERT OR REPLACE INTO blob VALUES(?1,?2)", params![id, body]).map_err(sql)?;
        Ok(())
    }
    pub fn blob(&self, id: &str) -> Result<Option<Vec<u8>>> {
        self.db.query_row("SELECT body FROM blob WHERE id=?1", [id], |r| r.get(0)).optional().map_err(sql)
    }
    pub fn del_blob(&self, id: &str) -> Result<()> {
        self.db.execute("DELETE FROM blob WHERE id=?1", [id]).map_err(sql)?;
        Ok(())
    }

    pub fn audit_add(&self, e: &Entry) -> Result<()> {
        let body = serde_json::to_string(e).map_err(js)?;
        self.db
            .prepare_cached("INSERT INTO audit VALUES(?1,?2,?3,?4,?5)")
            .and_then(|mut s| s.execute(params![e.seq as i64, e.at as i64, kind_name(e.kind), e.who_peer.as_ref().map(|p| &p.0), body]))
            .map_err(sql)?;
        Ok(())
    }
    pub fn audit_last(&self) -> Result<Option<Entry>> {
        Ok(self.audit_page(None, None, 1)?.pop())
    }
    /// Newest first.
    pub fn audit_page(&self, kind: Option<Kind>, before: Option<u64>, limit: u32) -> Result<Vec<Entry>> {
        let mut s = self
            .db
            .prepare_cached("SELECT body FROM audit WHERE seq < ?1 AND (?2 IS NULL OR kind = ?2) ORDER BY seq DESC LIMIT ?3")
            .map_err(sql)?;
        let before = before.map_or(i64::MAX, |b| b.min(i64::MAX as u64) as i64);
        let rows = s.query_map(params![before, kind.map(kind_name), limit.min(1000)], |r| r.get::<_, String>(0)).map_err(sql)?;
        rows.map(|r| serde_json::from_str(&r.map_err(sql)?).map_err(js)).collect()
    }
    /// Oldest first, entries that concern one PC.
    pub fn audit_of(&self, peer: &str, since: u64, limit: u32) -> Result<Vec<Entry>> {
        let mut s = self.db.prepare_cached("SELECT body FROM audit WHERE peer=?1 AND seq>?2 ORDER BY seq LIMIT ?3").map_err(sql)?;
        let rows = s.query_map(params![peer, since.min(i64::MAX as u64) as i64, limit], |r| r.get::<_, String>(0)).map_err(sql)?;
        rows.map(|r| serde_json::from_str(&r.map_err(sql)?).map_err(js)).collect()
    }
    /// All entries, oldest first, in pages, without holding everything in memory.
    pub fn audit_walk(&self, mut f: impl FnMut(&Entry) -> bool) -> Result<()> {
        let mut s = self.db.prepare_cached("SELECT seq, body FROM audit ORDER BY seq").map_err(sql)?;
        let mut rows = s.query([]).map_err(sql)?;
        while let Some(r) = rows.next().map_err(sql)? {
            // A row that cannot be read is as bad as a changed one: show it as an empty entry.
            let seq: i64 = r.get(0).map_err(sql)?;
            let body: String = r.get(1).unwrap_or_default();
            let e = serde_json::from_str(&body).unwrap_or_else(|_| broken(seq as u64));
            if !f(&e) {
                break;
            }
        }
        Ok(())
    }
    /// The last entry that is old enough to go, if any.
    pub fn audit_old(&self, older_than: u64) -> Result<Option<Entry>> {
        let b: Option<String> = self
            .db
            .query_row("SELECT body FROM audit WHERE at < ?1 ORDER BY seq DESC LIMIT 1", [older_than as i64], |r| r.get(0))
            .optional()
            .map_err(sql)?;
        b.map(|b| serde_json::from_str(&b).map_err(js)).transpose()
    }
    pub fn audit_cut(&self, up_to: u64) -> Result<()> {
        self.db.execute("DELETE FROM audit WHERE seq <= ?1", [up_to as i64]).map_err(sql)?;
        Ok(())
    }
    #[cfg(test)]
    pub fn raw(&self) -> &Connection {
        &self.db
    }
}
fn broken(seq: u64) -> Entry {
    Entry {
        seq,
        at: 0,
        kind: Kind::Problem,
        who: String::new(),
        who_peer: None,
        pc: ps_core::types::PeerId(String::new()),
        what: String::new(),
        detail: String::new(),
        ok: false,
        job: None,
        cpu_pct: 0,
        ram_pct: 0,
        app_version: String::new(),
        prev: String::new(),
        hash: String::new(),
    }
}
fn kind_name(k: Kind) -> &'static str {
    match k {
        Kind::Access => "access",
        Kind::Job => "job",
        Kind::Power => "power",
        Kind::File => "file",
        Kind::Problem => "problem",
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    #[test]
    fn documents_and_units() {
        let s = Store::memory().unwrap();
        s.put("a", "1", &vec![1, 2]).unwrap();
        s.put("a", "1", &vec![3]).unwrap();
        assert_eq!(s.get::<Vec<i32>>("a", "1").unwrap(), Some(vec![3]));
        let r: Result<()> = s.unit(|s| {
            s.put("a", "2", &vec![9])?;
            Err(PsError::Internal("x".into()))
        });
        assert!(r.is_err());
        assert_eq!(s.all::<Vec<i32>>("a").unwrap().len(), 1);
    }
    #[test]
    fn newer_file_is_refused() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("x.db");
        Store::open(&p).unwrap().raw().pragma_update(None, "user_version", 999).unwrap();
        assert!(matches!(Store::open(&p), Err(PsError::NotReady(_))));
    }
}
