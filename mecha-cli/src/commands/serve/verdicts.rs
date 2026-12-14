//! The picture cards' verdicts (IMAGE-LEARNING-DESIGN.md §4, step 1): what
//! the owner did with a picture, recorded as one line of
//! `~/.mecha/imagelearn/events.jsonl` (`mecha_core::imagelearn`), and the
//! tap standing on each picture a page is showing.
//!
//! **Nothing here decides who may record.** The two chats hand over their
//! workspace and the witness that the chat is kept (`chat::verdict_target`,
//! `PersonaChats::verdict_target`); an incognito chat cannot produce one, so
//! it is refused before this module is reached. And nothing here opens a
//! path: a picture is built by `imagelearn::Picture::open`, through the
//! workspace's own jail, so a path that leaves the chat's workspace is the
//! same 404 as one that is missing.
//!
//! **The page reports the act; no model can.** There is no tool behind
//! these routes, and they sit behind the owner guard like every route here.
//! What the page may write is a closed set ([`Pressed`]). A Redraw is in
//! it since step 2 (IL10): the card asks the reason before it draws, so a
//! redraw can be told from "show me another", which it could not while the
//! button was Regenerate and recorded nothing. The page reports a redraw
//! once the chat took its turn; nothing here draws. A pick's share is set
//! here, never read from the page: a page's pick is the owner's own, and
//! the uniform holdout is drawn by the harness (§6.1).

use axum::extract::{Path as UrlPath, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use mecha_core::imagelearn::{
    Act, Event, Kept, Kind, NotRecorded, Picture, Reason, Share, Store, Thumb,
};
use mecha_core::workspace_files::WorkspaceFiles;
use serde::Deserialize;
use std::path::PathBuf;

type St = State<super::WebState>;

/// The most versions a pick may name beside its winner: a card's versions
/// are a handful, and each is read whole.
const MAX_BESIDE: usize = 32;
/// Why a verdicted picture was not kept, as the answer says it: the pin
/// budget was full, or the line is a development run's and pins nothing.
/// The page words each (`verdict.js`'s `UNKEPT`, read by a test here).
const UNKEPT_BUDGET: &str = "budget";
const UNKEPT_NOT_OWNER_USE: &str = "not_owner_use";

/// The most pictures one question about standing taps may name.
const MAX_ASKED: usize = 1000;

/// What a page may record. Closed, and narrower than [`Kind`]: nothing
/// unknown, and nothing the harness alone decides.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Pressed {
    Up,
    Down,
    Clear,
    Continue,
    Edit,
    Download,
    Save,
    Pick,
    /// Redraw: the version showing, drawn again. With a fault or no reason
    /// it lost to the next; with `another` it is no verdict.
    Redraw,
}

