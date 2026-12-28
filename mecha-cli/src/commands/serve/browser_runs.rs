//! What each browse did, for the run card and the chat that asked
//! (`docs/BROWSER-DESIGN.md` §7), and the owner's hand on a running one.
//! The steps are [`mecha_core::browser::record`]'s, the live view
//! [`mecha_core::browser::control`]'s.
//!
//! Only the vault checks a passkey. A site
//! session's pictures are the vault's (V16), and are not in this store.
//!
//! Every word and picture here is a page's. The page shows them as text and
//! as an image, and nothing here answers with a type a browser would run.

use axum::extract::Path;
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;

use mecha_core::browser::control::{self, Request};
use mecha_core::browser::record;

fn root() -> anyhow::Result<std::path::PathBuf> {
    Ok(record::root_under(&mecha_core::work::mecha_home()?))
}

/// Off the executor: each answer reads a file a browse, and more.
async fn reading<T: Send + 'static>(
    read: impl FnOnce(&std::path::Path) -> anyhow::Result<T> + Send + 'static,
) -> Result<T, Box<Response>> {
    tokio::task::spawn_blocking(move || read(&root()?))
        .await
        .map_err(anyhow::Error::from)
        .and_then(|r| r)
        .map_err(|e| {
            let said = format!("the browser's records could not be read: {e:#}");
            Box::new((StatusCode::INTERNAL_SERVER_ERROR, said).into_response())
        })
}

/// GET /api/browser-runs: every browse on record, newest first, without its
/// steps.
pub async fn list() -> Response {
    match reading(record::list).await {
        Ok((rows, unreadable)) => {
            Json(serde_json::json!({ "rows": rows, "unreadable": unreadable })).into_response()
        }
        Err(refused) => *refused,
    }
}

/// GET /api/browser-runs/{id}: one browse and its steps.
pub async fn show(Path(id): Path<String>) -> Response {
    match reading(move |root| record::read(root, &id)).await {
        Ok(Some((run, steps))) => {
            Json(serde_json::json!({ "run": run, "steps": steps })).into_response()
        }
        Ok(None) => (StatusCode::NOT_FOUND, "no such browse\n").into_response(),
        Err(refused) => *refused,
    }
}

