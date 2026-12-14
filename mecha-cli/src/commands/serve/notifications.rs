//! The notification bell: what an unattended run needs the owner to hear,
//! on whatever page is open (`AUTOPILOT-DESIGN.md` §6).
//!
//! A reader of [`mecha_core::notification`], and the only one today. The
//! trigger daemon and a detached task run are other processes; they append
//! to the log, and this serves it three ways:
//!
//! - `GET /api/notifications` — the folded log, newest first.
//! - `POST /api/notifications/read` — one seen, or the bell cleared.
//! - `GET /api/notifications/events` — the same listing as server-sent
//!   events, again whenever the log grows. One stream per open page, held by
//!   the app's shell and not by any pane, which is what makes a notification
//!   independent of the page being looked at.
//!
//! **The stream watches the file, not a channel.** The writers are not this
//! process, so there is nothing in memory to subscribe to; the log's length
//! is the signal, read every [`WATCH`]. A length is enough because the log
//! only grows.

use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::Duration;

use axum::extract::Query;
use axum::http::StatusCode;
use axum::response::sse::{Event as SseEvent, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::Json;
use chrono::Utc;
use serde::Deserialize;
use tokio_util::sync::CancellationToken;

use mecha_core::notification::{Listing, NotificationStore};

/// How many the bell lists. The unread count is over the whole log.
const LIMIT: usize = 30;
const MAX_LIMIT: usize = 200;

/// How often a stream looks at the log's length.
const WATCH: Duration = Duration::from_secs(2);

/// What ends every open stream. Set once by `serve`, from the token its
/// graceful shutdown waits on: a stream is a response that never finishes,
/// and without this each open page would hold the shutdown to its drain
/// timeout. A static because the token is made after the router's state and
/// nothing else in a handler needs it; a process that never sets it (a
/// test's router) gets streams that end with their client.
static SHUTDOWN: OnceLock<CancellationToken> = OnceLock::new();

pub(super) fn end_streams_on(stop: CancellationToken) {
    let _ = SHUTDOWN.set(stop);
}

fn shutdown() -> CancellationToken {
    SHUTDOWN.get().cloned().unwrap_or_default()
}

/// The owner's store, as a reader: listing it creates nothing.
fn root() -> Result<PathBuf, String> {
    NotificationStore::default_root().map_err(|e| format!("{e:#}"))
}

fn read(root: PathBuf, limit: usize) -> Result<Listing, String> {
    NotificationStore::at(root)
        .list(limit)
        .map_err(|e| format!("{e:#}"))
}

/// A listing as the page takes it. An unreadable log is `error`, which the
/// bell shows as unknown: it must never read as "nothing waiting".
fn body(listing: Result<Listing, String>) -> serde_json::Value {
    match listing {
        // The listing as it serialises, so a field added to it reaches the
        // page without a second edit here.
        Ok(l) => serde_json::to_value(l)
            .unwrap_or_else(|e| serde_json::json!({ "error": format!("{e}") })),
        Err(e) => serde_json::json!({ "error": e }),
    }
}

#[derive(Debug, Deserialize)]
pub struct ListQuery {
    limit: Option<usize>,
}

/// GET /api/notifications
pub async fn list(Query(q): Query<ListQuery>) -> Response {
    let limit = q.limit.unwrap_or(LIMIT).clamp(1, MAX_LIMIT);
    let listing = tokio::task::spawn_blocking(move || read(root()?, limit))
        .await
        .unwrap_or_else(|e| Err(format!("reading the notification log: {e}")));
    Json(body(listing)).into_response()
}

#[derive(Debug, Deserialize)]
pub struct ReadBody {
    /// One notification, by id.
    id: Option<String>,
    /// Clear the bell.
    #[serde(default)]
    all: bool,
    /// With `all`: how many notifications the page had been shown
    /// (`posted` from its last listing). The clear covers those and not
    /// one that arrived between that listing and the click. Without it,
    /// every notification in the log now.
    posted: Option<usize>,
}

/// POST /api/notifications/read — `{id}` or `{all: true, posted: n}`.
pub async fn mark_read(Json(body): Json<ReadBody>) -> Response {
    let id = body
        .id
        .as_deref()
        .map(|id| id.trim().to_string())
        .filter(|id| !id.is_empty());
    if id.is_some() == body.all {
        return (
            StatusCode::BAD_REQUEST,
            "name one notification by id, or all of them, not both\n",
        )
            .into_response();
    }
    let written = tokio::task::spawn_blocking(move || -> Result<Listing, String> {
        let root = root()?;
        let store = NotificationStore::open(root.clone()).map_err(|e| format!("{e:#}"))?;
        let now = Utc::now();
        match &id {
            Some(id) => store.mark_read(id, now),
            None => {
                let posted = match body.posted {
                    Some(n) => n,
                    None => store.list(0).map_err(|e| format!("{e:#}"))?.posted,
                };
                store.mark_all_read(posted)
            }
        }
        .map_err(|e| format!("{e:#}"))?;
        read(root, LIMIT)
    })
    .await
    .unwrap_or_else(|e| Err(format!("writing the notification log: {e}")));
    match written {
        Ok(listing) => Json(self::body(Ok(listing))).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, format!("{e}\n")).into_response(),
    }
}

/// The log's length, or `None` when there is no log yet. An error reads as
/// a change, so the next listing reports it instead of the stream going
/// quiet over a store it cannot see.
fn length(root: &std::path::Path) -> Result<Option<u64>, ()> {
    match std::fs::metadata(NotificationStore::at(root).log_path()) {
        Ok(meta) => Ok(Some(meta.len())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err(()),
    }
}

/// Where a stream stands: the length it last reported at.
enum Seen {
    Nothing,
    At(Result<Option<u64>, ()>),
}

/// GET /api/notifications/events — the listing now, and again each time the
/// log grows.
pub async fn events() -> Response {
    let root = match root() {
        Ok(root) => root,
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, format!("{e}\n")).into_response(),
    };
    stream(root, shutdown(), WATCH)
}

