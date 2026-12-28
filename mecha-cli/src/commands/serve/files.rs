//! Phase 4's file half: uploads into the session jail's `inbox/`,
//! authenticated downloads out of the jail. The phone's camera roll is the
//! motivating case.
//!
//! Uploads follow the Slack door's shape: the original lands in
//! `<workspace>/inbox/`, the page names the path in the message text, and a
//! picture also rides on the turn as pixels for a model that can see
//! (`chat::attached_images`), which is what arms `private_data` — see
//! `ARCHITECTURE.md` §Images for why the path alone was not enough.
//!
//! Downloads prove containment the way every model-supplied path does:
//! canonicalize, require containment, then open canonical components through
//! held directory descriptors without following replacement symlinks.
//! Outside — or missing, or a symlink pointing out — is the same
//! 404, deliberately: an authenticated probe should not learn which failure
//! it hit.
//!
//! **Nothing but images is served with a renderable content type.** A file
//! in the jail is model-written, possibly from third-party content; HTML
//! served same-origin would run script with the owner's cookie-less auth
//! (the tailnet header) against this very API. So images get their real
//! type and everything else is `application/octet-stream` with an
//! attachment disposition — inert bytes the phone can save.

use axum::body::{Body, Bytes};
use axum::extract::{Path as UrlPath, Query, State};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use mecha_core::workspace_files::WorkspaceFiles;
use serde::Deserialize;
use tokio::io::AsyncReadExt;

type St = State<super::WebState>;

/// A filename from the phone, tamed to one path component
/// (`workspace_files::tame_filename`, the one rule every door that names a
/// file from outside shares), `upload` when nothing is left.
fn tame_filename(name: &str) -> String {
    mecha_core::workspace_files::tame_filename(name, "upload")
}

#[derive(Deserialize)]
pub struct UploadQuery {
    pub name: String,
}

/// POST /api/chat/{key}/upload?name= — raw bytes into the session jail's
/// `inbox/`. Returns the workspace-relative path the page announces in the
/// message. A name collision gets a numbered sibling rather than an
/// overwrite: two photos taken seconds apart share a camera name, and the
/// second must not silently replace the first under a prompt that already
/// names it.
pub async fn upload(
    State(state): St,
    UrlPath(key): UrlPath<String>,
    Query(q): Query<UploadQuery>,
    body: Bytes,
) -> Response {
    if !super::chat::valid_key(&key) {
        return (StatusCode::BAD_REQUEST, "bad session key\n").into_response();
    }
    if body.is_empty() {
        return (StatusCode::BAD_REQUEST, "empty upload\n").into_response();
    }
    let ws = match super::chat::attachment_workspace(&state, &key, true).await {
        Ok(ws) => ws,
        Err(response) => return *response,
    };
    store(ws, &q.name, body).await
}

/// Raw bytes into `<ws>/inbox/` under a tamed name, answered with the
/// workspace-relative path. Shared with the persona chat's door
/// (`persona_chat::upload`), which finds its workspace behind the lock.
pub(super) async fn store(ws: std::path::PathBuf, name: &str, body: Bytes) -> Response {
    if body.is_empty() {
        return (StatusCode::BAD_REQUEST, "empty upload\n").into_response();
    }
    let name = tame_filename(name);
    let bytes = body.len();
    let written =
        tokio::task::spawn_blocking(move || WorkspaceFiles::open(&ws)?.upload(&name, &body)).await;
    match written {
        Ok(Ok(path)) => Json(serde_json::json!({ "path": path, "bytes": bytes })).into_response(),
        Ok(Err(e)) => (StatusCode::CONFLICT, format!("cannot save upload: {e}\n")).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("upload failed: {e}\n"),
        )
            .into_response(),
    }
}

#[derive(Deserialize)]
pub struct DownloadQuery {
    pub path: String,
    pub report: Option<String>,
}

