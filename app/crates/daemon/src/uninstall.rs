//! The clean-up when the app is uninstalled on Windows. The uninstaller runs `corevoy-service
//! --uninstall` after it stopped the app and before it deletes the program files.
use crate::config::Config;
use ps_core::types::*;

/// Deletes our Ubuntu with everything of other people in it, and all copies that are only there to
/// save time. With `everything` also the groups, the keys, the history and the older file versions.
/// Goes on after a failure, so that as little as possible stays.
pub async fn run(cfg: &Config, everything: bool) -> Result<()> {
    let mut left = vec![];
    if !cfg.fake_spaces && cfg.instance == "main" {
        if let Err(e) = ps_box::LocalSpaces::remove(&cfg.data).await {
            left.push(e.to_string());
        }
    }
    let dirs = if everything { vec![cfg.data.clone()] } else { ["blobs", "parts", "download"].iter().map(|d| cfg.data.join(d)).collect() };
    for d in dirs {
        if let Err(e) = ps_box::wipe(&d).await {
            left.push(e.to_string());
        }
    }
    if left.is_empty() { Ok(()) } else { Err(PsError::Internal(left.join("\n"))) }
}