/// GET /api/browser-runs/{id}/steps/{n}/picture: the page after step `n`.
pub async fn picture(Path((id, n)): Path<(String, u32)>) -> Response {
    match reading(move |root| Ok(record::shot(root, &id, n))).await {
        Ok(Some(jpeg)) => (
            [
                (header::CONTENT_TYPE, "image/jpeg"),
                (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
                (header::CACHE_CONTROL, "private, no-store"),
            ],
            jpeg,
        )
            .into_response(),
        Ok(None) => (StatusCode::NOT_FOUND, "no picture of that step\n").into_response(),
        Err(refused) => *refused,
    }
}

async fn asked(id: String, request: Request) -> Response {
    let of = id.clone();
    let dir = match reading(move |root| Ok(record::dir_of(root, &of))).await {
        Ok(Some(dir)) => dir,
        Ok(None) => return (StatusCode::NOT_FOUND, "no such browse\n").into_response(),
        Err(refused) => return *refused,
    };
    match control::ask(&dir, &request).await {
        Ok(Some(reply)) => ([(header::CACHE_CONTROL, "no-store")], Json(reply)).into_response(),
        // On record a moment before it listens. The page stops asking at
        // "ended", so that is said only of one that has.
        Ok(None) => match reading(move |root| record::read(root, &id)).await {
            Ok(Some((run, _))) if run.running => (
                StatusCode::SERVICE_UNAVAILABLE,
                "this browse has no live view yet\n",
            )
                .into_response(),
            Ok(_) => (StatusCode::GONE, "this browse has ended\n").into_response(),
            Err(refused) => *refused,
        },
        Err(e) => (StatusCode::BAD_GATEWAY, format!("{e:#}\n")).into_response(),
    }
}

/// GET /api/browser-runs/{id}/live: the page now. 410 once the browse ended,
/// 503 while it runs and does not answer.
pub async fn live(Path(id): Path<String>) -> Response {
    asked(id, Request::Look).await
}

/// POST /api/browser-runs/{id}/live: pause, take, act or resume. A request
/// with the app's header, like every mutation, and never a socket.
pub async fn act(Path(id): Path<String>, Json(request): Json<Request>) -> Response {
    asked(id, request).await
}

async fn relay(id: String, reply: Option<serde_json::Value>) -> Response {
    let record = reading(move |root| record::read(root, &id)).await;
    let site = match record {
        Ok(Some((run, _))) if run.running && run.run.waiting => run.run.site,
        _ => None,
    };
    let Some(site) = site else {
        return StatusCode::GONE.into_response();
    };
    let Ok(config) = mecha_core::config::Config::load_global() else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    match mecha_core::tool::browse_site::held(&config, &site, reply).await {
        Ok(card) => Json(card).into_response(),
        Err(e) if e.contains("took too long") || e.contains("time ran out") => {
            StatusCode::REQUEST_TIMEOUT.into_response()
        }
        Err(e) if e.contains("question ended") => StatusCode::GONE.into_response(),
        Err(_) => StatusCode::BAD_GATEWAY.into_response(),
    }
}

pub async fn held(Path(id): Path<String>) -> Response {
    ([(header::CACHE_CONTROL, "no-store")], relay(id, None).await).into_response()
}

pub async fn answer(
    Path(id): Path<String>,
    reply: Result<Json<serde_json::Value>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let said = match reply {
        Ok(Json(answer)) => relay(id, Some(answer)).await,
        Err(_) => StatusCode::BAD_REQUEST.into_response(),
    };
    ([(header::CACHE_CONTROL, "no-store")], said).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use mecha_core::browser::record::{Recorder, Step};

    async fn body(r: Response) -> Vec<u8> {
        axum::body::to_bytes(r.into_body(), 1 << 20)
            .await
            .unwrap()
            .to_vec()
    }

    #[tokio::test]
    async fn a_failed_steps_picture_is_served_as_a_picture_and_nothing_else() {
        let _home = crate::testenv::HomeGuard::new("browser-runs");
        // A home with none is an empty list, and is not given a store.
        let v: serde_json::Value = serde_json::from_slice(&body(list().await).await).unwrap();
        assert_eq!(v["rows"].as_array().unwrap().len(), 0);
        assert!(!root().unwrap().exists());

        let recorder =
            Recorder::start(&root().unwrap(), "s-1", None, "a task", chrono::Utc::now()).unwrap();
        let failed = Step {
            action: "click".into(),
            error: Some("no such button".into()),
            ..Step::default()
        };
        recorder.step(failed, Some(b"<script>"));
        let v: serde_json::Value = serde_json::from_slice(&body(list().await).await).unwrap();
        let row = &v["rows"][0];
        assert_eq!(
            (row["running"].as_bool(), row["failed"].as_u64()),
            (Some(true), Some(1))
        );
        assert_eq!(row["session_id"], "s-1");
        let id = row["id"].as_str().unwrap().to_string();
        let v: serde_json::Value =
            serde_json::from_slice(&body(show(Path(id.clone())).await).await).unwrap();
        assert_eq!(v["steps"][0]["error"], "no such button");

        let shown = picture(Path((id.clone(), 1))).await;
        assert_eq!(shown.headers()[header::CONTENT_TYPE], "image/jpeg");
        assert_eq!(shown.headers()[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
        assert_eq!(body(shown).await, b"<script>");
        // Running and not listening yet is not ended; ended is.
        let absent = held(Path(id.clone())).await;
        assert_eq!(absent.status(), StatusCode::GONE);
        assert_eq!(absent.headers()[header::CACHE_CONTROL], "no-store");
        let early = live(Path(id.clone())).await;
        assert_eq!(early.status(), StatusCode::SERVICE_UNAVAILABLE);
        drop(recorder);
        assert_eq!(live(Path(id.clone())).await.status(), StatusCode::GONE);
        assert_eq!(picture(Path((id, 2))).await.status(), StatusCode::NOT_FOUND);
        let up = picture(Path(("..".into(), 1))).await;
        assert_eq!(up.status(), StatusCode::NOT_FOUND);
    }
}
