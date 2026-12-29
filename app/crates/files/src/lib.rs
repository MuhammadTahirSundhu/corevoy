//! Files of a project: what is sent (`scan`), what comes back (`apply`), and how nothing is lost
//! (`Versions`). Everything that comes from another PC is hostile until it is checked here.
//!
//! Order for a job: `scan` the project, put the content of every sent file into the `BlobStore`
//! (`put_file`), send; later put what came back (`put_checked`), then `apply`.
#![cfg_attr(test, allow(clippy::unwrap_used))] // only in tests
mod apply;
mod blobs;
mod disk;
mod join;
mod manifest;
pub mod path;
mod scan;
mod versions;

pub use apply::{accept_review, apply, resolve, Applied};
pub use blobs::BlobStore;
pub use join::join;
pub use manifest::{FileMeta, Manifest, MAX_FILES, MAX_FILE_BYTES, MAX_TOTAL_BYTES};
pub use scan::{scan, Scan, ScanCache};
pub use versions::Versions;
