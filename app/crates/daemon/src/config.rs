//! Command line of the background program.
use ps_core::{
    pc,
    types::{PsError, Result},
};
use std::{net::SocketAddr, path::PathBuf};

fn no_home() -> PsError {
    PsError::NotReady("The home folder of this user is not known".into())
}
#[derive(Clone, Debug)]
pub struct Config {
    pub instance: String,
    pub data: PathBuf,
    /// True when the folder was chosen by hand: then nothing outside it is changed.
    pub own_data_dir: bool,
    pub fake_spaces: bool,
    /// Do not run, clean up for the uninstaller. true = also delete the data of this person.
    pub uninstall: Option<bool>,
    pub bind: Option<SocketAddr>,
    pub discover: bool,
    /// Tests only: seconds added to the clock.
    pub clock_offset: i64,
    /// Tests only: a JSON file with numbers that replace the measured ones.
    pub fake_host: Option<PathBuf>,
    /// Tests only: seconds that reading a project folder takes longer.
    pub slow_scan: u64,
    /// Seconds until a job that cannot go on is shown as ended, see `runner`. Changed by tests only.
    pub give_up: u64,
}
pub const USAGE: &str = "corevoy-service [--instance NAME] [--data-dir PATH] [--bind 127.0.0.1:PORT] [--no-discovery]";

impl Config {
    pub fn parse(mut args: impl Iterator<Item = String>) -> Result<Self> {
        let bad = |m: String| PsError::BadInput(format!("{m}\nUse: {USAGE}"));
        let mut c = Self {
            instance: "main".into(),
            data: PathBuf::new(),
            own_data_dir: false,
            fake_spaces: false,
            uninstall: None,
            bind: None,
            discover: true,
            clock_offset: 0,
            fake_host: None,
            slow_scan: 0,
            give_up: 600,
        };
        while let Some(a) = args.next() {
            let mut val = || args.next().ok_or_else(|| bad(format!("{a} needs a value")));
            match a.as_str() {
                "--instance" => c.instance = val()?,
                "--data-dir" => c.data = val()?.into(),
                "--bind" => c.bind = Some(val()?.parse().map_err(|_| bad("--bind needs an address and a port".into()))?),
                "--uninstall" => c.uninstall = Some(c.uninstall.unwrap_or(false)),
                "--everything" => c.uninstall = Some(true),
                "--no-discovery" => c.discover = false,
                #[cfg(feature = "fake")]
                "--fake-spaces" => c.fake_spaces = true,
                #[cfg(feature = "fake")]
                "--clock-offset" => c.clock_offset = val()?.parse().map_err(|_| bad("--clock-offset needs seconds".into()))?,
                #[cfg(feature = "fake")]
                "--fake-host" => c.fake_host = Some(val()?.into()),
                #[cfg(feature = "fake")]
                "--slow-scan" => c.slow_scan = val()?.parse().map_err(|_| bad("--slow-scan needs seconds".into()))?,
                #[cfg(feature = "fake")]
                "--give-up" => c.give_up = val()?.parse().map_err(|_| bad("--give-up needs seconds".into()))?,
                _ => return Err(bad(format!("Unknown option {a}"))),
            }
        }
        let ok = |s: &str| !s.is_empty() && s.len() <= 32 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
        if !ok(&c.instance) {
            return Err(bad("The instance name may only have letters, digits, - and _".into()));
        }
        if c.uninstall.is_some() && !c.data.as_os_str().is_empty() {
            return Err(bad("--uninstall deletes only the normal folder, not one chosen with --data-dir".into()));
        }
        if c.data.as_os_str().is_empty() {
            c.data = pc::data_root().ok_or_else(no_home)?.join(&c.instance);
        } else {
            c.own_data_dir = true;
        }
        Ok(c)
    }
    pub fn address(&self) -> Result<String> {
        pc::address(&self.instance).ok_or_else(no_home)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    fn p(a: &[&str]) -> Result<Config> {
        Config::parse(a.iter().map(|s| s.to_string()))
    }
    #[test]
    fn options() {
        let c = p(&["--instance", "a1", "--data-dir", "C:/x", "--bind", "127.0.0.1:7", "--no-discovery"]).unwrap();
        assert_eq!((c.instance.as_str(), c.discover), ("a1", false));
        assert_eq!(p(&[]).unwrap().uninstall, None);
        assert_eq!(p(&["--uninstall"]).unwrap().uninstall, Some(false));
        for all in [["--uninstall", "--everything"], ["--everything", "--uninstall"]] { assert_eq!(p(&all).unwrap().uninstall, Some(true)); }
        assert!(p(&["--uninstall", "--data-dir", "C:/x"]).is_err());
        for bad in [&["--instance", "../x"][..], &["--instance"], &["--bind", "x"], &["--what"]] {
            assert!(p(bad).is_err());
        }
        assert!(c.address().unwrap().contains("a1"));
    }
}
