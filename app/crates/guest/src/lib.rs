//! Shared by the Linux helper (`ps-guest`) and the Windows side (`ps-box`):
//! the messages between them, many requests over one pipe, and the kept output of a job.
pub mod check;
pub mod follow;
pub mod mux;
pub mod outlog;
pub mod proto;
