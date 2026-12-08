//! Capture lives in `ortu-core`; this connects it to the Tauri app.

pub use ortu_core::clipboard::remember_own_secret;
use ortu_core::clipboard::CaptureHost;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use tauri::{AppHandle, Emitter, Manager};

use crate::db::ClipboardDB;

struct TauriHost(AppHandle);

impl CaptureHost for TauriHost {
    fn db(&self) -> Option<&ClipboardDB> {
        self.0.try_state::<ClipboardDB>().map(|db| db.inner())
    }

    fn key(&self) -> Result<[u8; 32], String> {
        crate::crypto::get_or_create_key(&self.0)
    }

    fn updated(&self) {
        let _ = self.0.emit("clipboard-updated", ());
    }

    fn paused(&self) -> Option<Arc<AtomicBool>> {
        self.0.try_state::<crate::CapturePaused>().map(|s| s.0.clone())
    }
}

/// Whether `text` is a secret that must never be recorded in clear.
pub fn is_protected(app: &AppHandle, text: &str) -> bool {
    ortu_core::clipboard::is_protected(&TauriHost(app.clone()), text)
}

pub fn start_listener(app: AppHandle) {
    ortu_core::clipboard::start_listener(TauriHost(app));
}
