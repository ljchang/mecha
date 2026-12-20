//! The notification bell: what an unattended run needs the owner to hear,
//! on whatever page is open (`AUTOPILOT-DESIGN.md` §6).
//!
//! A reader of [`mecha_core::notification`], and the only one today. The
//! trigger daemon, detached task runs and this server’s follow-up turns
//! append to the log. The server offers three routes.
//!
//! - `GET /api/notifications` — the folded log, newest first.
//! - `POST /api/notifications/read` — one seen, or the bell cleared.
//! - `GET /api/notifications/events` — the same listing as server-sent
//!   events, again when the log or quiet hours change. The shell holds one
//!   stream per page, so notifications reach every pane.
//!
//! Writers include other processes. Watch the file's identity and length
//! every [`WATCH`], since a cut or forget can replace it at the same size.

use std::os::unix::fs::MetadataExt;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use axum::extract::Query;
use axum::http::StatusCode;
use axum::response::sse::{Event as SseEvent, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use tokio_util::sync::CancellationToken;

use mecha_core::clock::{Clock, SystemClock};
use mecha_core::notification::{Listing, NotificationStore};
use mecha_core::workflow::WorkflowStore;

/// How many the bell lists. The unread count is over the whole log.
const LIMIT: usize = 30;
const MAX_LIMIT: usize = mecha_core::notification::HISTORY;

/// How often a stream checks the log's metadata and quiet hours.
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

fn quiet(clock: &dyn Clock) -> Result<bool, String> {
    WorkflowStore::default_store()
        .and_then(|store| store.policy_if_set())
        .map(|policy| policy.is_some_and(|p| p.quiet(clock.now())))
        .map_err(|e| format!("reading attention policy: {e:#}"))
}

fn read(root: PathBuf, limit: usize, quiet: bool) -> Result<Listing, String> {
    NotificationStore::at(root)
        .list_for_bell(limit, quiet)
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
    let listing = tokio::task::spawn_blocking(move || read(root()?, limit, quiet(&SystemClock)?))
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
        let now = SystemClock.now();
        match &id {
            Some(id) => store.mark_read(id, now),
            None => {
                // With no count from the page, everything the log holds
                // now; the store never clears past that.
                store.mark_all_read(body.posted.unwrap_or(usize::MAX))
            }
        }
        .map_err(|e| format!("{e:#}"))?;
        read(root, LIMIT, quiet(&SystemClock)?)
    })
    .await
    .unwrap_or_else(|e| Err(format!("writing the notification log: {e}")));
    match written {
        Ok(listing) => Json(self::body(Ok(listing))).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, format!("{e}\n")).into_response(),
    }
}

type Stamp = Result<Option<(u64, u64, i64, i64)>, ()>;

/// The file's identity, length and change time. An error reads as
/// a change, so the next listing reports it instead of the stream going
/// quiet over a store it cannot see.
fn stamp(path: &std::path::Path) -> Stamp {
    match std::fs::metadata(path) {
        Ok(meta) => Ok(Some((
            meta.ino(),
            meta.len(),
            meta.ctime(),
            meta.ctime_nsec(),
        ))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err(()),
    }
}

/// GET /api/notifications/events — also release waiting posts when hours
/// open, even on a morning when no writer touches the log.
pub async fn events() -> Response {
    let root = match root() {
        Ok(root) => root,
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, format!("{e}\n")).into_response(),
    };
    stream(root, shutdown(), WATCH, Arc::new(SystemClock))
}

