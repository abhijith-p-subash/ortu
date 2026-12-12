//! The database lives in `ortu-core`; this only locates it for the Tauri app.

pub use ortu_core::db::*;
use tauri::{AppHandle, Manager};

pub fn open(app: &AppHandle) -> rusqlite::Result<ClipboardDB> {
    ClipboardDB::open(app.path().app_data_dir().ok().as_deref())
}
