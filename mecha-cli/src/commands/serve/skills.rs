//! Settings → Skills: the owner's skill store and the drafts waiting beside
//! it, from a browser.
//!
//! **Routes only, and every one is the owner's.** A skill is the owner's
//! own words, loaded with no taint (`mecha_core::skill`), and that argument
//! holds only while the owner is who puts a skill in the store. So nothing
//! here is a tool, nothing is registered on any registry, and no model can
//! reach a create, an install, an edit or a discard: each is a request from the
//! owner's page through the guard every `/api/settings/*` route sits
//! behind. The acts themselves live in `mecha_core::skill::owner`, whose
//! module doc holds their rules; this file is the wire.
//!
//! **The store is the global config's.** `[skills] dir` from the global
//! file, else `SkillStore::default_dir()`, and whether a run carries a
//! skill is `[skills] enabled/disabled` from the same file: what
//! `mecha skills` reports with no project layer.
//!
//! **Nothing here reloads a running agent.** A terminal run reads the store
//! when it starts. The web agent reads it when `mecha serve` builds it, so
//! an install or an edit reaches web chats after the next restart, and the
//! page says so.

use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use mecha_core::skill::owner::{self, Refusal, Shown};
use mecha_core::skill::{Skill, SkillStore};
use serde::Deserialize;
use std::path::PathBuf;

type St = State<super::WebState>;

/// The store, the drafts folder and the `[skills]` table, read per request:
/// the page describes the disk as it is now, never as it was at start.
struct Place {
    store: PathBuf,
    drafts: PathBuf,
    enabled: Vec<String>,
    disabled: Vec<String>,
}

#[allow(clippy::result_large_err)]
fn place() -> Result<Place, Response> {
    let fail = |e: anyhow::Error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("the skill store could not be found: {e:#}\n"),
        )
            .into_response()
    };
    let cfg = mecha_core::config::Config::load_global().map_err(fail)?;
    let store = match cfg.skills.dir.clone() {
        Some(dir) => dir,
        None => SkillStore::default_dir().map_err(fail)?,
    };
    Ok(Place {
        store,
        drafts: owner::drafts_dir().map_err(fail)?,
        enabled: cfg.skills.enabled,
        disabled: cfg.skills.disabled,
    })
}

fn refused(e: Refusal) -> Response {
    let status = match &e {
        Refusal::BadName(_) => StatusCode::BAD_REQUEST,
        Refusal::NotFound(_) => StatusCode::NOT_FOUND,
        Refusal::Conflict(_) => StatusCode::CONFLICT,
        Refusal::Invalid(_) => StatusCode::UNPROCESSABLE_ENTITY,
        Refusal::Io(_) => StatusCode::INTERNAL_SERVER_ERROR,
    };
    (status, format!("{e}\n")).into_response()
}

/// File reads and writes, off the executor (`board.rs` argues the rule).
async fn blocking(work: impl FnOnce() -> Response + Send + 'static) -> Response {
    match tokio::task::spawn_blocking(work).await {
        Ok(response) => response,
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("the skill store read did not finish: {e}\n"),
        )
            .into_response(),
    }
}

/// What a skill's frontmatter says, as the page shows it. One function for
/// an installed skill and a draft, so the two cannot describe one file
/// differently.
fn frontmatter_json(skill: &Skill) -> serde_json::Value {
    serde_json::json!({
        "name": skill.name,
        "description": skill.description,
        "triggers": skill.triggers,
        // `null` is "does not narrow"; a list is the whole surface while
        // the skill is loaded.
        "tools": skill.tools,
        // A request shown to a person, never a permission (`skill::Needs`).
        "needs": skill.needs.as_ref().map(|needs| serde_json::json!({
            "mode": needs.mode.map(super::chat::mode_wire),
            "folders": needs.folders.iter().map(|f| serde_json::json!({
                "path": f.path,
                "access": f.access.as_str(),
            })).collect::<Vec<_>>(),
        })),
    })
}

