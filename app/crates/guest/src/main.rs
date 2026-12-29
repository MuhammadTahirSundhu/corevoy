//! `ps-guest`: the root helper inside our own Ubuntu. See docs/ARCHITECTURE.md.
//! Everything that comes from Windows and from the spaces is treated as hostile.
#[cfg(target_os = "linux")]
mod linux;
fn main() {
    #[cfg(target_os = "linux")]
    linux::main();
    #[cfg(not(target_os = "linux"))]
    { eprintln!("ps-guest runs only inside our own Ubuntu."); std::process::exit(2); }
}
