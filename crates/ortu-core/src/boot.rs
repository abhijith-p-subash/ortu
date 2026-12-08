//! Which boot of the operating system this is, for the "On reboot" retention.

/// Stable across app restarts, changes on OS reboot.
pub fn boot_session_id() -> String {
    sysinfo::System::boot_time().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    // The installed app has stored this form already: another one would read as a reboot.
    #[test]
    fn the_id_is_the_boot_time_in_seconds() {
        let id = boot_session_id();
        assert!(id.parse::<u64>().is_ok_and(|seconds| seconds > 0), "{id:?}");
        assert_eq!(boot_session_id(), id);
    }
}
