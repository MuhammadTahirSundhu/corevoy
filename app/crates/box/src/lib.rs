//! The outer side of the closed boxes. `LocalSpaces` prepares the place for them (in Windows
//! our own Ubuntu in WSL, in Linux this PC) and talks to the helper there (`ps-guest`). `FakeSpaces` (feature `fake`) is for tests.
//!
//! What both promise:
//! - `attach` sends the kept output from the offset, `Skipped` if some of it is gone, then live
//!   output, then `State` with the end state, then `Exit` (-1 without a code), then it closes.
//! - `Done` means the program ended by itself, with any exit code. `Failed` means it could not
//!   start, or was ended by the system (for example too much RAM). `Stopped` means someone or a
//!   restart ended it. A job that is not known gives `NotFound`.
//! - `tunnel` sends `Out` and takes `In`; `InEnd` closes the sending half; `Exit(0)` ends it.
#[cfg(feature = "fake")]
mod fake;
mod client;
#[cfg(windows)]
mod disk;
mod io;
#[cfg_attr(windows, path = "wsl.rs")]
#[cfg_attr(unix, path = "host.rs")]
mod place;
#[cfg(feature = "fake")]
pub use fake::FakeSpaces;
pub use client::{wipe, LocalSpaces};
#[cfg(windows)]
pub use disk::user_sid;
