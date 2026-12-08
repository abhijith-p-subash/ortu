//! Encryption lives in `ortu-core`; this only locates the key for the Tauri app.

pub use ortu_core::crypto::{decrypt, encrypt, is_encrypted};
use tauri::{AppHandle, Manager};

pub fn get_or_create_key(app: &AppHandle) -> Result<[u8; 32], String> {
    let dir = app.path().app_data_dir().map_err(|_| "no app data dir".to_string())?;
    ortu_core::crypto::get_or_create_key(&dir)
}