fn stream(root: PathBuf, stop: CancellationToken, watch: Duration) -> Response {
    let stream = futures::stream::unfold(
        (root, stop, Seen::Nothing),
        move |(root, stop, seen)| async move {
            let mut seen = seen;
            loop {
                let now = {
                    let root = root.clone();
                    tokio::task::spawn_blocking(move || length(&root))
                        .await
                        .unwrap_or(Err(()))
                };
                let changed = match &seen {
                    Seen::Nothing => true,
                    // An error is reported once per stretch of errors, not
                    // on every look.
                    Seen::At(before) => *before != now,
                };
                if changed {
                    let listing = {
                        let root = root.clone();
                        tokio::task::spawn_blocking(move || read(root, LIMIT))
                            .await
                            .unwrap_or_else(|e| Err(format!("reading the notification log: {e}")))
                    };
                    let event = SseEvent::default().json_data(body(listing)).ok()?;
                    return Some((
                        Ok::<_, std::convert::Infallible>(event),
                        (root, stop, Seen::At(now)),
                    ));
                }
                seen = Seen::At(now);
                tokio::select! {
                    biased;
                    _ = stop.cancelled() => return None,
                    _ = tokio::time::sleep(watch) => {}
                }
            }
        },
    );
    Sse::new(stream)
        .keep_alive(KeepAlive::default())
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::StreamExt;
    use mecha_core::conclusion::Conclusion;
    use mecha_core::notification::{Notification, Source};

    /// A directory of its own, removed when it drops.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new() -> Self {
            static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
            let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "mecha-serve-notifications-{}-{n}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&dir);
            Scratch(dir)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn note(id: &str) -> Notification {
        Notification {
            id: id.into(),
            at: Utc::now(),
            source: Source::Schedule,
            name: "morning".into(),
            conclusion: Conclusion::Failed,
            session: None,
            question: None,
        }
    }

    /// The data lines of a stream's next event, parsed.
    async fn next_event(
        body: &mut (impl futures::Stream<Item = Result<axum::body::Bytes, axum::Error>> + Unpin),
    ) -> serde_json::Value {
        let mut text = String::new();
        loop {
            let chunk = tokio::time::timeout(Duration::from_secs(5), body.next())
                .await
                .expect("the stream said nothing for five seconds")
                .expect("the stream ended")
                .expect("a readable chunk");
            text.push_str(&String::from_utf8_lossy(&chunk));
            if let Some(data) = text
                .split("\n\n")
                .filter(|frame| frame.contains("data:"))
                .find_map(|frame| frame.lines().find_map(|l| l.strip_prefix("data:")))
            {
                if text.ends_with("\n\n") {
                    return serde_json::from_str(data.trim()).expect("an event is JSON");
                }
            }
        }
    }

    /// The reason the stream exists: a page that is not looking at any list
    /// hears about a notification another process wrote.
    #[tokio::test]
    async fn a_stream_says_what_is_there_then_what_another_writer_adds() {
        let dir = Scratch::new();
        let root = dir.0.join("notifications");
        let stop = CancellationToken::new();
        let response = stream(root.clone(), stop.clone(), Duration::from_millis(20));
        let mut body = response.into_body().into_data_stream();

        let first = next_event(&mut body).await;
        assert_eq!(first["unread"], 0, "{first}");
        assert_eq!(first["items"].as_array().unwrap().len(), 0);

        NotificationStore::open(&root)
            .unwrap()
            .post(&note("a"))
            .unwrap();
        let second = next_event(&mut body).await;
        assert_eq!(second["unread"], 1, "{second}");
        assert_eq!(second["items"][0]["id"], "a");
        assert_eq!(second["items"][0]["conclusion"], "failed");
        assert_eq!(second["items"][0]["read"], false);

        // Reading it is a line in the same log, so the stream says that too.
        NotificationStore::open(&root)
            .unwrap()
            .mark_read("a", Utc::now())
            .unwrap();
        let third = next_event(&mut body).await;
        assert_eq!(third["unread"], 0, "{third}");
        assert_eq!(third["items"][0]["read"], true);

        // Shutdown ends it, so an open page never holds the server.
        stop.cancel();
        let ended = tokio::time::timeout(Duration::from_secs(5), body.next())
            .await
            .expect("the stream outlived shutdown");
        assert!(ended.is_none(), "the stream ends at shutdown");
    }

    /// An unreadable log is an error on the page, never an empty bell.
    #[test]
    fn an_unreadable_log_is_an_error_and_never_nothing_waiting() {
        let dir = Scratch::new();
        let root = dir.0.join("notifications");
        // The log's path is a directory: present, and not readable as one.
        std::fs::create_dir_all(NotificationStore::at(&root).log_path()).unwrap();
        let shown = body(read(root, LIMIT));
        assert!(shown.get("error").is_some(), "{shown}");
        assert!(shown.get("unread").is_none(), "{shown}");
    }

    #[test]
    fn a_listing_carries_the_unread_count_and_the_unreadable_one() {
        let dir = Scratch::new();
        let root = dir.0.join("notifications");
        let store = NotificationStore::open(&root).unwrap();
        store.post(&note("a")).unwrap();
        store.post(&note("b")).unwrap();
        let shown = body(read(root, 1));
        assert_eq!(shown["items"].as_array().unwrap().len(), 1);
        assert_eq!(shown["unread"], 2);
        assert_eq!(shown["unreadable"], 0);
    }
}
