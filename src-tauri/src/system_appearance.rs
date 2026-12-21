//! The computer's own **Reduce transparency** option (ADR-0087), for the
//! setting's **System** choice.
//!
//! - macOS: `NSWorkspace.accessibilityDisplayShouldReduceTransparency`, and a
//!   change of it while the app runs is sent to every window as
//!   [`CHANGED_EVENT`].
//! - Windows: "Transparency effects" switched off, i.e. the `EnableTransparency`
//!   value under the user's Personalize key is 0. Windows has no change
//!   notification we can use cheaply, so the Window asks again on focus.
//! - Linux: no such option, so always `false`.

use crate::error::AbundioError;
use tauri::{AppHandle, Runtime};

/// Sent to every window when the macOS option changes; payload is the new
/// `bool`. Must equal `SYSTEM_REDUCE_TRANSPARENCY_CHANGED` in `src/lib/ipc.ts`
/// (checked by a test below).
pub const CHANGED_EVENT: &str = "system-reduce-transparency-changed";

/// Whether the computer asks apps to reduce transparency.
#[tauri::command]
pub fn system_reduce_transparency() -> Result<bool, AbundioError> {
    Ok(read())
}

#[cfg(target_os = "macos")]
fn read() -> bool {
    use objc2_app_kit::NSWorkspace;
    NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceTransparency()
}

#[cfg(target_os = "windows")]
fn read() -> bool {
    reduce_from_enable_transparency(windows_reg::enable_transparency())
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn read() -> bool {
    false
}

/// Windows' `EnableTransparency` DWORD to "reduce transparency": only an
/// explicit 0 asks for it. A missing value (older Windows, a stripped
/// profile) means the default, which is transparency on.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn reduce_from_enable_transparency(value: Option<u32>) -> bool {
    value == Some(0)
}

#[cfg(target_os = "windows")]
mod windows_reg {
    use windows::core::w;
    use windows::Win32::Foundation::ERROR_SUCCESS;
    use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};

    pub fn enable_transparency() -> Option<u32> {
        let mut data: u32 = 0;
        let mut size = std::mem::size_of::<u32>() as u32;
        // SAFETY: `data` is a valid u32 buffer of `size` bytes, and
        // RRF_RT_REG_DWORD makes the call refuse any value that is not one.
        let status = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
                w!("EnableTransparency"),
                RRF_RT_REG_DWORD,
                None,
                Some(&mut data as *mut u32 as *mut core::ffi::c_void),
                Some(&mut size),
            )
        };
        (status == ERROR_SUCCESS).then_some(data)
    }
}

/// Start sending [`CHANGED_EVENT`] when the macOS option changes. Called
/// once, at app setup. Elsewhere it does nothing: Windows is re-read on
/// Window focus, Linux has no option.
pub fn watch<R: Runtime>(app: &AppHandle<R>) {
    #[cfg(target_os = "macos")]
    macos_watch::start(app.clone());
    #[cfg(not(target_os = "macos"))]
    let _ = app;
}

#[cfg(target_os = "macos")]
mod macos_watch {
    use super::CHANGED_EVENT;
    use block2::RcBlock;
    use objc2_app_kit::{NSWorkspace, NSWorkspaceAccessibilityDisplayOptionsDidChangeNotification};
    use objc2_foundation::NSNotification;
    use std::ptr::NonNull;
    use std::sync::atomic::{AtomicBool, Ordering};
    use tauri::{AppHandle, Emitter, Runtime};

    pub fn start<R: Runtime>(app: AppHandle<R>) {
        // The notification also fires for the other display options
        // (contrast, motion, ...): send only a real change of this one.
        let last = AtomicBool::new(super::read());
        let block = RcBlock::new(move |_note: NonNull<NSNotification>| {
            let now = super::read();
            if last.swap(now, Ordering::SeqCst) != now {
                let _ = app.emit(CHANGED_EVENT, now);
            }
        });
        let center = NSWorkspace::sharedWorkspace().notificationCenter();
        // SAFETY: no object filter, the main queue's thread is not required
        // (a `None` queue runs the block on the posting thread, and the block
        // only reads a value and emits a Tauri event, both thread-safe).
        let observer = unsafe {
            center.addObserverForName_object_queue_usingBlock(
                Some(NSWorkspaceAccessibilityDisplayOptionsDidChangeNotification),
                None,
                None,
                &block,
            )
        };
        // The observer lives as long as the app: never removed.
        std::mem::forget(observer);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_explicit_zero_reduces_transparency() {
        assert!(reduce_from_enable_transparency(Some(0)));
        assert!(!reduce_from_enable_transparency(Some(1)));
        assert!(!reduce_from_enable_transparency(None));
    }

    #[test]
    fn the_change_event_name_matches_the_frontend() {
        let ipc = include_str!("../../src/lib/ipc.ts");
        let decl = ipc
            .split("SYSTEM_REDUCE_TRANSPARENCY_CHANGED =")
            .nth(1)
            .expect("ipc.ts declares SYSTEM_REDUCE_TRANSPARENCY_CHANGED");
        assert!(
            decl.trim_start()
                .starts_with(&format!("\"{CHANGED_EVENT}\"")),
            "ipc.ts and system_appearance.rs disagree on the event name"
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_never_reduces() {
        assert!(!system_reduce_transparency().unwrap());
    }
}
