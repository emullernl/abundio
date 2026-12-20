//! Background sampler for this computer's system-wide resource usage.
//!
//! Scope is the **whole machine**, not Abundio specifically (see ADR-0011 and
//! its 2026-12-20 amendment). The measuring itself lives in
//! `abundio_core::app_metrics`, shared with the Abundio server; this module
//! keeps the desktop app's way of sending: a pushed `app-metrics` event to
//! every profile-bound Window.
//!
//! Why a pushed event (not an `invoke` command): like `git_scheduler.rs`, this
//! avoids the per-call WKWebView main-thread interference that `invoke()`
//! incurs. One sampler thread serves every window, and the timer cadence also
//! satisfies sysinfo's requirement that CPU usage be derived as a delta between
//! two spaced refreshes.

use std::thread;

use abundio_core::app_metrics::{Sampler, SAMPLE_INTERVAL};
use tauri::{AppHandle, Emitter, EventTarget};

use crate::window_management::is_profile_window_label;

/// Spawn the sampler. Runs for the lifetime of the app; the loop exits on its
/// own once `emit` starts failing (i.e. the app is tearing down).
pub fn start_metrics_sampler(app: AppHandle) {
    thread::spawn(move || {
        let mut sampler = Sampler::new();

        loop {
            thread::sleep(SAMPLE_INTERVAL);
            let metrics = sampler.sample();
            // Only profile-bound windows render the status bar; the Settings
            // window has no metrics consumer, so skip it rather than waking its
            // webview every 1.5s to deserialize-and-drop the payload.
            let emit_result = app.emit_filter("app-metrics", &metrics, |target| match target {
                EventTarget::Window { label }
                | EventTarget::Webview { label }
                | EventTarget::WebviewWindow { label }
                | EventTarget::AnyLabel { label } => is_profile_window_label(label),
                _ => true,
            });
            if emit_result.is_err() {
                // No receivers / invalid handle — the app is shutting down.
                break;
            }
        }
    });
}
