//! **Remote and container image hand-off**: an image pasted, dropped or
//! attached for an Agent that cannot reach this computer's clipboard or
//! files (a Workspace on a remote **Host**, or in a **Container workspace**).
//!
//! Here, on the computer the user works on, the image is read (the clipboard
//! or a dropped file) and prepared by the one rule all three gestures share:
//! PNG, longest side at most 4096 px, once more at 2048 px when over 25 MB,
//! refused when still over or empty. Then the Host saves it in its **Pasted
//! image cache** (`pasted_image_save`, `abundio_core::pasted_images`),
//! reached exactly as `host_call` reaches it, and the Window gets back only
//! the path the Agent sees and the **Paste tray** preview. The image bytes
//! never enter a webview.

use serde::Serialize;
use tauri::{AppHandle, Window};

use crate::clipboard_image::PastedImage;
use crate::error::AbundioError;
use crate::pasted_images::{coded, E_HOST, E_SAVE_FAILED, E_TOO_LARGE, E_UNREADABLE, MAX_BYTES};

/// A clipboard holding copied files: the Window refuses them with its own
/// message for a Prompt action (their local paths are no use to the Agent).
pub const E_FILES: &str = "E_PASTED_IMAGE_FILES";
/// A clipboard holding no image to hand off (text, or nothing).
pub const E_NO_IMAGE: &str = "E_PASTED_IMAGE_NO_IMAGE";

/// What the Window gets back.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Handoff {
    pub path: String,
    pub preview: PastedImage,
}

/// An image ready to send: the PNG and the tray preview built from it.
pub(crate) struct Prepared {
    pub png: Vec<u8>,
    pub preview: PastedImage,
}

/// The shared preparation rule.
pub(crate) fn prepare(img: &image::RgbaImage) -> Result<Prepared, AbundioError> {
    let (w, h) = img.dimensions();
    if w == 0 || h == 0 {
        return Err(coded(E_UNREADABLE, "the image is empty"));
    }
    let png = crate::prompt_attachments::png_within(img, MAX_BYTES).map_err(|e| coded(E_UNREADABLE, e))?;
    if png.is_empty() {
        return Err(coded(E_UNREADABLE, "the image is empty"));
    }
    if png.len() > MAX_BYTES {
        return Err(coded(E_TOO_LARGE, "the image is still larger than 25 MB after shrinking"));
    }
    let preview = crate::clipboard_image::pasted_image(img).map_err(|e| coded(E_UNREADABLE, e))?;
    Ok(Prepared { png, preview })
}

