//! Names and places that differ between Windows and Linux: one place for service, window and `voy`.
use std::path::PathBuf;

/// Name of the system for people.
pub const SYSTEM: &str = if cfg!(windows) { "Windows" } else { "Linux" };
/// How the place for jobs of others is called on the screen.
pub const SPACE: &str = if cfg!(windows) { "private Ubuntu" } else { "closed space" };
pub const SPACE_NAME: &str = if cfg!(windows) { "Private Ubuntu" } else { "Closed space" };

fn var(n: &str) -> Option<PathBuf> {
    std::env::var_os(n).filter(|v| !v.is_empty()).map(PathBuf::from)
}
pub fn home() -> Option<PathBuf> {
    var(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
}
/// `%LOCALAPPDATA%\Corevoy` or `~/.local/share/corevoy`. Not `XDG_DATA_HOME`: terminals inside a snap
/// change it, and then `voy` would look in another place than the service.
pub fn data_root() -> Option<PathBuf> {
    if cfg!(windows) {
        var("LOCALAPPDATA").map(|d| d.join("Corevoy"))
    } else {
        home().filter(|h| h.is_absolute()).map(|h| h.join(".local/share/corevoy"))
    }
}
/// Windows only: says on which disk the private Ubuntu is, if it is not next to our own data.
pub fn place_file() -> Option<PathBuf> {
    data_root().map(|d| d.join("wsl-place"))
}
/// Windows only: the folder with the disk file of the private Ubuntu. It is chosen once, at the setup.
pub fn space_dir() -> Option<PathBuf> {
    let other = place_file().and_then(|f| std::fs::read_to_string(f).ok()).and_then(|t| other_disk(t.trim()));
    other.or_else(|| data_root().map(|d| d.join("wsl")))
}
/// Only `X:\Corevoy` and `X:\Corevoy-2` and so on. So no text in the file can lead us to a folder of somebody else.
fn other_disk(text: &str) -> Option<PathBuf> {
    let (disk, rest) = text.split_at_checked(3)?;
    let number = rest.strip_prefix("Corevoy")?;
    let ok = disk.as_bytes()[0].is_ascii_uppercase() && disk.ends_with(":\\")
        && (number.is_empty() || number.strip_prefix('-').is_some_and(|n| (1..=2).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_digit())));
    ok.then(|| PathBuf::from(text))
}
/// "D:" of `D:\Corevoy`.
pub fn disk_of(path: &std::path::Path) -> Option<String> {
    let t = path.to_string_lossy();
    let b = t.as_bytes();
    (b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':').then(|| t[..2].to_ascii_uppercase())
}
/// Where service, window and `voy` meet: a named pipe, or a socket in a folder only this user can open.
pub fn address(instance: &str) -> Option<String> {
    if cfg!(windows) {
        return Some(format!(r"\\.\pipe\corevoy-{instance}"));
    }
    data_root().map(|d| d.join("run").join(format!("{instance}.sock")).to_string_lossy().into_owned())
}
/// File name of a program of ours.
pub fn program(name: &str) -> String {
    format!("{name}{}", std::env::consts::EXE_SUFFIX)
}
pub fn user_name() -> Option<String> {
    let v = std::env::var(if cfg!(windows) { "USERNAME" } else { "USER" }).ok();
    v.filter(|v| !v.is_empty()).or_else(|| Some(home()?.file_name()?.to_string_lossy().into_owned()))
}
pub fn pc_name() -> Option<String> {
    if cfg!(windows) {
        return std::env::var("COMPUTERNAME").ok();
    }
    std::fs::read_to_string("/proc/sys/kernel/hostname").ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_our_own_folder_on_another_disk() {
        for ok in ["D:\\Corevoy", "E:\\Corevoy-2", "Z:\\Corevoy-15"] {
            assert_eq!(other_disk(ok), Some(PathBuf::from(ok)));
        }
        for no in ["", "D:", "D:\\", "D:\\Corevoy\\x", "D:\\Corevoy-", "D:\\Corevoy-1a", "D:\\Corevoy-123", "D:\\Corevoy\\..\\Users", "D:Corevoy", "\\\\pc\\Corevoy", "d:\\Corevoy", "D:\\Games", "é:\\Corevoy", "D:/Corevoy"] {
            assert_eq!(other_disk(no), None, "{no}");
        }
    }
    #[test]
    fn letter_of_a_path() {
        assert_eq!(disk_of(std::path::Path::new("d:\\Corevoy")).as_deref(), Some("D:"));
        assert_eq!(disk_of(std::path::Path::new("/var/lib")), None);
    }
}