fn list_json(place: &Place) -> serde_json::Value {
    let (store, errors) = SkillStore::load(&place.store);
    let selected = store.select(&place.enabled, &place.disabled);
    let skills: Vec<_> = store
        .all()
        .iter()
        .map(|skill| {
            let (files, files_more) = owner::bundled_files(&skill.dir);
            let mut row = frontmatter_json(skill);
            if let Some(obj) = row.as_object_mut() {
                // Withheld rather than absent, as `mecha skills` lists it.
                obj.insert(
                    "carried".into(),
                    selected.iter().any(|s| s.name == skill.name).into(),
                );
                // A link out of the store loads, and is read and edited
                // where it lives: the page says so instead of offering to.
                obj.insert("linked".into(), owner::is_linked(&skill.dir).into());
                obj.insert(
                    "files".into(),
                    files
                        .iter()
                        .map(|f| serde_json::json!({ "path": f.path, "size": f.size }))
                        .collect(),
                );
                obj.insert("files_more".into(), files_more.into());
            }
            row
        })
        .collect();
    // Never dropped: a skill that failed to load looks exactly like one the
    // model chose not to use.
    let errors: Vec<_> = errors
        .iter()
        .map(|e| {
            serde_json::json!({
                "name": e.dir.file_name().map(|n| n.to_string_lossy()),
                "error": e.why,
                "linked": owner::is_linked(&e.dir),
                // A directory whose name is not a skill name cannot be
                // asked for by name, so the page offers no editor for it.
                "openable": e
                    .dir
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| mecha_core::skill::validate_name(n).is_ok()),
            })
        })
        .collect();
    // An unreadable drafts folder is said, never shown as no drafts.
    let (drafts, drafts_more, drafts_error) = match owner::list_drafts(&place.drafts, &place.store)
    {
        Ok((drafts, more)) => (drafts, more, None),
        Err(e) => (Vec::new(), false, Some(e.to_string())),
    };
    let drafts: Vec<_> = drafts
        .iter()
        .map(|d| {
            serde_json::json!({
                "name": d.name,
                "description": d.description,
                "problem": d.problem,
                "openable": d.openable,
                "files": d.files,
                "bytes": d.bytes,
            })
        })
        .collect();
    serde_json::json!({
        "dir": place.store,
        "drafts_dir": place.drafts,
        "skills": skills,
        "errors": errors,
        "drafts": drafts,
        "drafts_more": drafts_more,
        // The loader reads an unreadable store as an empty one. Said here,
        // so "no skills" on the page always means none.
        "dir_error": owner::store_problem(&place.store),
        "drafts_error": drafts_error,
        // What a new skill's editor opens on, and the line a create refuses
        // when it is still there.
        "placeholder_description": owner::PLACEHOLDER_DESCRIPTION,
        "limits": {
            "skill_md_bytes": owner::MAX_SKILL_MD_BYTES,
            "draft_files": owner::MAX_DRAFT_FILES,
            "draft_bytes": owner::MAX_DRAFT_BYTES,
            "shown_bytes": owner::MAX_SHOWN_BYTES,
        },
    })
}

/// GET /api/settings/skills — every installed skill, every skill that did
/// not load, and every draft.
pub async fn list(State(_state): St) -> Response {
    blocking(|| match place() {
        Ok(place) => Json(list_json(&place)).into_response(),
        Err(response) => response,
    })
    .await
}

#[derive(Deserialize)]
pub struct NameQuery {
    name: String,
}

/// GET /api/settings/skills/show?name= — one skill's `SKILL.md`, raw.
pub async fn show(State(_state): St, Query(q): Query<NameQuery>) -> Response {
    blocking(move || {
        let place = match place() {
            Ok(place) => place,
            Err(response) => return response,
        };
        match owner::read_skill_md(&place.store, &q.name) {
            Ok(text) => Json(serde_json::json!({
                "name": q.name,
                "raw": text.raw,
                "digest": text.digest,
                "problem": text.problem,
            }))
            .into_response(),
            Err(e) => refused(e),
        }
    })
    .await
}

#[derive(Deserialize)]
pub struct SaveBody {
    name: String,
    raw: String,
    /// The digest the editor read. Required: a save without one is refused
    /// before anything is looked up, as the charter's list save is.
    #[serde(default)]
    base: Option<String>,
}

/// POST /api/settings/skills/save — validate, then write, in that order.
pub async fn save(State(_state): St, Json(body): Json<SaveBody>) -> Response {
    let Some(base) = body.base.clone() else {
        return (
            StatusCode::BAD_REQUEST,
            "a save carries the `base` its page read\n",
        )
            .into_response();
    };
    blocking(move || {
        let place = match place() {
            Ok(place) => place,
            Err(response) => return response,
        };
        match owner::save_skill_md(&place.store, &body.name, &body.raw, &base) {
            Ok(skill) => Json(serde_json::json!({
                "ok": true,
                "saved": skill.name,
                "digest": owner::text_digest(body.raw.as_bytes()),
                "state": list_json(&place),
            }))
            .into_response(),
            Err(e) => refused(e),
        }
    })
    .await
}