/// What the clipboard holds, as read on the clipboard thread.
pub(crate) enum Read {
    Files,
    Text,
    Image(arboard::ImageData<'static>),
    Nothing,
}

/// The clipboard rule (an image, no text, no copied files) applied to what
/// was read, then the preparation.
pub(crate) fn prepare_read(read: Read) -> Result<Prepared, AbundioError> {
    let (has_text, has_files) = (matches!(read, Read::Text), matches!(read, Read::Files));
    match read {
        Read::Image(data) if crate::clipboard_image::is_image_paste(has_text, has_files, true) => {
            let img = crate::prompt_attachments::rgba_image(data.width, data.height, data.bytes.into_owned())
                .map_err(|e| coded(E_UNREADABLE, e))?;
            prepare(&img)
        }
        Read::Files => Err(coded(E_FILES, "the clipboard holds copied files")),
        _ => Err(coded(E_NO_IMAGE, "there is no image on the clipboard")),
    }
}

/// A dropped file: one raster image, decoded with a bounded allocation.
pub(crate) fn prepare_file(path: &str) -> Result<Prepared, AbundioError> {
    if !std::path::Path::new(path).is_file() {
        return Err(coded(E_UNREADABLE, "the dropped file is not there"));
    }
    let img = crate::clipboard_image::decode_file_bounded(path).map_err(|e| coded(E_UNREADABLE, e))?;
    prepare(&img.to_rgba8())
}

/// Read the clipboard and nothing else (the main thread on macOS). Copied
/// files are asked first: Finder also puts a copied file's icon on the
/// clipboard as a picture.
fn read_clipboard() -> Result<Read, AbundioError> {
    let mut clipboard = crate::clipboard_image::open_clipboard()?;
    if clipboard.get().file_list().map(|f| !f.is_empty()).unwrap_or(false) {
        return Ok(Read::Files);
    }
    if clipboard.get_text().map(|t| !t.is_empty()).unwrap_or(false) {
        return Ok(Read::Text);
    }
    match clipboard.get_image() {
        Ok(data) => Ok(Read::Image(data)),
        Err(arboard::Error::ContentNotAvailable | arboard::Error::ConversionFailure) => Ok(Read::Nothing),
        Err(e) => Err(coded(E_UNREADABLE, format!("the clipboard could not be read: {e}"))),
    }
}

/// The Host's answer as the Window sees it: a coded error stays as it is; a
/// connection that is not there is the Host's fault; anything else is a
/// failed save. The raw text is kept after the code for the log only.
pub(crate) fn wrap_save_error(e: AbundioError) -> AbundioError {
    let text = e.to_string();
    if text.contains("E_PASTED_IMAGE_") {
        return e;
    }
    match e {
        AbundioError::Channel(why) => coded(E_HOST, why),
        other => coded(E_SAVE_FAILED, other),
    }
}

/// The answer of `pasted_image_save`: `{ path }`.
pub(crate) fn saved_path(v: &serde_json::Value) -> Result<String, AbundioError> {
    v.get("path")
        .and_then(serde_json::Value::as_str)
        .filter(|p| !p.is_empty())
        .map(str::to_string)
        .ok_or_else(|| coded(E_SAVE_FAILED, "the Host did not say where it saved the image"))
}

/// Hand one image to the Agent of `workspace_id`: read and prepare it here,
/// save it on that Workspace's Host (`host` as `host_call` takes it: none
/// for the Window's own backend, `local`, or a Joined Host's id), and
/// answer with the path there and the tray preview.
#[tauri::command]
pub async fn pasted_image_handoff(
    app: AppHandle,
    window: Window,
    workspace_id: String,
    host: Option<String>,
    source: String,
    path: Option<String>,
) -> Result<Handoff, AbundioError> {
    let prepared = match source.as_str() {
        "clipboard" => {
            let read = crate::clipboard_thread::on_clipboard_thread(&app, crate::clipboard_image::READ_WAIT, read_clipboard)
                .await
                .map_err(|e| if e.to_string().contains("E_PASTED_IMAGE_") { e } else { coded(E_UNREADABLE, e) })?;
            crate::clipboard_thread::off_main_thread(move || prepare_read(read)).await?
        }
        "path" => {
            let path = path.ok_or_else(|| coded(E_UNREADABLE, "no file was given"))?;
            crate::clipboard_thread::off_main_thread(move || prepare_file(&path)).await?
        }
        other => return Err(AbundioError::InvalidOperation(format!("unknown image source {other}"))),
    };
    let Prepared { png, preview } = prepared;
    let png_base64 = crate::clipboard_thread::off_main_thread(move || {
        use base64::Engine;
        Ok(base64::engine::general_purpose::STANDARD.encode(png))
    })
    .await?;
    let args = serde_json::json!({ "workspaceId": workspace_id, "png": png_base64 });
    let answer = crate::host_commands::host_call(app, window, "pasted_image_save".into(), args, host)
        .await
        .map_err(wrap_save_error)?;
    Ok(Handoff { path: saved_path(&answer)?, preview })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(w: usize, h: usize) -> arboard::ImageData<'static> {
        arboard::ImageData { width: w, height: h, bytes: std::borrow::Cow::Owned(vec![200; w * h * 4]) }
    }

    #[test]
    fn a_clipboard_image_alone_is_prepared_as_png_with_a_preview() {
        let p = prepare_read(Read::Image(image(3, 2))).unwrap();
        let back = image::load_from_memory_with_format(&p.png, image::ImageFormat::Png).unwrap();
        assert_eq!((back.width(), back.height()), (3, 2));
        assert_eq!((p.preview.width, p.preview.height), (3, 2));
    }

