//! Puts the Linux helper into this library. Build it first:
//! `cargo build -p ps-guest --release --target x86_64-unknown-linux-musl --target-dir target/linux`
use std::{env, fs, path::PathBuf};
fn main() {
    let root = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap_or_default()).join("../..");
    let from = env::var_os("PS_GUEST_BIN").map(PathBuf::from).unwrap_or_else(|| root.join("target/linux/x86_64-unknown-linux-musl/release/ps-guest"));
    println!("cargo:rerun-if-env-changed=PS_GUEST_BIN");
    println!("cargo:rerun-if-changed={}", from.display());
    let bytes = fs::read(&from).unwrap_or_default();
    if bytes.is_empty() {
        println!("cargo:warning=The Linux helper is not built: installing the private Ubuntu will not work in this build.");
    } else if !bytes.starts_with(b"\x7fELF") { println!("cargo:warning={} is not a Linux program.", from.display()); }
    let to = PathBuf::from(env::var_os("OUT_DIR").unwrap_or_default()).join("ps-guest");
    if let Err(e) = fs::write(&to, bytes) { println!("cargo:warning={e}"); std::process::exit(1); }
}
