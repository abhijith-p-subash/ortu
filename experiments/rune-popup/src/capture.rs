//! Records the clipboard into the prototype database with Ortu's own capture loop.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use ortu_core::clipboard::CaptureHost;
use ortu_core::crypto;
use ortu_core::db::ClipboardDB;
use rune::AppHandle;

use crate::Popup;

pub struct Host {
    pub db: Arc<ClipboardDB>,
    pub data_dir: PathBuf,
    pub paused: Arc<AtomicBool>,
    pub popup: AppHandle<Popup>,
}

impl CaptureHost for Host {
    fn db(&self) -> Option<&ClipboardDB> {
        Some(&self.db)
    }

    fn key(&self) -> Result<[u8; 32], String> {
        crypto::get_or_create_key(&self.data_dir)
    }

    // The popup reads again each time it opens; only an open main window must hear of it.
    fn updated(&self) {
        self.popup.update(|popup, _| popup.tell_main());
    }

    fn paused(&self) -> Option<Arc<AtomicBool>> {
        Some(self.paused.clone())
    }
}