    #[test]
    fn copied_files_and_text_are_refused_with_their_codes() {
        assert!(prepare_read(Read::Files).err().unwrap().to_string().contains(E_FILES));
        assert!(prepare_read(Read::Text).err().unwrap().to_string().contains(E_NO_IMAGE));
        assert!(prepare_read(Read::Nothing).err().unwrap().to_string().contains(E_NO_IMAGE));
    }

    #[test]
    fn bad_pixels_are_unreadable() {
        let bad = arboard::ImageData { width: 4, height: 4, bytes: std::borrow::Cow::Owned(vec![0; 3]) };
        assert!(prepare_read(Read::Image(bad)).err().unwrap().to_string().contains(E_UNREADABLE));
        let empty = arboard::ImageData { width: 0, height: 0, bytes: std::borrow::Cow::Owned(vec![]) };
        assert!(prepare_read(Read::Image(empty)).err().unwrap().to_string().contains(E_UNREADABLE));
    }

    #[test]
    fn a_large_image_is_capped_at_4096() {
        let img = image::RgbaImage::new(6000, 3000);
        let p = prepare(&img).unwrap();
        let back = image::load_from_memory(&p.png).unwrap();
        assert_eq!((back.width(), back.height()), (4096, 2048));
        assert_eq!((p.preview.width, p.preview.height), (6000, 3000));
    }

    #[test]
    fn a_dropped_file_is_decoded_and_reencoded_as_png() {
        let dir = std::env::temp_dir().join(format!("abundio-handoff-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let jpg = dir.join("shot.jpg");
        image::DynamicImage::ImageRgb8(image::RgbImage::new(5, 4))
            .save_with_format(&jpg, image::ImageFormat::Jpeg)
            .unwrap();
        let p = prepare_file(jpg.to_str().unwrap()).unwrap();
        assert_eq!(image::guess_format(&p.png).unwrap(), image::ImageFormat::Png);
        let txt = dir.join("notes.txt");
        std::fs::write(&txt, "not an image").unwrap();
        assert!(prepare_file(txt.to_str().unwrap()).err().unwrap().to_string().contains(E_UNREADABLE));
        assert!(prepare_file(dir.join("gone.png").to_str().unwrap()).err().unwrap().to_string().contains(E_UNREADABLE));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn host_failures_keep_or_get_their_codes() {
        let coded_err = coded(crate::pasted_images::E_CONTAINER_NOT_READY, "stopped");
        assert!(wrap_save_error(coded_err).to_string().contains("E_PASTED_IMAGE_CONTAINER_NOT_READY"));
        // A remote Host's error string arrives wrapped once more.
        let remote = AbundioError::InvalidOperation("Invalid operation: E_PASTED_IMAGE_TOO_LARGE: big".into());
        assert!(wrap_save_error(remote).to_string().contains("E_PASTED_IMAGE_TOO_LARGE"));
        let gone = crate::host_commands::remote_error(crate::host_router::CallError::NotConnected("h".into()));
        assert!(wrap_save_error(gone).to_string().contains(E_HOST));
        let lost = crate::host_commands::remote_error(crate::host_router::CallError::ConnectionLost);
        assert!(wrap_save_error(lost).to_string().contains(E_HOST));
        let late = crate::host_commands::remote_error(crate::host_router::CallError::TimedOut);
        assert!(wrap_save_error(late).to_string().contains(E_HOST));
        let other = AbundioError::NotFound("no host command pasted_image_save".into());
        assert!(wrap_save_error(other).to_string().contains(E_SAVE_FAILED));
    }

    #[test]
    fn the_answer_must_name_a_path() {
        assert_eq!(saved_path(&serde_json::json!({ "path": "/h/x.png" })).unwrap(), "/h/x.png");
        assert!(saved_path(&serde_json::json!({})).is_err());
        assert!(saved_path(&serde_json::json!({ "path": "" })).is_err());
    }
}
