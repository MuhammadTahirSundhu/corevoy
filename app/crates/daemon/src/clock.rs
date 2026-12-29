//! Two kinds of time. The clock of Windows (`wall`) is for times that are shown or signed. It can
//! jump: a wrong battery clock, a correction from the internet, a change by hand. Everything that
//! lasts a while here is measured with `steady`, which never jumps.
use crate::state::unix_now;
use ps_core::types::Time;
use std::time::Instant;

/// Smaller corrections are normal and are followed without a word.
const SLEW: i64 = 5;
/// Permissions that were good before a jump forward stay good this long. In this time a fresh one
/// can come from a group owner, or the clock can be corrected.
const GRACE: u64 = 3600;
/// After a jump forward nothing is deleted because of its age for this long.
const NO_DELETE: u64 = 24 * 3600;
/// `steady` starts here, so a time shortly before the start is not negative.
const START: u64 = 1_000_000;
/// From this difference on, two PCs may refuse each other's permissions (limit in core: 600 s).
pub const MAX_DIFF: i64 = 300;

pub struct Clock {
    /// Tests only: seconds added to the clock of Windows.
    offset: i64,
    extra: i64,
    begin: Instant,
    /// Wall time without jumps = `line + steady`.
    line: i64,
    jump: Option<(u64, i64)>,
    forward: Option<u64>,
    #[cfg(test)]
    pub ahead: u64,
}
impl Clock {
    pub fn new(offset: i64) -> Self {
        let mut c = Self {
            offset,
            extra: 0,
            begin: Instant::now(),
            line: 0,
            jump: None,
            forward: None,
            #[cfg(test)]
            ahead: 0,
        };
        c.line = c.wall() as i64 - c.steady() as i64;
        c
    }
    /// Tests only: moves the clock while the program runs.
    pub fn move_by(&mut self, secs: i64) {
        self.extra = secs;
    }
    pub fn wall(&self) -> Time {
        let t = unix_now() as i64 + self.offset + self.extra;
        #[cfg(test)]
        let t = t + self.ahead as i64;
        t.max(0) as Time
    }
    /// Seconds that only go forward. Not a date, and only good until the program ends.
    pub fn steady(&self) -> Time {
        let t = START + self.begin.elapsed().as_secs();
        #[cfg(test)]
        let t = t + self.ahead;
        t
    }
    fn running(&self) -> i64 {
        self.line + self.steady() as i64
    }
    /// The time for "is this permission still good": a jump forward does not end it at once.
    pub fn access(&self) -> Time {
        (self.wall() as i64).min(self.running() + SLEW).max(0) as Time
    }
    /// Looks for a jump since the last call. Returns by how many seconds.
    pub fn check(&mut self) -> Option<i64> {
        let (now, diff) = (self.steady(), self.wall() as i64 - self.running());
        let before = self.jump.map_or(0, |j| j.1);
        let moved = diff - before;
        if moved.abs() > SLEW {
            if moved > GRACE as i64 {
                self.forward = Some(now);
            }
            self.jump = (diff.abs() > SLEW).then_some((now, diff));
            return Some(moved);
        }
        match self.jump {
            Some((at, _)) if now < at + GRACE => {}
            _ => (self.line, self.jump) = (self.line + diff, None),
        }
        None
    }
    /// False for a while after a jump forward: then nothing may be deleted because it is "old".
    pub fn may_delete(&self) -> bool {
        self.forward.is_none_or(|t| self.steady() >= t + NO_DELETE) && self.wall() as i64 - self.running() <= GRACE as i64
    }
}

/// "5 hours", for messages.
pub fn length(secs: i64) -> String {
    let s = secs.unsigned_abs();
    let (n, unit) = match s {
        0..=119 => (s, "second"),
        120..=7_199 => ((s + 30) / 60, "minute"),
        7_200..=172_799 => ((s + 1800) / 3600, "hour"),
        _ => ((s + 43_200) / 86_400, "day"),
    };
    format!("{n} {unit}{}", if n == 1 { "" } else { "s" })
}
/// What people read when two PCs do not have the same time. We cannot know which one is right.
pub fn differ(name: &str, secs: i64) -> String {
    let name = if name.is_empty() { "the other PC" } else { name };
    let side = if secs > 0 { "ahead of" } else { "behind" };
    format!("The clock of {name} is {} {side} the clock of this PC. Set the right time on both PCs", length(secs))
}

#[cfg(test)]
mod tests {
    use super::*;
    const DAY: i64 = 86_400;
    #[test]
    fn steady_time_does_not_jump() {
        let mut c = Clock::new(0);
        let (w, s) = (c.wall(), c.steady());
        assert_eq!(c.check(), None);
        for by in [-18_000, 3 * DAY, 0] {
            c.move_by(by);
            assert!(c.steady() - s <= 2);
            assert!((c.wall() as i64 - w as i64 - by).abs() <= 2);
        }
    }
    #[test]
    fn permission_survives_a_jump_forward_for_an_hour() {
        let mut c = Clock::new(0);
        let lease = c.wall() + 20 * 3600;
        c.move_by(2 * DAY);
        assert!(c.access() < lease, "good even before the jump was noticed");
        assert!((c.check().unwrap_or(0) - 2 * DAY).abs() <= 1);
        assert_eq!(c.check(), None, "told once");
        assert!(c.access() < lease && !c.may_delete());
        c.ahead = GRACE + 1;
        assert_eq!(c.check(), None);
        assert!(c.access() > lease, "then the clock of Windows counts");
        assert!(!c.may_delete());
        c.ahead = NO_DELETE + 1;
        assert!(c.may_delete());
    }
    #[test]
    fn real_time_still_ends_a_permission() {
        let mut c = Clock::new(0);
        let lease = c.wall() + 600;
        c.move_by(2 * DAY);
        c.check();
        c.ahead = 700;
        assert!(c.access() > lease, "the hour of grace makes nothing longer than it was");
    }
    #[test]
    fn jump_back_and_correction() {
        let mut c = Clock::new(0);
        let w = c.wall();
        c.move_by(-18_000);
        assert!((c.check().unwrap_or(0) + 18_000).abs() <= 1);
        assert!(c.access() < w && c.may_delete());
        c.move_by(0);
        assert!((c.check().unwrap_or(0) - 18_000).abs() <= 1);
        assert!(c.access().abs_diff(c.wall()) <= 1);
        c.move_by(3);
        assert_eq!(c.check(), None, "small corrections are followed");
        assert!(c.access().abs_diff(c.wall()) <= 1);
    }
    #[test]
    fn words() {
        assert_eq!((length(-18_000).as_str(), length(90).as_str(), length(400).as_str()), ("5 hours", "90 seconds", "7 minutes"));
        assert_eq!(length(3 * DAY), "3 days");
        assert!(differ("Ann-PC", 18_000).starts_with("The clock of Ann-PC is 5 hours ahead of the clock of this PC"));
        assert!(differ("Ann-PC", -18_000).contains("5 hours behind"));
        assert!(differ("", 18_000).starts_with("The clock of the other PC is"));
    }
}
