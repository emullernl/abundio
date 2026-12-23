//! Saving an **Environment Bundle** of a Workspace on a **Host** as a `.env`
//! file on this computer (ADR-0048).
//!
//! The Host decrypts and renders the text (`env_export_text`), this module
//! writes the file, and the Window only ever sees the path. That is the whole
//! promise: the text is not wiped from every buffer it passed through on the
//! way (`Zeroizing` below clears only the last copy).

use serde_json::Value;
use tauri::{AppHandle, Window};
use zeroize::Zeroizing;

use crate::error::AbundioError;
use crate::host_router::CallError;

/// Write what the Host answered to `path`, owner-only. Nothing is made or
/// changed here when the Host refused or could not be reached.
fn save_answer(answer: Result<Value, CallError>, path: String) -> Result<String, AbundioError> {
    let text = match answer.map_err(crate::host_commands::remote_error)? {
        Value::String(text) => Zeroizing::new(text),
        _ => return Err(AbundioError::InvalidOperation("the Host did not send the .env text".into())),
    };
    crate::env_vars::write_secret_file(&path, text.as_bytes())?;
    Ok(path)
}

/// Export one Bundle of a Workspace on `host_id` to `path` on this computer.
/// `host_id` is a Joined profile's Host or the Window's own.
#[tauri::command]
pub async fn env_export_to_local_path(
    app: AppHandle,
    window: Window,
    workspace_id: String,
    bundle: String,
    workspace_name: String,
    path: String,
    host_id: String,
) -> Result<String, AbundioError> {
    let router = crate::host_commands::router(&app);
    let label = window.label().to_string();
    // The Host's answer and the disk are waited for off the async runtime.
    tauri::async_runtime::spawn_blocking(move || {
        let args = serde_json::json!({
            "workspaceId": workspace_id, "bundle": bundle, "workspaceName": workspace_name,
        });
        save_answer(router.call_on(&host_id, &label, "env_export_text", args), path)
    })
    .await
    .map_err(|e| AbundioError::InvalidOperation(e.to_string()))?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_hosts_text_is_written_here_and_only_the_path_comes_back() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("prod.env").to_str().unwrap().to_string();
        let back = save_answer(Ok(Value::String("KEY=\"v\"\n".into())), path.clone()).unwrap();
        assert_eq!(back, path);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "KEY=\"v\"\n");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        }
    }

    #[test]
    fn a_host_that_fails_or_is_away_changes_nothing_here() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("prod.env");
        std::fs::write(&path, "old").unwrap();
        for (answer, words) in [
            (Err(CallError::NotConnected("box".into())), "not connected to box"),
            (Err(CallError::ConnectionLost), "connection to the Host was lost"),
            (Err(CallError::Failed(Value::String("Cannot export prod".into()))), "Cannot export prod"),
            (Ok(Value::Null), "did not send"),
        ] {
            let e = save_answer(answer, path.to_str().unwrap().into()).unwrap_err().to_string();
            assert!(e.contains(words), "{e}");
            assert_eq!(std::fs::read_to_string(&path).unwrap(), "old");
        }
    }
}
