//! Interface-independent core of Ortu: storage, encryption and clipboard capture.

// The `objc` macros expand to cfgs the compiler does not know.
#![allow(unexpected_cfgs)]

pub mod boot;
pub mod clipboard;
pub mod crypto;
pub mod db;
pub mod files;
pub mod paste;
pub mod snippets;
#[cfg(target_os = "linux")]
mod wayland_watch;
