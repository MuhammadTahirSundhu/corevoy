//! Technical log for finding faults: one file per day, 14 days, 10 MB per day.
//! Job names, commands, output and secrets never go in here.
use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
use tracing_subscriber::{fmt::MakeWriter, EnvFilter};

const DAYS: i64 = 14;
const MAX: u64 = 10 << 20;

struct Day {
    dir: PathBuf,
    day: i64,
    file: Option<fs::File>,
    len: u64,
}
#[derive(Clone)]
pub struct Log(Arc<Mutex<Day>>);

/// Year, month, day of a day number since 1970.
pub fn date(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(m <= 2), m as u32, (doy - (153 * mp + 2) / 5 + 1) as u32)
}
fn name(day: i64) -> String {
    let (y, m, d) = date(day);
    format!("service-{y:04}-{m:02}-{d:02}.log")
}
fn today() -> i64 {
    (crate::state::unix_now() / 86_400) as i64
}

impl Day {
    fn write(&mut self, b: &[u8]) -> io::Result<()> {
        let day = today();
        if self.file.is_none() || day != self.day {
            fs::create_dir_all(&self.dir)?;
            let f = fs::OpenOptions::new().create(true).append(true).open(self.dir.join(name(day)))?;
            (self.len, self.day, self.file) = (f.metadata()?.len(), day, Some(f));
            let oldest = name(day - DAYS);
            for e in fs::read_dir(&self.dir)?.flatten() {
                let n = e.file_name().to_string_lossy().into_owned();
                if n.starts_with("service-") && n.ends_with(".log") && n <= oldest {
                    let _ = fs::remove_file(e.path());
                }
            }
        }
        if self.len < MAX {
            if let Some(f) = &mut self.file {
                f.write_all(b)?;
                self.len += b.len() as u64;
            }
        }
        Ok(())
    }
}
impl Write for Log {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        if let Ok(mut d) = self.0.lock() {
            let _ = d.write(b);
        }
        Ok(b.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
impl<'a> MakeWriter<'a> for Log {
    type Writer = Log;
    fn make_writer(&'a self) -> Log {
        self.clone()
    }
}

pub fn start(dir: &Path) {
    let log = Log(Arc::new(Mutex::new(Day { dir: dir.into(), day: 0, file: None, len: 0 })));
    let filter = EnvFilter::try_from_env("COREVOY_LOG")
        .unwrap_or_else(|_| EnvFilter::new("warn,ps_daemon=info,ps_net=info,ps_box=info,ps_files=info"));
    let _ = tracing_subscriber::fmt().with_env_filter(filter).with_ansi(false).with_writer(log).try_init();
}
/// The last lines, for the report.
pub fn last_lines(dir: &Path, max: usize) -> String {
    let text = fs::read(dir.join(name(today()))).unwrap_or_default();
    let text = String::from_utf8_lossy(&text[text.len().saturating_sub(256 << 10)..]).into_owned();
    let lines: Vec<&str> = text.lines().collect();
    lines[lines.len().saturating_sub(max)..].join("\n")
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    #[test]
    fn dates() {
        assert_eq!(super::date(0), (1970, 1, 1));
        assert_eq!(super::date(20_000), (2024, 10, 4));
        assert_eq!(super::date(19_782), (2024, 2, 29));
    }
}