/// The types a browser may render inline. Images only: everything else in
/// the jail downloads as inert bytes (see the module header for why).
fn inline_image_type(path: &std::path::Path) -> Option<&'static str> {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .as_deref()
    {
        Some("png") => Some("image/png"),
        Some("jpg") | Some("jpeg") => Some("image/jpeg"),
        Some("gif") => Some("image/gif"),
        Some("webp") => Some("image/webp"),
        _ => None,
    }
}

/// GET /api/chat/{key}/file?path= — one file out of the session jail.
pub async fn download(
    State(state): St,
    UrlPath(key): UrlPath<String>,
    Query(q): Query<DownloadQuery>,
) -> Response {
    // Task runs have no live chat slot. Serve only the bound bytes.
    if let Some(session) = q.report {
        use mecha_core::work_brief::{Store, REPORT_FILE};
        if mecha_core::work::valid_producer(&key).is_err() || q.path != REPORT_FILE {
            return (StatusCode::BAD_REQUEST, "Invalid report path.").into_response();
        }
        let opened = tokio::task::spawn_blocking(move || {
            let store = Store::in_home(&mecha_core::work::mecha_home().ok()?);
            let item = store.for_run(&key, true, Some(&session)).ok()??;
            if item.deliverable_id.is_none()
                || item.deliverable_id != item.report_sha256
                || item.runs.last().is_none_or(|r| r.session_id != session)
            {
                return None;
            }
            store.report(&item).ok()
        })
        .await;
        return match opened {
            Ok(Some(bytes)) => stored(bytes, REPORT_FILE),
            _ => (StatusCode::NOT_FOUND, "No such report.").into_response(),
        };
    }
    if !super::chat::valid_key(&key) {
        return (StatusCode::BAD_REQUEST, "bad session key\n").into_response();
    }
    let ws = match super::chat::attachment_workspace(&state, &key, false).await {
        Ok(ws) => ws,
        Err(response) => return *response,
    };
    serve(ws, q.path).await
}

/// Bytes the caller already proved are ones it may hand out, served as a
/// file out of a chat's folder is ([`serve`]): a picture, judged by `name`,
/// with its own type so the page can show it, and anything else as inert
/// bytes to download. The page's viewer reads a PDF's bytes and paints
/// them itself; nothing here is given a type a browser opens as a document.
pub(super) fn stored(bytes: Vec<u8>, name: &str) -> Response {
    let leaf = tame_filename(name.rsplit('/').next().unwrap_or(name));
    let nosniff = (
        header::X_CONTENT_TYPE_OPTIONS,
        header::HeaderValue::from_static("nosniff"),
    );
    match inline_image_type(std::path::Path::new(&leaf)) {
        Some(mime) => {
            ([(header::CONTENT_TYPE, mime.to_string())], [nosniff], bytes).into_response()
        }
        None => (
            [
                (header::CONTENT_TYPE, "application/octet-stream".to_string()),
                (
                    header::CONTENT_DISPOSITION,
                    format!("attachment; filename=\"{leaf}\""),
                ),
            ],
            [nosniff],
            bytes,
        )
            .into_response(),
    }
}

/// A file the caller already proved is one it may hand out — a persona's
/// file found by name in its own listing — as an attachment of inert bytes
/// under a tamed name, streamed and bounded like `serve`. Never inline: a
/// paper is third-party content (see the module header).
pub(super) async fn attachment(path: std::path::PathBuf, name: &str) -> Response {
    let opened = tokio::task::spawn_blocking(move || {
        let file = std::fs::File::open(&path)?;
        let len = file.metadata()?.len();
        Ok::<_, std::io::Error>((file, len))
    })
    .await;
    let (file, len) = match opened {
        Ok(Ok(opened)) => opened,
        _ => return (StatusCode::NOT_FOUND, "no such file\n").into_response(),
    };
    let file = tokio::fs::File::from_std(file).take(len);
    let body = Body::from_stream(tokio_util::io::ReaderStream::new(file));
    let leaf = name.rsplit('/').next().unwrap_or(name);
    let mut response = (
        [
            (header::CONTENT_TYPE, "application/octet-stream".to_string()),
            (
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"{}\"", tame_filename(leaf)),
            ),
        ],
        body,
    )
        .into_response();
    response
        .headers_mut()
        .insert(header::CONTENT_LENGTH, len.into());
    response.headers_mut().insert(
        header::X_CONTENT_TYPE_OPTIONS,
        header::HeaderValue::from_static("nosniff"),
    );
    response
}

