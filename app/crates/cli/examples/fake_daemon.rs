//! Stand-in for the background program, for trying the hook by hand: fake_daemon INSTANCE DIR PROJECT TEST_COMMAND
#![allow(clippy::unwrap_used)] // for tests only
#[cfg(windows)]
#[path = "../tests/common/mod.rs"]
mod common;
#[cfg(windows)]
#[tokio::main]
async fn main() {
    let a: Vec<String> = std::env::args().collect();
    let f = common::Fake { dir: a[2].clone().into(), project: a[3].clone().into(), test_command: a[4].clone(), shared: Default::default() };
    common::log(&f.dir, "ready");
    common::serve(a[1].clone(), std::sync::Arc::new(f)).await;
}
#[cfg(unix)]
fn main() { eprintln!("Only for Windows so far."); }
