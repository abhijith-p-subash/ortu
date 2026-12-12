//! File selections on the clipboard. Only macOS supports them.

#[cfg(target_os = "macos")]
use cocoa::base::{id, nil};
#[cfg(target_os = "macos")]
use objc::{class, msg_send, sel, sel_impl};
#[cfg(target_os = "macos")]
use std::ffi::CStr;
#[cfg(target_os = "macos")]
use std::os::raw::c_char;

/// Reads file paths currently on the clipboard (macOS). Returns None when the
/// clipboard holds no file selection.
#[cfg(target_os = "macos")]
pub fn read_clipboard_file_paths() -> Option<Vec<String>> {
    unsafe {
        let pool: id = msg_send![class!(NSAutoreleasePool), new];
        let result = (|| {
            let pb: id = msg_send![class!(NSPasteboard), generalPasteboard];
            if pb == nil {
                return None;
            }
            let cflag = std::ffi::CString::new("NSFilenamesPboardType").ok()?;
            let ftype: id = msg_send![class!(NSString), stringWithUTF8String: cflag.as_ptr()];
            let plist: id = msg_send![pb, propertyListForType: ftype];
            if plist == nil {
                return None;
            }
            let count: usize = msg_send![plist, count];
            if count == 0 {
                return None;
            }
            let mut paths = Vec::with_capacity(count);
            for i in 0..count {
                let s: id = msg_send![plist, objectAtIndex: i];
                if s == nil {
                    continue;
                }
                let ptr: *const c_char = msg_send![s, UTF8String];
                if ptr.is_null() {
                    continue;
                }
                paths.push(CStr::from_ptr(ptr).to_string_lossy().into_owned());
            }
            if paths.is_empty() {
                None
            } else {
                Some(paths)
            }
        })();
        let _: () = msg_send![pool, drain];
        result
    }
}

#[cfg(not(target_os = "macos"))]
pub fn read_clipboard_file_paths() -> Option<Vec<String>> {
    None
}

/// Writes the given file paths to the clipboard as file URLs (macOS), so a
/// subsequent paste in Finder or other apps pastes the actual files.
#[cfg(target_os = "macos")]
pub fn write_clipboard_file_paths(paths: &[String]) -> bool {
    unsafe {
        let pool: id = msg_send![class!(NSAutoreleasePool), new];
        let ok = (|| {
            let pb: id = msg_send![class!(NSPasteboard), generalPasteboard];
            if pb == nil {
                return false;
            }
            let _: () = msg_send![pb, clearContents];
            let array: id = msg_send![class!(NSMutableArray), array];
            for p in paths {
                let cstr = match std::ffi::CString::new(p.as_str()) {
                    Ok(c) => c,
                    Err(_) => continue,
                };
                let ns_path: id = msg_send![class!(NSString), stringWithUTF8String: cstr.as_ptr()];
                let url: id = msg_send![class!(NSURL), fileURLWithPath: ns_path];
                if url != nil {
                    let _: () = msg_send![array, addObject: url];
                }
            }
            let count: usize = msg_send![array, count];
            if count == 0 {
                return false;
            }
            let wrote: bool = msg_send![pb, writeObjects: array];
            wrote
        })();
        let _: () = msg_send![pool, drain];
        ok
    }
}

#[cfg(not(target_os = "macos"))]
pub fn write_clipboard_file_paths(_paths: &[String]) -> bool {
    false
}

/// Refuses a relative path, or one inside a system directory, for an export, backup or restore.
pub fn validate_path(path: impl Into<std::path::PathBuf>) -> Result<std::path::PathBuf, String> {
    let path = path.into();
    if !path.is_absolute() {
        return Err("Path must be absolute".to_string());
    }

    // Basic protection against sensitive system paths
    let p_str = path.to_string_lossy();
    let dangerous_prefixes = [
        "/etc",
        "/var",
        "/bin",
        "/sbin",
        "/lib",
        "/usr/bin",
        "/usr/sbin",
        "C:\\Windows",
        "C:\\Program Files",
        "C:\\Users\\Public",
    ];

    for prefix in dangerous_prefixes {
        if p_str.starts_with(prefix) {
            return Err(
                "Access to system directories is restricted for security reasons".to_string(),
            );
        }
    }

    Ok(path)
}