impl Pressed {
    fn kind(self) -> Kind {
        match self {
            Pressed::Up => Kind::Up,
            Pressed::Down => Kind::Down,
            Pressed::Clear => Kind::Clear,
            Pressed::Continue => Kind::Continue,
            Pressed::Edit => Kind::Edit,
            Pressed::Download => Kind::Download,
            Pressed::Save => Kind::Save,
            Pressed::Pick => Kind::Pick,
            Pressed::Redraw => Kind::Redraw,
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActBody {
    /// The picture, workspace-relative, as the card names it.
    path: String,
    kind: Pressed,
    /// The fault chip after a 👎, or a Redraw's reason (a fault, or
    /// `another`).
    #[serde(default)]
    reason: Option<Reason>,
    /// For a pick: the versions the card showed beside this one.
    #[serde(default)]
    beside: Vec<String>,
    /// A locked persona's token; the assistant's chat has none.
    #[serde(default)]
    unlock: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TapsBody {
    /// The pictures the page is showing.
    paths: Vec<String>,
    #[serde(default)]
    unlock: Option<String>,
}

/// POST /api/chat/{key}/picture/act — record what the owner did with a
/// picture of the assistant's chat.
pub async fn act(
    State(state): St,
    UrlPath(key): UrlPath<String>,
    Json(body): Json<ActBody>,
) -> Response {
    if !super::chat::valid_key(&key) {
        return (StatusCode::BAD_REQUEST, "bad session key\n").into_response();
    }
    match super::chat::verdict_target(&state, &key).await {
        Ok(target) => record(target, body).await,
        Err(response) => *response,
    }
}

/// POST /api/persona-chat/{key}/picture/act — the same, for a persona chat.
pub async fn persona_act(
    State(state): St,
    UrlPath(key): UrlPath<String>,
    Json(body): Json<ActBody>,
) -> Response {
    let chat = match super::chat::chat_state(&state) {
        Ok(c) => c.clone(),
        Err(response) => return response,
    };
    match chat
        .personas
        .verdict_target(&state.library, &key, body.unlock.as_deref())
        .await
    {
        Ok(target) => record(target, body).await,
        Err(refusal) => refusal.into_response(),
    }
}

/// POST /api/chat/{key}/picture/taps — the tap standing on each picture the
/// page shows. A POST because the question is a list of paths; it writes
/// nothing.
pub async fn taps(
    State(state): St,
    UrlPath(key): UrlPath<String>,
    Json(body): Json<TapsBody>,
) -> Response {
    if !super::chat::valid_key(&key) {
        return (StatusCode::BAD_REQUEST, "bad session key\n").into_response();
    }
    match super::chat::verdict_target(&state, &key).await {
        Ok(target) => standing(target, body.paths).await,
        Err(response) => *response,
    }
}

/// POST /api/persona-chat/{key}/picture/taps — the same, for a persona chat.
pub async fn persona_taps(
    State(state): St,
    UrlPath(key): UrlPath<String>,
    Json(body): Json<TapsBody>,
) -> Response {
    let chat = match super::chat::chat_state(&state) {
        Ok(c) => c.clone(),
        Err(response) => return response,
    };
    match chat
        .personas
        .verdict_target(&state.library, &key, body.unlock.as_deref())
        .await
    {
        Ok(target) => standing(target, body.paths).await,
        Err(refusal) => refusal.into_response(),
    }
}

/// How one request ended, short of a line written.
enum Stopped {
    /// No such picture in this chat's workspace: missing, outside it, or
    /// not a picture. One answer for all three, as `files::serve` gives.
    NoPicture,
    /// The closed rules refused the act.
    Refused(String),
    Failed(String),
}

impl IntoResponse for Stopped {
    fn into_response(self) -> Response {
        match self {
            Stopped::NoPicture => (StatusCode::NOT_FOUND, "no such picture\n").into_response(),
            Stopped::Refused(why) => (StatusCode::BAD_REQUEST, format!("{why}\n")).into_response(),
            Stopped::Failed(why) => {
                (StatusCode::INTERNAL_SERVER_ERROR, format!("{why}\n")).into_response()
            }
        }
    }
}

fn failed(e: impl std::fmt::Display) -> Stopped {
    Stopped::Failed(format!("the verdict was not recorded: {e:#}"))
}

async fn record((workspace, kept): (PathBuf, Kept), body: ActBody) -> Response {
    if body.beside.len() > MAX_BESIDE {
        return Stopped::Refused(format!(
            "a pick names at most {MAX_BESIDE} versions beside it"
        ))
        .into_response();
    }
    let done = tokio::task::spawn_blocking(move || write(&workspace, &kept, &body)).await;
    match done {
        Ok(Ok(event)) => Json(said(&event)).into_response(),
        Ok(Err(stopped)) => stopped.into_response(),
        Err(e) => failed(e).into_response(),
    }
}

fn write(workspace: &std::path::Path, kept: &Kept, body: &ActBody) -> Result<Event, Stopped> {
    // The owner's settings, read per request as the gate reads the switch:
    // a budget raised in the file holds for the next tap, with no restart.
    let settings = mecha_core::config::Config::load_global()
        .map_err(failed)?
        .image_learning;
    let home = mecha_core::work::mecha_home().map_err(failed)?;
    let files = WorkspaceFiles::open(workspace).map_err(|_| Stopped::NoPicture)?;
    let picture = Picture::open(&files, &body.path).map_err(|_| Stopped::NoPicture)?;
    let beside = body
        .beside
        .iter()
        .map(|p| Picture::open(&files, p).map_err(|_| Stopped::NoPicture))
        .collect::<Result<Vec<_>, _>>()?;
    let kind = body.kind.kind();
    let act = Act {
        kind,
        reason: body.reason,
        picture: &picture,
        losers: &beside,
        // The page's pick is the owner's own; no page says otherwise.
        share: (kind == Kind::Pick).then_some(Share::Owner),
    };
    Store::in_home(&home)
        .record(kept, &act, &settings, chrono::Utc::now())
        .map_err(|e| match e.downcast_ref::<NotRecorded>() {
            Some(NotRecorded(why)) => Stopped::Refused(why.clone()),
            None => failed(e),
        })
}

/// What the page is told of a line written: the tap that stands now, when
/// the act was a tap, and whether every picture it verdicts was kept. One
/// the pin budget refused is said, because its verdict can never be scored
/// (`doctor` counts them; the card says it at the moment it happens). So is
/// one a development run wrote: its line pins nothing (`Event::pins`), and
/// "kept" over a picture that is not on file would be the answer the budget
/// case exists to refuse (review of #988).
fn said(event: &Event) -> serde_json::Value {
    let unkept = if !event.carries_verdict() {
        None
    } else if !event.pins() {
        Some(UNKEPT_NOT_OWNER_USE)
    } else if !event.refused.is_empty() {
        Some(UNKEPT_BUDGET)
    } else {
        None
    };
    let mut out = serde_json::json!({
        "recorded": true,
        "kept": unkept.is_none(),
    });
    if let Some(why) = unkept {
        out["unkept"] = serde_json::json!(why);
    }
    match event.kind {
        Kind::Up => out["tap"] = wire(Thumb::Up),
        Kind::Down => out["tap"] = wire(Thumb::Down(event.reason)),
        Kind::Clear => out["tap"] = serde_json::Value::Null,
        _ => {}
    }
    out
}

fn wire(thumb: Thumb) -> serde_json::Value {
    match thumb {
        Thumb::Up => serde_json::json!({ "tap": "up" }),
        Thumb::Down(None) => serde_json::json!({ "tap": "down" }),
        Thumb::Down(Some(reason)) => serde_json::json!({ "tap": "down", "reason": reason }),
    }
}

async fn standing((workspace, kept): (PathBuf, Kept), paths: Vec<String>) -> Response {
    if paths.len() > MAX_ASKED {
        return Stopped::Refused(format!("at most {MAX_ASKED} pictures a question"))
            .into_response();
    }
    let read = tokio::task::spawn_blocking(move || {
        let home = mecha_core::work::mecha_home()?;
        let files = WorkspaceFiles::open(&workspace)?;
        Store::in_home(&home).taps_shown(&kept, &files, &paths)
    })
    .await;
    match read {
        Ok(Ok(taps)) => {
            let taps: serde_json::Map<String, serde_json::Value> =
                taps.into_iter().map(|(path, t)| (path, wire(t))).collect();
            Json(serde_json::json!({ "taps": taps })).into_response()
        }
        // An unreadable store is said, never shown as no taps.
        Ok(Err(e)) => {
            Stopped::Failed(format!("the verdicts could not be read: {e:#}")).into_response()
        }
        Err(e) => Stopped::Failed(format!("the verdicts could not be read: {e}")).into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mecha_core::imagelearn::{Surface, EVENTS};

    struct Chat {
        state: super::super::WebState,
        key: String,
        session: String,
        workspace: PathBuf,
        // Last: the home is this test's until the chat is done with it.
        home: crate::testenv::HomeGuard,
    }

    /// A kept chat with two pictures in its workspace, a file that is not
    /// one, and a real picture just outside it.
    async fn chat(tag: &str) -> Chat {
        // These tests assert what the owner's own tap answers and pins. CI's
        // second leg exports `MECHA_SESSION_KIND=test`, under which the
        // session below is a development run that pins nothing: a race on
        // the one latch per test binary, not a certain red (review of #1006).
        mecha_core::session::ignore_kind_env_for_tests();
        let home = crate::testenv::HomeGuard::new(tag);
        let chat = super::super::chat::test_chat();
        let key = "main".to_string();
        let session = super::super::chat::test_open_session(&chat, &key).await;
        let mut state = super::super::tests::test_state();
        state.chat = Some(chat);
        let workspace = super::super::chat::attachment_workspace(&state, &key, false)
            .await
            .unwrap();
        std::fs::create_dir_all(workspace.join("images")).unwrap();
        std::fs::write(workspace.join("images/a.png"), b"the first picture").unwrap();
        std::fs::write(workspace.join("images/b.png"), b"the second picture").unwrap();
        std::fs::write(workspace.join("notes.txt"), b"words").unwrap();
        std::fs::write(
            workspace.parent().unwrap().join("out.png"),
            b"not this chat's",
        )
        .unwrap();
        Chat {
            state,
            key,
            session,
            workspace,
            home,
        }
    }

    impl Chat {
        async fn act(&self, body: serde_json::Value) -> (StatusCode, serde_json::Value) {
            let body: ActBody = serde_json::from_value(body).unwrap();
            let r = act(
                State(self.state.clone()),
                UrlPath(self.key.clone()),
                Json(body),
            )
            .await;
            answer(r).await
        }

        async fn taps(&self, paths: &[&str]) -> serde_json::Value {
            let r = taps(
                State(self.state.clone()),
                UrlPath(self.key.clone()),
                Json(serde_json::from_value(serde_json::json!({ "paths": paths })).unwrap()),
            )
            .await;
            let (status, body) = answer(r).await;
            assert_eq!(status, StatusCode::OK, "{body}");
            body["taps"].clone()
        }

        fn lines(&self) -> Vec<Event> {
            Store::in_home(&self.home.dir).load().unwrap().events
        }
    }

    async fn answer(r: Response) -> (StatusCode, serde_json::Value) {
        let status = r.status();
        let bytes = axum::body::to_bytes(r.into_body(), 1 << 16).await.unwrap();
        let body = serde_json::from_slice(&bytes)
            .unwrap_or_else(|_| serde_json::json!(String::from_utf8_lossy(&bytes).trim()));
        (status, body)
    }

    /// A 👍, a 👎, the reason after it and a take-back each write a line
    /// for the chat's own session, and the card is told the tap that stands
    /// — on the answer, and again when a page loaded later asks.
    #[tokio::test]
    async fn a_tap_is_recorded_for_the_chat_and_the_last_one_stands() {
        let c = chat("verdict-taps").await;
        assert_eq!(
            c.taps(&["images/a.png", "images/b.png"]).await,
            serde_json::json!({})
        );
        assert!(
            !c.home.dir.join("imagelearn").exists(),
            "asking what stands writes nothing"
        );

        let (status, said) = c
            .act(serde_json::json!({ "path": "images/a.png", "kind": "up" }))
            .await;
        assert_eq!(status, StatusCode::OK, "{said}");
        assert_eq!(
            said,
            serde_json::json!({ "recorded": true, "kept": true, "tap": { "tap": "up" } })
        );
        let (_, said) = c
            .act(serde_json::json!({ "path": "images/b.png", "kind": "down" }))
            .await;
        assert_eq!(said["tap"], serde_json::json!({ "tap": "down" }));
        let (_, said) = c
            .act(
                serde_json::json!({ "path": "images/b.png", "kind": "down", "reason": "not_them" }),
            )
            .await;
        assert_eq!(
            said["tap"],
            serde_json::json!({ "tap": "down", "reason": "not_them" })
        );
        assert_eq!(
            c.taps(&[
                "images/a.png",
                "images/b.png",
                "images/gone.png",
                "../out.png"
            ])
            .await,
            serde_json::json!({
                "images/a.png": { "tap": "up" },
                "images/b.png": { "tap": "down", "reason": "not_them" },
            })
        );

        // Each verdicted picture is pinned by its bytes, in the home.
        let pin = |bytes: &[u8]| {
            c.home.dir.join(format!(
                "imagelearn/blobs/{}.png",
                mecha_core::imagelearn::sha_of(bytes)
            ))
        };
        assert_eq!(
            std::fs::read(pin(b"the first picture")).unwrap(),
            b"the first picture"
        );
        assert_eq!(
            std::fs::read(pin(b"the second picture")).unwrap(),
            b"the second picture"
        );

        let (_, said) = c
            .act(serde_json::json!({ "path": "images/a.png", "kind": "clear" }))
            .await;
        assert!(said["tap"].is_null() && said.get("tap").is_some(), "{said}");
        assert_eq!(
            c.taps(&["images/a.png"]).await,
            serde_json::json!({}),
            "a tap taken back does not stand"
        );

        let lines = c.lines();
        assert_eq!(lines.len(), 4);
        assert!(lines
            .iter()
            .all(|e| e.chat == c.session && e.surface == Surface::Chat && e.persona.is_none()));
        assert_eq!(
            lines.iter().map(|e| e.kind).collect::<Vec<_>>(),
            [Kind::Up, Kind::Down, Kind::Down, Kind::Clear]
        );
        assert_eq!(lines[2].reason, Some(Reason::NotThem));
        // The take-back gave its picture's bytes back; the other's stay.
        assert!(!pin(b"the first picture").exists());
        assert!(pin(b"the second picture").exists());
    }

    /// A Redraw (IL10) is the version showing losing to the next: recorded
    /// with its reason or with none, its picture kept to learn from, and no
    /// tap on the card. With `another` nothing was wrong: the line is
    /// written, it is no verdict, and it keeps no picture. A reason that is
    /// no chip is refused.
    #[tokio::test]
    async fn a_redraw_is_a_verdict_unless_nothing_was_wrong() {
        let c = chat("verdict-redraw").await;
        let pin = |bytes: &[u8]| {
            c.home
                .dir
                .join("imagelearn")
                .join(mecha_core::imagelearn::BLOBS)
                .join(format!("{}.png", mecha_core::imagelearn::sha_of(bytes)))
        };
        // `another` first, on its own picture: no verdict, no pin.
        let (status, said) = c
            .act(serde_json::json!({ "path": "images/b.png", "kind": "redraw", "reason": "another" }))
            .await;
        assert_eq!(status, StatusCode::OK, "{said}");
        assert_eq!(said, serde_json::json!({ "recorded": true, "kept": true }));
        assert!(
            !pin(b"the second picture").exists(),
            "`another` keeps nothing"
        );
        // A fault, and no reason at all: each a verdict, the picture kept.
        for body in [
            serde_json::json!({ "path": "images/a.png", "kind": "redraw", "reason": "extra_person" }),
            serde_json::json!({ "path": "images/a.png", "kind": "redraw" }),
        ] {
            let (status, said) = c.act(body.clone()).await;
            assert_eq!(status, StatusCode::OK, "{body}: {said}");
            assert_eq!(said, serde_json::json!({ "recorded": true, "kept": true }));
        }
        let lines = c.lines();
        assert_eq!(
            lines
                .iter()
                .map(|e| (e.kind, e.reason, e.carries_verdict()))
                .collect::<Vec<_>>(),
            [
                (Kind::Redraw, Some(Reason::Another), false),
                (Kind::Redraw, Some(Reason::ExtraPerson), true),
                (Kind::Redraw, None, true),
            ]
        );
        assert!(lines
            .iter()
            .all(|e| e.losers.is_empty() && e.share.is_none()));
        let a = lines[1].sha.clone();
        assert!(
            c.home
                .dir
                .join("imagelearn")
                .join(mecha_core::imagelearn::BLOBS)
                .join(format!("{a}.png"))
                .exists(),
            "a fault redraw keeps the picture it faulted"
        );
        // Never a tap: the card's thumbs stay as they were.
        assert_eq!(
            c.taps(&["images/a.png", "images/b.png"]).await,
            serde_json::json!({})
        );
        // A reason that is no chip, and losers a redraw does not name.
        for body in [
            serde_json::json!({ "path": "images/a.png", "kind": "redraw", "reason": "a new one" }),
            serde_json::json!({ "path": "images/a.png", "kind": "redraw", "beside": ["images/b.png"] }),
        ] {
            let (status, said) = c.act(body.clone()).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{body}: {said}");
        }
        assert_eq!(c.lines().len(), 3);
    }

    /// The acts a card reports beside its taps, and a pick: the version
    /// built on over the ones shown beside it, its share the owner's
    /// whatever the page says. None of them is a tap.
    #[tokio::test]
    async fn the_cards_other_acts_and_a_pick_are_recorded() {
        let c = chat("verdict-acts").await;
        for kind in ["continue", "edit", "download", "save"] {
            let (status, said) = c
                .act(serde_json::json!({ "path": "images/a.png", "kind": kind }))
                .await;
            assert_eq!(status, StatusCode::OK, "{kind}: {said}");
            assert!(said.get("tap").is_none(), "{kind} is no tap: {said}");
        }
        let (status, said) = c
            .act(serde_json::json!({
                "path": "images/a.png", "kind": "pick", "beside": ["images/b.png"],
            }))
            .await;
        assert_eq!(status, StatusCode::OK, "{said}");
        let lines = c.lines();
        assert_eq!(
            lines.iter().map(|e| e.kind).collect::<Vec<_>>(),
            [
                Kind::Continue,
                Kind::Edit,
                Kind::Download,
                Kind::Save,
                Kind::Pick
            ]
        );
        let pick = lines.last().unwrap();
        assert_eq!(pick.share, Some(Share::Owner));
        assert_eq!(
            pick.losers,
            [mecha_core::imagelearn::sha_of(b"the second picture")]
        );
        assert_eq!(
            c.taps(&["images/a.png", "images/b.png"]).await,
            serde_json::json!({})
        );
        // No page claims the holdout's share, or any field this door lacks.
        assert!(serde_json::from_value::<ActBody>(serde_json::json!({
            "path": "images/a.png", "kind": "pick", "beside": ["images/b.png"],
            "share": { "from": "uniform", "seed": 1 },
        }))
        .is_err());
    }

    /// What the door refuses writes nothing: a path out of the chat's
    /// workspace (a real picture sits there, so the 404 is containment),
    /// a file that is not a picture, and each act the closed rules refuse.
    #[tokio::test]
    async fn what_the_door_refuses_writes_nothing() {
        let c = chat("verdict-refused").await;
        assert!(c.workspace.parent().unwrap().join("out.png").is_file());
        for (body, status) in [
            (
                serde_json::json!({ "path": "../out.png", "kind": "up" }),
                StatusCode::NOT_FOUND,
            ),
            (
                serde_json::json!({ "path": "images/none.png", "kind": "up" }),
                StatusCode::NOT_FOUND,
            ),
            (
                serde_json::json!({ "path": "notes.txt", "kind": "up" }),
                StatusCode::NOT_FOUND,
            ),
            (
                serde_json::json!({ "path": "images/a.png", "kind": "pick", "beside": ["../out.png"] }),
                StatusCode::NOT_FOUND,
            ),
            (
                serde_json::json!({ "path": "images/a.png", "kind": "up", "reason": "look" }),
                StatusCode::BAD_REQUEST,
            ),
            (
                serde_json::json!({ "path": "images/a.png", "kind": "down", "reason": "another" }),
                StatusCode::BAD_REQUEST,
            ),
            (
                serde_json::json!({ "path": "images/a.png", "kind": "down", "reason": "a new one" }),
                StatusCode::BAD_REQUEST,
            ),
            (
                serde_json::json!({ "path": "images/a.png", "kind": "pick" }),
                StatusCode::BAD_REQUEST,
            ),
            (
                serde_json::json!({ "path": "images/a.png", "kind": "up", "beside": ["images/b.png"] }),
                StatusCode::BAD_REQUEST,
            ),
            (
                serde_json::json!({ "path": "images/a.png", "kind": "pick", "beside": ["images/a.png"] }),
                StatusCode::BAD_REQUEST,
            ),
        ] {
            let (got, said) = c.act(body.clone()).await;
            assert_eq!(got, status, "{body}: {said}");
        }
        for kind in ["unknown", "sheet_pick"] {
            assert!(
                serde_json::from_value::<ActBody>(
                    serde_json::json!({ "path": "images/a.png", "kind": kind })
                )
                .is_err(),
                "{kind}"
            );
        }
        // A chat this process does not hold, and a key that is none.
        let stranger = act(
            State(c.state.clone()),
            UrlPath("elsewhere".into()),
            Json(
                serde_json::from_value(serde_json::json!({ "path": "images/a.png", "kind": "up" }))
                    .unwrap(),
            ),
        )
        .await;
        assert_eq!(stranger.status(), StatusCode::NOT_FOUND);
        let bad = act(
            State(c.state.clone()),
            UrlPath("../main".into()),
            Json(
                serde_json::from_value(serde_json::json!({ "path": "images/a.png", "kind": "up" }))
                    .unwrap(),
            ),
        )
        .await;
        assert_eq!(bad.status(), StatusCode::BAD_REQUEST);
        assert!(
            !c.home.dir.join("imagelearn").join(EVENTS).exists(),
            "a refusal left a line"
        );
    }

    /// The page caps what it sends at the numbers this file refuses past,
    /// read from the page's own source: a card with more versions than the
    /// cap once sent them all and showed "not recorded", and a chat with
    /// more pictures than the other showed no standing thumbs at all
    /// (review of #988).
    #[test]
    fn the_page_s_caps_are_this_file_s() {
        let js = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../web/src/lib/verdict.js"),
        )
        .unwrap();
        let on_the_page = |name: &str| -> usize {
            let decl = format!("export const {name} = ");
            let at = js
                .find(&decl)
                .unwrap_or_else(|| panic!("{name} is in verdict.js"));
            let rest = &js[at + decl.len()..];
            rest[..rest.find(';').unwrap()].trim().parse().unwrap()
        };
        assert_eq!(on_the_page("MAX_BESIDE"), MAX_BESIDE);
        assert_eq!(on_the_page("MAX_ASKED"), MAX_ASKED);
        // The reasons a picture was not kept, likewise: one added here and
        // not worded on the page would be shown as a full budget.
        let decl = "export const UNKEPT = [";
        let at = js.find(decl).expect("UNKEPT is in verdict.js");
        let list = &js[at + decl.len()..];
        let worded: Vec<&str> = list[..list.find(']').unwrap()]
            .split(',')
            .map(|s| s.trim().trim_matches('\''))
            .filter(|s| !s.is_empty())
            .collect();
        assert_eq!(worded, [UNKEPT_BUDGET, UNKEPT_NOT_OWNER_USE]);
    }

    /// A line that pinned nothing is never said to be kept: a development
    /// run's verdict, and one the budget refused. An act that is no verdict
    /// has nothing to keep.
    #[test]
    fn a_verdict_that_kept_no_picture_says_so() {
        use mecha_core::session::SessionKind;
        let event = |kind: Kind, session_kind: Option<SessionKind>, refused: &[&str]| Event {
            sha: "a".repeat(64),
            surface: Surface::Chat,
            persona: None,
            chat: "c".into(),
            session_kind,
            kind,
            reason: None,
            losers: Vec::new(),
            share: None,
            refused: refused.iter().map(|s| s.to_string()).collect(),
            at: chrono::Utc::now(),
        };
        let owner = said(&event(Kind::Up, None, &[]));
        assert_eq!(owner["kept"], true);
        assert!(owner.get("unkept").is_none());
        let full = said(&event(Kind::Up, None, &["x"]));
        assert_eq!(
            (full["kept"].clone(), full["unkept"].clone()),
            (false.into(), "budget".into())
        );
        let test = said(&event(Kind::Up, Some(SessionKind::Test), &[]));
        assert_eq!(
            (test["kept"].clone(), test["unkept"].clone()),
            (false.into(), "not_owner_use".into())
        );
        // A take-back verdicts nothing, in any run.
        let cleared = said(&event(Kind::Clear, Some(SessionKind::Test), &[]));
        assert_eq!(cleared["kept"], true);
    }

    /// The chips the card offers after a 👎 are the store's faults, in its
    /// order, and never `another`, which is Redraw's (§4.1). The page keeps
    /// its own list (`web/src/lib/verdict.js`), so it is read here: a fault
    /// added to the closed set and not to the page would be one no owner
    /// could give, and one on the page alone would be refused at the door.
    #[test]
    fn the_cards_chips_are_the_stores_faults() {
        let js = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../web/src/lib/verdict.js"),
        )
        .unwrap();
        let start = js
            .find("export const FAULTS = [")
            .expect("FAULTS is in verdict.js");
        let block = &js[start..start + js[start..].find("];").unwrap()];
        let on_the_page: Vec<String> = block
            .lines()
            .filter_map(|l| l.trim().strip_prefix("['"))
            .filter_map(|l| l.split('\'').next())
            .map(str::to_string)
            .collect();
        let in_the_store: Vec<String> = Reason::FAULTS
            .iter()
            .map(|r| {
                serde_json::to_value(r)
                    .unwrap()
                    .as_str()
                    .unwrap()
                    .to_string()
            })
            .collect();
        assert_eq!(on_the_page, in_the_store);
    }

    /// The four routes are image learning's, so with it off each answers
    /// `feature_off` before a handler runs (`gate`).
    #[test]
    fn the_routes_belong_to_image_learning() {
        use super::super::gate::Owner;
        use mecha_core::feature::Feature;
        let (_, owners) = super::super::api().finish();
        for path in [
            "/api/chat/{key}/picture/act",
            "/api/chat/{key}/picture/taps",
            "/api/persona-chat/{key}/picture/act",
            "/api/persona-chat/{key}/picture/taps",
        ] {
            assert_eq!(
                owners.0.get(path),
                Some(&Owner::Of(Feature::ImageLearning)),
                "{path}"
            );
        }
        assert!(Feature::ImageLearning.gated());
    }
}
