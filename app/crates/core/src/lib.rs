//! Shared contract: types, wire messages, traits and pure logic. No I/O in here.
#![cfg_attr(test, allow(clippy::unwrap_used))] // only in tests
pub mod api;
pub mod pc;
pub mod peer;
pub mod traits;
pub mod types;
pub mod audit;
pub mod policy;
pub mod trust;
pub mod words;