fn stream(
    root: PathBuf,
    stop: CancellationToken,
    watch: Duration,
    clock: Arc<dyn Clock>,
) -> Response {
    let stream = futures::stream::unfold(
        (root, stop, clock, None),
        move |(root, stop, clock, seen)| async move {
            loop {
                let now = {
                    let root = root.clone();
                    let clock = clock.clone();
                    tokio::task::spawn_blocking(move || {
                        // QuestionStore publishes by rename, changing the directory
                        // even when no new notification line is written.
                        let questions = mecha_core::questions::QuestionStore::default_root()
                            .map(|dir| stamp(&dir))
                            .unwrap_or(Err(()));
                        (
                            (stamp(&NotificationStore::at(root).log_path()), questions),
                            quiet(clock.as_ref()),
                        )
                    })
                    .await
                    .unwrap_or_else(|e| {
                        (
                            (Err(()), Err(())),
                            Err(format!("checking notifications: {e}")),
                        )
                    })
                };
                if seen.as_ref() != Some(&now) {
                    let listing = {
                        let root = root.clone();
                        let quiet = now.1.clone();
                        tokio::task::spawn_blocking(move || read(root, LIMIT, quiet?))
                            .await
                            .unwrap_or_else(|e| Err(format!("reading the notification log: {e}")))
                    };
                    let event = SseEvent::default().json_data(body(listing)).ok()?;
                    return Some((
                        Ok::<_, std::convert::Infallible>(event),
                        (root, stop, clock, Some(now)),
                    ));
                }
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
    use mecha_core::notification::{Notification, Source, StartedBy};

    fn note(id: &str) -> Notification {
        Notification {
            id: id.into(),
            at: SystemClock.now(),
            source: Source::Schedule,
            started_by: StartedBy::Schedule,
            name: "morning".into(),
            conclusion: Conclusion::Failed,
            session: None,
            question: None,
            staged: false,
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
        let home = crate::testenv::HomeGuard::new("serve-notifications");
        let root = NotificationStore::root_under(&home.dir);
        let stop = CancellationToken::new();
        let response = stream(
            root.clone(),
            stop.clone(),
            Duration::from_millis(20),
            Arc::new(SystemClock),
        );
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

        // An atomic cut can replace the log at exactly its old length.
        let path = NotificationStore::at(&root).log_path();
        let replacement = path.with_extension("new");
        let line = std::fs::read_to_string(&path).unwrap();
        std::fs::write(&replacement, line.replace("\"a\"", "\"b\"")).unwrap();
        std::fs::rename(replacement, path).unwrap();
        assert_eq!(next_event(&mut body).await["items"][0]["id"], "b");

        // Reading it is a line in the same log, so the stream says that too.
        NotificationStore::open(&root)
            .unwrap()
            .mark_read("b", SystemClock.now())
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

    #[tokio::test]
    async fn dismissal_clears_only_its_own_alert_even_when_held_or_posted_late() {
        let home = crate::testenv::HomeGuard::new("bell-dismiss");
        let questions =
            mecha_core::questions::QuestionStore::open(home.dir.join("questions")).unwrap();
        let q = questions
            .park(
                "Which file?",
                vec![],
                "s",
                None,
                None,
                Default::default(),
                None,
            )
            .unwrap();
        let root = NotificationStore::root_under(&home.dir);
        let bell = NotificationStore::open(&root).unwrap();
        let mut ask = note("ask");
        ask.question = Some(q.id.clone());
        ask.session = Some("s".into());
        ask.conclusion = Conclusion::NeedsYou;
        bell.post(&ask).unwrap();
        bell.post(&Notification {
            id: "other".into(),
            question: None,
            ..ask.clone()
        })
        .unwrap();
        let mut body = stream(
            root,
            CancellationToken::new(),
            Duration::from_millis(10),
            Arc::new(SystemClock),
        )
        .into_body()
        .into_data_stream();
        // One alert can stand for a question and a staged draft; closing
        // the question leaves the draft's ring.
        bell.post(&Notification {
            id: "draft".into(),
            staged: true,
            ..ask.clone()
        })
        .unwrap();
        assert_eq!(next_event(&mut body).await["unread"], 3);
        questions.dismiss(&q.id).unwrap();
        assert_eq!(next_event(&mut body).await["unread"], 2);
        bell.post(&Notification {
            id: "late".into(),
            ..ask
        })
        .unwrap();
        let held = bell.list_for_bell(10, true).unwrap();
        assert_eq!(held.waiting, 2);
        assert_eq!(held.items.len(), 4);
        for item in held.items {
            let rings = matches!(item.notification.id.as_str(), "other" | "draft");
            assert_eq!(item.read, !rings, "{}", item.notification.id);
        }
    }

    #[tokio::test]
    async fn the_stream_releases_waiting_posts_without_a_write() {
        use mecha_core::clock::TestClock;
        use mecha_core::workflow::AttentionPolicy;
        let home = crate::testenv::HomeGuard::new("bell-hours");
        let root = NotificationStore::root_under(&home.dir);
        let store = NotificationStore::open(&root).unwrap();
        // Midnight UTC would be quiet under the digest default.
        let clock = Arc::new(TestClock::at("2026-03-08T00:00:00Z"));
        assert!(!quiet(clock.as_ref()).unwrap());
        let workflows = WorkflowStore::default_store().unwrap();
        workflows
            .set_policy(&AttentionPolicy {
                timezone: chrono_tz::America::New_York,
                ..Default::default()
            })
            .unwrap();
        // The clocks spring forward overnight. 08:00 local is 12:00 UTC.
        clock.set("2026-03-08T11:59:59Z".parse().unwrap());
        let mut read = note("read");
        read.at = clock.now() - chrono::Duration::minutes(1);
        store.post(&read).unwrap();
        store.mark_read("read", clock.now()).unwrap();
        let mut waiting = note("waiting");
        waiting.at = clock.now();
        store.post(&waiting).unwrap();
        let bytes = std::fs::read(store.log_path()).unwrap();
        let mut body = stream(
            root,
            CancellationToken::new(),
            Duration::from_millis(10),
            clock.clone(),
        )
        .into_body()
        .into_data_stream();
        let night = next_event(&mut body).await;
        assert_eq!(night["posted"], 2);
        assert_eq!(night["unread"], 0);
        assert_eq!(night["waiting"], 1);
        assert_eq!(night["items"][0]["held"], true);
        assert_eq!(night["items"][1]["held"], false);
        clock.advance(chrono::Duration::seconds(1));
        let day = next_event(&mut body).await;
        assert_eq!(day["unread"], 1);
        assert_eq!(day["waiting"], 0);
        assert_eq!(day["items"][0]["held"], false);
        clock.advance(chrono::Duration::hours(14));
        assert_eq!(next_event(&mut body).await["waiting"], 1);
        assert_eq!(std::fs::read(store.log_path()).unwrap(), bytes);
    }

    /// An unreadable log is an error on the page, never an empty bell.
    #[test]
    fn an_unreadable_log_is_an_error_and_never_nothing_waiting() {
        let dir = mecha_core::testdir::TestDir::new("serve-notifications");
        let root = NotificationStore::root_under(&dir);
        // The log's path is a directory: present, and not readable as one.
        std::fs::create_dir_all(NotificationStore::at(&root).log_path()).unwrap();
        let shown = body(read(root, LIMIT, false));
        assert!(shown.get("error").is_some(), "{shown}");
        assert!(shown.get("unread").is_none(), "{shown}");
    }

    #[test]
    fn a_listing_carries_the_unread_count_and_the_unreadable_one() {
        let dir = mecha_core::testdir::TestDir::new("serve-notifications");
        let root = NotificationStore::root_under(&dir);
        let store = NotificationStore::open(&root).unwrap();
        store.post(&note("a")).unwrap();
        store.post(&note("b")).unwrap();
        let shown = body(read(root, 1, false));
        assert_eq!(shown["items"].as_array().unwrap().len(), 1);
        assert_eq!(shown["unread"], 2);
        assert_eq!(shown["unreadable"], 0);
    }
}
