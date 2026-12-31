//! The background program: joins all parts. See docs/ARCHITECTURE.md
//!
//! - `hub` + `state`: one thread owns everything this PC knows, and the database (`store`).
//! - `pipe` + `api`: the window and the command line.
//! - `sharer`, `spaces`, `limit`: other people use this PC.
//! - `user`, `runner`, `projects`: this PC uses others.
//! - `direct`, `direct_run`, `direct_files`: PCs of one person use each other without a space.
//! - `sync`, `groups`: who belongs together, and what they offer.
pub mod api;
pub mod app;
pub mod clock;
pub mod config;
pub mod direct;
pub mod direct_files;
pub mod direct_run;
pub mod groups;
pub mod hub;
pub mod limit;
pub mod logfile;
pub mod output;
pub mod parts;
pub mod pipe;
pub mod projects;
pub mod records;
pub mod report;
pub mod runner;
pub mod sharer;
pub mod spaces;
pub mod state;
pub mod store;
pub mod sync;
pub mod uninstall;
pub mod upkeep;
pub mod user;
pub mod view;
#[cfg_attr(windows, path = "os_windows.rs")]
#[cfg_attr(unix, path = "os_linux.rs")]
pub mod os;
