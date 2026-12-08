//! Records the clipboard into the prototype database with Ortu's own capture loop.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use ortu_core::clipboard::CaptureHost;
use ortu_core::crypto;
use ortu_core::db::ClipboardDB;

pub struct Host {
    pub db: Arc<ClipboardDB>,
    pub data_dir: PathBuf,
    pub paused: Arc<AtomicBool>,
}

impl CaptureHost for Host {
    fn db(&self) -> Option<&ClipboardDB> {
        Some(&self.db)
    }

    fn key(&self) -> Result<[u8; 32], String> {
        crypto::get_or_create_key(&self.data_dir)
    }

    // The list is read again each time the popup opens.
    fn updated(&self) {}

    fn paused(&self) -> Option<Arc<AtomicBool>> {
        Some(self.paused.clone())
    }
}