/// One file out of `ws`, images inline and everything else inert. Shared
/// with the persona chat's door (`persona_chat::download`).
pub(super) async fn serve(ws: std::path::PathBuf, path: String) -> Response {
    let opened = tokio::task::spawn_blocking(move || {
        let (file, target) = WorkspaceFiles::open(&ws)?.read(&path)?;
        let len = file.metadata()?.len();
        Ok::<_, std::io::Error>((file, target, len))
    })
    .await;
    let (file, target, len) = match opened {
        Ok(Ok(opened)) => opened,
        _ => return (StatusCode::NOT_FOUND, "no such file\n").into_response(),
    };
    // Bound reads to the opened file's size and let HTTP backpressure pull
    // each chunk. No whole-file buffer and no disk I/O on the runtime worker.
    let file = tokio::fs::File::from_std(file).take(len);
    let body = Body::from_stream(tokio_util::io::ReaderStream::new(file));

    let name = target
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("file");
    let name = tame_filename(name);
    let mut response = match inline_image_type(&target) {
        Some(mime) => ([(header::CONTENT_TYPE, mime.to_string())], body).into_response(),
        None => (
            [
                (header::CONTENT_TYPE, "application/octet-stream".to_string()),
                (
                    header::CONTENT_DISPOSITION,
                    format!("attachment; filename=\"{name}\""),
                ),
            ],
            body,
        )
            .into_response(),
    };
    response
        .headers_mut()
        .insert(header::CONTENT_LENGTH, len.into());
    response.headers_mut().insert(
        header::X_CONTENT_TYPE_OPTIONS,
        header::HeaderValue::from_static("nosniff"),
    );
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_filename_is_tamed_to_one_harmless_component() {
        assert_eq!(tame_filename("IMG_0231 (1).jpg"), "IMG_0231__1_.jpg");
        assert_eq!(tame_filename("../../etc/passwd"), "passwd");
        assert_eq!(tame_filename("..\\..\\evil.exe"), "evil.exe");
        assert_eq!(tame_filename(".bashrc"), "bashrc");
        assert_eq!(tame_filename("..."), "upload");
        assert_eq!(tame_filename(""), "upload");
        // A name that is nothing but separators cannot become an escape.
        assert_eq!(tame_filename("///"), "upload");
    }

    #[test]
    fn only_images_render_inline_everything_else_is_inert() {
        use std::path::Path;
        assert_eq!(
            inline_image_type(Path::new("a/shot.PNG")),
            Some("image/png")
        );
        // The load-bearing negatives: markup served same-origin would run
        // script with the owner's auth, so it must never carry its own type.
        for name in ["page.html", "img.svg", "doc.xml", "a.js", "x.pdf"] {
            assert_eq!(inline_image_type(Path::new(name)), None, "{name}");
        }
    }

    #[test]
    fn stored_bytes_are_a_picture_by_their_name_and_inert_otherwise() {
        let shown = stored(b"bytes".to_vec(), "scans/Receipt.PNG");
        assert_eq!(shown.status(), StatusCode::OK);
        assert_eq!(shown.headers()[header::CONTENT_TYPE], "image/png");
        assert!(shown.headers().get(header::CONTENT_DISPOSITION).is_none());
        assert_eq!(shown.headers()[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
        for name in ["receipt.pdf", "page.html", "drawing.svg", "x.png.html"] {
            let inert = stored(b"bytes".to_vec(), name);
            assert_eq!(
                inert.headers()[header::CONTENT_TYPE],
                "application/octet-stream",
                "{name}"
            );
            assert!(
                inert.headers()[header::CONTENT_DISPOSITION]
                    .to_str()
                    .unwrap()
                    .starts_with("attachment"),
                "{name}"
            );
            assert_eq!(inert.headers()[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
        }
    }
}
