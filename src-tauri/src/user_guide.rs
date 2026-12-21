//! The **User guide** link (ADR-0083): Help ▸ Abundio Documentation and the
//! command palette's "Open Abundio Documentation" both open the guide on the website
//! in the system browser. The URL lives here only.

use crate::error::AbundioError;
use tauri::{AppHandle, Runtime};
use tauri_plugin_shell::ShellExt;

/// Where the website publishes the User guide (always the latest release's).
pub const DOCS_URL: &str = "https://emullernl.github.io/abundio/docs/";

/// Menu item id of Help ▸ Abundio Documentation.
pub const MENU_ID: &str = "open-docs";

/// Opens the User guide in the system browser. Called from the menu, which
/// works whichever window is focused, Settings and File windows included.
pub fn open<R: Runtime>(app: &AppHandle<R>) -> Result<(), AbundioError> {
    // `open` is deprecated in favour of the opener plugin, which the app does
    // not use; the frontend's `openExternal` goes through the same call.
    #[allow(deprecated)]
    app.shell()
        .open(DOCS_URL, None)
        .map_err(|e| AbundioError::InvalidOperation(format!("Could not open the documentation: {e}")))
}

/// The command palette's way in.
#[tauri::command]
pub fn open_docs(app: AppHandle) -> Result<(), AbundioError> {
    open(&app)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn docs_url_is_the_websites_guide() {
        assert!(DOCS_URL.starts_with("https://"));
        assert!(DOCS_URL.ends_with("/abundio/docs/"));
    }
}