/// GET /api/settings/skills/drafts/show?name= — one draft, whole: its
/// `SKILL.md`, and each bundled file's text, bounded.
pub async fn draft_show(State(_state): St, Query(q): Query<NameQuery>) -> Response {
    blocking(move || {
        let place = match place() {
            Ok(place) => place,
            Err(response) => return response,
        };
        let view = match owner::show_draft(&place.drafts, &place.store, &q.name) {
            Ok(view) => view,
            Err(e) => return refused(e),
        };
        let files: Vec<_> = view
            .files
            .iter()
            .map(|f| {
                let (shown, text) = match &f.shown {
                    Shown::Text(text) => ("text", Some(text)),
                    Shown::Cut(text) => ("cut", Some(text)),
                    Shown::Binary => ("binary", None),
                    Shown::NotShown => ("not_shown", None),
                };
                serde_json::json!({
                    "path": f.path,
                    "size": f.size,
                    "shown": shown,
                    "text": text,
                })
            })
            .collect();
        Json(serde_json::json!({
            "name": view.name,
            "raw": view.raw,
            "digest": view.digest,
            "skill": view.skill.as_ref().map(frontmatter_json),
            "problem": view.problem,
            "files": files,
        }))
        .into_response()
    })
    .await
}

#[derive(Deserialize)]
pub struct InstallBody {
    name: String,
    /// The digest the page showed: a yes to what was read.
    base: String,
}

/// POST /api/settings/skills/drafts/install — the owner's tap, and the only
/// way a draft becomes a skill.
pub async fn draft_install(State(_state): St, Json(body): Json<InstallBody>) -> Response {
    blocking(move || {
        let place = match place() {
            Ok(place) => place,
            Err(response) => return response,
        };
        match owner::install_draft(&place.drafts, &place.store, &body.name, &body.base) {
            Ok(done) => Json(serde_json::json!({
                "ok": true,
                "installed": done.skill.name,
                "draft_left": done.draft_left,
                "state": list_json(&place),
            }))
            .into_response(),
            Err(e) => refused(e),
        }
    })
    .await
}

#[derive(Deserialize)]
pub struct NameBody {
    name: String,
}

/// POST /api/settings/skills/drafts/discard — delete one draft.
pub async fn draft_discard(State(_state): St, Json(body): Json<NameBody>) -> Response {
    blocking(move || {
        let place = match place() {
            Ok(place) => place,
            Err(response) => return response,
        };
        match owner::discard_draft(&place.drafts, &body.name) {
            Ok(()) => Json(serde_json::json!({
                "ok": true,
                "discarded": body.name,
                "state": list_json(&place),
            }))
            .into_response(),
            Err(e) => refused(e),
        }
    })
    .await
}

#[derive(Deserialize)]
pub struct CreateBody {
    name: String,
    text: String,
}

/// POST /api/settings/skills/create — a new skill from text the owner
/// typed in the page. Validate, claim the name, then write.
pub async fn create(State(_state): St, Json(body): Json<CreateBody>) -> Response {
    blocking(move || {
        let place = match place() {
            Ok(place) => place,
            Err(response) => return response,
        };
        match owner::create_skill(&place.store, &body.name, &body.text) {
            Ok(skill) => Json(serde_json::json!({
                "ok": true,
                "created": skill.name,
                "state": list_json(&place),
            }))
            .into_response(),
            Err(e) => refused(e),
        }
    })
    .await
}

#[derive(Deserialize)]
pub struct DraftSaveBody {
    name: String,
    text: String,
    /// The whole-draft digest the page read. Required, as a save's is.
    #[serde(default)]
    base: Option<String>,
}

/// POST /api/settings/skills/drafts/save — an edit of a draft's
/// `SKILL.md`. Nothing is installed by it: the page reads the draft again
/// and an install carries the new digest.
pub async fn draft_save(State(_state): St, Json(body): Json<DraftSaveBody>) -> Response {
    let Some(base) = body.base.clone() else {
        return (
            StatusCode::BAD_REQUEST,
            "a draft save carries the `base` its page read\n",
        )
            .into_response();
    };
    blocking(move || {
        let place = match place() {
            Ok(place) => place,
            Err(response) => return response,
        };
        match owner::save_draft_md(&place.drafts, &body.name, &body.text, &base) {
            Ok(skill) => Json(serde_json::json!({
                "ok": true,
                "saved": skill.name,
                "state": list_json(&place),
            }))
            .into_response(),
            Err(e) => refused(e),
        }
    })
    .await
}
