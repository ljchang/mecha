//! The proposal stores on the phone: rule proposals, the
//! graph's entity proposals, and the follow-ups, scheduled jobs and browses
//! a conversation proposed.
//!
//! Five stores, one surface — `commands::review::review_source` is the table
//! and this file holds no list of its own, on the same argument the TUI's
//! generic review level is built on: five stores that answer `list --json`
//! and take `show` / `accept` / `reject` are the same review with different
//! nouns, and a copy per surface is a copy to keep correct.
//!
//! **Every read and every mutation is a child process** — the `/queues` and
//! `/tasks` rule. Nothing reachable from a browser that a script cannot do,
//! and for the graph's store that is not merely a convention: its verbs live
//! in `mecha-graph`, a different binary entirely.
//!
//! **A decision needs the thing itself in front of it.** `accept` and
//! `reject` take a `read` flag the page sets only from a `show` it actually
//! rendered — the outbox's rule, one queue over. Accepting a proposal off
//! a one-line title is the failure
//! this queue exists to prevent. The page greys the buttons; this refuses
//! them, because a greyed button is a suggestion and the store is where the
//! rule has to hold.

use axum::extract::{Path as UrlPath, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::{Deserialize, Serialize};

use crate::commands::review::{review_from_json, review_source, ReviewRow, ReviewSource};

type St = State<super::WebState>;

/// The stores this pane offers, and the queue name each one is keyed by.
///
/// The URL segment is short because it is a hash route a person can type
/// (`#review/rules`); the queue name is the one `collect_queues` emits and
/// the only key `review_source` knows. `graph shadow` is deliberately absent:
/// it has its own pane already, riding the sample deck's endpoints.
const STORES: [(&str, &str); 5] = [
    ("rules", "rule proposals"),
    ("entities", "graph entities"),
    ("followups", "follow-ups"),
    // Not `jobs`: that is the Tasks tab the accepted ones land in.
    ("proposedjobs", "proposed jobs"),
    ("browses", "proposed browses"),
];

pub(super) fn queue_of(store: &str) -> Option<&'static str> {
    STORES
        .iter()
        .find(|(k, _)| *k == store)
        .map(|(_, queue)| *queue)
}

/// Resolve a URL segment to the argv behind it, or the refusal a bad one
/// deserves. An unknown store is the caller's error and says so by name —
/// this is a hash route, so it is reachable by typing.
///
/// The refusal is boxed on `review.rs`'s rule: an axum `Response` is 128
/// bytes, and a `Result` whose error dwarfs its success value is paid for by
/// every call that never fails (`clippy::result_large_err`, which the CI
/// toolchain enforces).
fn source_of(store: &str) -> Result<(&'static str, ReviewSource), Box<Response>> {
    let queue = queue_of(store).ok_or_else(|| {
        let known: Vec<&str> = STORES.iter().map(|(k, _)| *k).collect();
        Box::new(
            (
                StatusCode::NOT_FOUND,
                format!(
                    "no proposal store named `{store}` (known: {})\n",
                    known.join(", ")
                ),
            )
                .into_response(),
        )
    })?;
    let src = review_source(queue).ok_or_else(|| {
        // Reachable only if the table and this list disagree — which is what
        // `every_store_the_web_offers_is_a_reviewable_queue` exists to catch
        // at build time. Say which one moved rather than 500ing anonymously.
        Box::new(
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("queue `{queue}` is no longer a reviewable-proposal store\n"),
            )
                .into_response(),
        )
    })?;
    Ok((queue, src))
}

/// Where `mecha-graph` lives, on `commands::review`'s rule: `$MECHA_GRAPH_BIN`
/// first, then the name on `PATH`, and never `mecha.toml`.
/// The budget for one child. Named rather than spelled inline because the
/// paragraph in [`run`] argues for a number, and an argument beside a literal
/// is two things that can disagree — which they promptly did: the prose said
/// 120 and the call said 60 for a whole commit, and the reviewer trusted the
/// prose, as a reader should.
///
/// Matches `board.rs::graph_verb` and `verb_output` deliberately: `graph_verb`
/// reaches the *same* `mecha-graph` merge from the entity page, and a merge
/// that succeeds from one surface and reports a timeout from the other is the
/// worst answer available on the one store whose verb has no undo.
const VERB_TIMEOUT_SECS: u64 = 120;

fn graph_bin() -> String {
    std::env::var("MECHA_GRAPH_BIN").unwrap_or_else(|_| "mecha-graph".into())
}

/// Run the store's own binary and hand back stdout, or the response the
/// failure deserves.
///
/// A missing `mecha-graph` answers **503 with the variable that fixes it**,
/// not a 500 and not an empty list: this pane's whole reason for existing is
/// that a queue grew unnoticed, and a reader that rendered its own inability
/// to look as "nothing waiting" would reproduce exactly that.
///
/// Boxed for the same reason [`source_of`] is, and this one is why the rule
/// is written down: an `async fn` hides the `Result` inside a future, so the
/// 1.97 clippy on this box saw nothing while CI's 1.98 failed the build on
/// it. That drift is closed — `rust-toolchain.toml` pins the one Rust both
/// build with — so a local `RUSTFLAGS="-D warnings" cargo clippy --workspace
/// --all-targets --all-features` is CI's lint.
async fn run(src: &ReviewSource, argv: &[String]) -> Result<String, Box<Response>> {
    run_with_edit(src, argv, None).await
}

async fn run_with_edit(
    src: &ReviewSource,
    argv: &[String],
    edit: Option<serde_json::Value>,
) -> Result<String, Box<Response>> {
    let bin = if src.graph {
        std::path::PathBuf::from(graph_bin())
    } else {
        super::json_child_exe()
    };
    let mut cmd = tokio::process::Command::new(&bin);
    if let Some(dir) = super::child_cwd() {
        cmd.current_dir(dir);
    }
    let out = match tokio::time::timeout(std::time::Duration::from_secs(VERB_TIMEOUT_SECS), async {
        cmd.args(argv);
        let Some(edit) = edit else {
            return cmd.output().await;
        };
        // Owner text and program may contain private data. Never put
        // either on the process command line.
        use std::process::Stdio;
        use tokio::io::AsyncWriteExt;
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        if let Some(mut stdin) = child.stdin.take() {
            if let Err(e) = stdin.write_all(edit.to_string().as_bytes()).await {
                // The child exited before reading. Its stderr says why.
                if e.kind() != std::io::ErrorKind::BrokenPipe {
                    return Err(e);
                }
            }
        }
        child.wait_with_output().await
    })
    .await
    {
        // Dropping `output()` does NOT kill the child — `tokio::process`
        // sets no `kill_on_drop` — so the verb behind this is still
        // running, and for `entities` it can be a merge with no undo.
        // Reporting a bare timeout invites the owner to accept again
        // something that has already applied. Say what is actually known,
        // the way `board.rs::graph_verb` does over the same child. The
        // budget matches it and `verb_output` too: 120s, because the
        // slowest work on this surface lives here.
        Err(_) => {
            return Err(Box::new(
                (
                    StatusCode::GATEWAY_TIMEOUT,
                    "the verb is still running — it was not cancelled, and it may yet \
                         finish. Re-open this queue to see what actually happened before \
                         deciding it again.\n",
                )
                    .into_response(),
            ))
        }
        Ok(Err(e)) if e.kind() == std::io::ErrorKind::NotFound && src.graph => {
            let bin = graph_bin();
            return Err(Box::new(
                (
                    StatusCode::SERVICE_UNAVAILABLE,
                    format!(
                        "`{bin}` not found — install mecha-graph, or set MECHA_GRAPH_BIN \
                         to its path. The other stores work without it.\n"
                    ),
                )
                    .into_response(),
            ));
        }
        Ok(Err(e)) => {
            return Err(Box::new(
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    format!("spawning: {e:#}\n"),
                )
                    .into_response(),
            ))
        }
        Ok(Ok(out)) => out,
    };
    if out.status.success() {
        return Ok(String::from_utf8_lossy(&out.stdout).to_string());
    }
    // The reason may be on either stream — `mecha-graph` reports per-item
    // failures on stdout and exits non-zero, which is how `bind 2951` came to
    // report "failed" while stdout held the whole answer.
    let stderr = String::from_utf8_lossy(&out.stderr);
    let stdout = String::from_utf8_lossy(&out.stdout);
    let reason = stderr
        .trim()
        .lines()
        .next()
        .filter(|l| !l.trim().is_empty())
        .or_else(|| stdout.trim().lines().last())
        .unwrap_or("failed")
        .to_string();
    Err(Box::new(
        (StatusCode::CONFLICT, format!("{reason}\n")).into_response(),
    ))
}

#[derive(Serialize)]
struct StoreRow {
    store: &'static str,
    /// The store's own word for what it holds ("rule proposals").
    label: String,
    /// `None` when the store could not be read — a dash on the chip, never a
    /// zero. "Nothing waiting" and "could not look" are opposite findings.
    depth: Option<usize>,
    detail: String,
    oldest: Option<String>,
    /// The verb that opens this store in a terminal, kept on the surface so
    /// the phone never becomes the only way to reach it.
    opens: String,
}

/// GET /api/proposals — the four stores and what each is holding, off one
/// `mecha review queues --json`, so the chips carry counts before anything is
/// opened. The depths are the home page's own, from the same reader.
pub async fn stores(State(state): St) -> Response {
    let queues = match super::review::self_json(&state, &["review", "queues", "--json"]).await {
        Ok(v) => v,
        Err(e) => {
            return (StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}\n")).into_response();
        }
    };
    let rows: Vec<StoreRow> = STORES
        .iter()
        .filter_map(|(store, queue)| {
            let src = review_source(queue)?;
            let q = queues
                .as_array()?
                .iter()
                .find(|q| q["queue"].as_str() == Some(queue));
            Some(StoreRow {
                store,
                label: src.label,
                // `as_u64` on a JSON null is None, which is the dash the
                // command already meant by it — a missing row is the same
                // finding as an unreadable store, not an empty one.
                depth: q.and_then(|q| q["depth"].as_u64()).map(|n| n as usize),
                detail: q
                    .and_then(|q| q["detail"].as_str())
                    .unwrap_or("")
                    .to_string(),
                oldest: q.and_then(|q| q["oldest"].as_str()).map(str::to_string),
                opens: q
                    .and_then(|q| q["opens"].as_str())
                    .unwrap_or("")
                    .to_string(),
            })
        })
        .collect();
    Json(rows).into_response()
}

#[derive(Serialize)]
struct Listing {
    label: String,
    rows: Vec<ReviewRow>,
}

/// GET /api/proposals/{store} — the store's pending items, normalized by the
/// one parser all four stores share.
pub async fn list(State(_state): St, UrlPath(store): UrlPath<String>) -> Response {
    let (_, src) = match source_of(&store) {
        Ok(v) => v,
        Err(r) => return *r,
    };
    let raw = match run(&src, &src.list).await {
        Ok(t) => t,
        Err(r) => return *r,
    };
    match review_from_json(&raw) {
        Ok(rows) => Json(Listing {
            label: src.label,
            rows,
        })
        .into_response(),
        Err(e) => (
            StatusCode::BAD_GATEWAY,
            format!("reading `{}`: {e:#}\n", src.list.join(" ")),
        )
            .into_response(),
    }
}

#[derive(Serialize)]
struct Detail {
    text: String,
}

/// GET /api/proposals/{store}/{id} — the whole item as its own verb renders
/// it: prediction, rationale, and the evidence the diagnostician saw. Text
/// rather than fields, because `show` is the store's account of itself and a
/// second renderer here would be a second thing to keep true.
pub async fn detail(
    State(_state): St,
    UrlPath((store, id)): UrlPath<(String, String)>,
) -> Response {
    card(&store, id).await
}

async fn card(store: &str, id: String) -> Response {
    let (_, src) = match source_of(store) {
        Ok(v) => v,
        Err(r) => return *r,
    };
    let mut argv = src.show.clone();
    // A card that says more than the text does asks for it as fields.
    let fields = matches!(store, "proposedjobs" | "browses");
    if fields {
        argv.push("--json".into());
    }
    // The id is a URL path segment, so it is caller-controlled text, and
    // without the separator `GET /api/proposals/rules/--help` runs
    // `mecha proposals show --help`, exits 0, and renders clap's help as the
    // proposal. Every other child spawn on this surface already separates —
    // the "these ids come from the store" assumption stops holding the moment
    // one arrives from a URL instead.
    argv.push("--".into());
    argv.push(id);
    match run(&src, &argv).await {
        Ok(text) if fields => match serde_json::from_str::<serde_json::Value>(&text) {
            Ok(card) => Json(card).into_response(),
            Err(_) => (StatusCode::BAD_GATEWAY, "Could not read the proposal.").into_response(),
        },
        Ok(text) => Json(Detail { text }).into_response(),
        Err(r) => *r,
    }
}

/// Did the graph's own report say the item was not decided, on a run that
/// still exited 0?
///
/// `mecha-graph`'s `proposals accept` applies first and decides second, on
/// purpose — "a proposal marked accepted whose repair then failed is a lie
/// the queue keeps telling". But its failure arms `println!` and fall
/// through, so the process exits 0 and every exit-code check calls it a
/// success. The web surface then toasts the child's own line — which reads
/// `#125: NOT applied — …` — as if it were the report of a success, closes
/// the detail, and shows the item still sitting in the reloaded list.
///
/// So the markers are read rather than the status. Coupled to another
/// binary's wording deliberately and narrowly: these two strings are the
/// whole of its error vocabulary here, `graph_failure_markers_match_the_
/// graphs_own_arms` pins them, and a marker that stops matching fails
/// closed the safe way — back to trusting the exit code, which is where
/// every other store already is.
fn graph_item_failed(out: &str) -> Option<&str> {
    out.lines()
        .map(str::trim)
        .find(|l| l.contains("NOT applied") || l.contains("no such proposal"))
}

#[derive(Deserialize)]
pub struct DecideBody {
    #[serde(default)]
    pub reason: String,
    /// The page rendered this item's `show` before offering the buttons.
    /// Sent explicitly rather than inferred from a prior GET: a session that
    /// merely *could* have read it is not one that did, and the store is
    /// where "read before you decide" has to hold — a greyed button is only
    /// a suggestion.
    #[serde(default)]
    pub read: bool,
    pub edit: Option<serde_json::Value>,
}

/// Flags must precede `--`, which protects the id supplied in the URL.
fn decide_argv(src: &ReviewSource, id: &str, accepting: bool, reason: &str) -> Vec<String> {
    let mut argv = if accepting {
        src.accept.clone()
    } else {
        src.reject.clone()
    };
    let reason = reason.trim();
    if !accepting && !src.graph && !reason.is_empty() {
        argv.push("--reason".into());
        argv.push(reason.to_string());
    }
    argv.push("--".into()); // caller-controlled, exactly as in `detail`
    argv.push(id.to_string());
    argv
}

async fn decide(store: &str, id: &str, accepting: bool, body: DecideBody) -> Response {
    let (_, src) = match source_of(store) {
        Ok(v) => v,
        Err(r) => return *r,
    };
    if !body.read {
        return (
            StatusCode::BAD_REQUEST,
            "read the item before deciding it — GET this id first\n",
        )
            .into_response();
    }
    let mut argv = decide_argv(&src, id, accepting, &body.reason);
    if body.edit.is_some() {
        if !accepting || store != "proposedjobs" {
            return (StatusCode::BAD_REQUEST, "Edits need a job acceptance.").into_response();
        }
        argv.insert(src.accept.len(), "--edit-stdin".into());
    } else if accepting && store == "proposedjobs" {
        // Older cards did not display addresses. Check under the same
        // proposal lock as the decision, even for an unedited acceptance.
        argv.insert(src.accept.len(), "--without-address".into());
    }
    match run_with_edit(&src, &argv, body.edit).await {
        // A zero exit is not the graph's answer — see `graph_item_failed`.
        // Checked before the success shape is built, so a refusal can never
        // be dressed as one.
        Ok(out) => match graph_item_failed(&out).filter(|_| src.graph) {
            Some(line) => (StatusCode::CONFLICT, format!("{line}\n")).into_response(),
            // The child's own first line, never a sentence composed here: an
            // accept can *apply* something — an override layer entry, a merge
            // — and what it did is the child's to report.
            None => Json(serde_json::json!({
                "ok": true,
                "output": out.trim(),
                "said": out.trim().lines().next().unwrap_or("").to_string(),
            }))
            .into_response(),
        },
        Err(r) => *r,
    }
}

/// POST /api/proposals/{store}/{id}/accept
pub async fn accept(
    State(_state): St,
    UrlPath((store, id)): UrlPath<(String, String)>,
    Json(body): Json<DecideBody>,
) -> Response {
    decide(&store, &id, true, body).await
}

/// POST /api/proposals/{store}/{id}/reject
pub async fn reject(
    State(_state): St,
    UrlPath((store, id)): UrlPath<(String, String)>,
    Json(body): Json<DecideBody>,
) -> Response {
    decide(&store, &id, false, body).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn watch_edits_require_a_read_and_travel_on_stdin_only_for_job_acceptance() {
        use std::os::unix::fs::PermissionsExt;
        let home = crate::testenv::HomeGuard::new("edit-watch");
        let child = home.dir.join("verb");
        std::fs::write(
            &child,
            r#"#!/bin/sh
set -eu
if [ "$*" = "proposed-jobs reject -- --id" ]; then exit 0; fi
test "$*" = "proposed-jobs accept --edit-stdin -- --id"
cat > "$0.body"
echo 'Accepted.'
"#,
        )
        .unwrap();
        std::fs::set_permissions(&child, std::fs::Permissions::from_mode(0o700)).unwrap();
        let body = |read| DecideBody {
            read,
            reason: "no".into(),
            edit: Some(serde_json::json!({"program":"private"})),
        };
        super::super::review::JSON_CHILD_EXE
            .scope(child.clone(), async {
                for (store, accept, read) in [
                    ("proposedjobs", true, false),
                    ("proposedjobs", false, true),
                    ("rules", true, true),
                ] {
                    let res = decide(store, "--id", accept, body(read)).await;
                    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
                }
                for read in [false, true] {
                    let body = DecideBody {
                        read,
                        reason: "  ".into(),
                        edit: None,
                    };
                    let res = decide("proposedjobs", "--id", false, body).await;
                    assert_eq!(
                        res.status(),
                        if read {
                            StatusCode::OK
                        } else {
                            StatusCode::BAD_REQUEST
                        }
                    );
                }
                assert!(!child.with_extension("body").exists());
                let res = decide("proposedjobs", "--id", true, body(true)).await;
                assert_eq!(res.status(), StatusCode::OK);
            })
            .await;
        assert_eq!(
            std::fs::read_to_string(child.with_extension("body")).unwrap(),
            r#"{"program":"private"}"#
        );
    }

    /// Which site a browse would open is said beside its buttons, so the card
    /// brings it: only some of the callers that open one have the list's row.
    #[tokio::test]
    async fn a_browses_card_brings_its_site() {
        use std::os::unix::fs::PermissionsExt;
        let home = crate::testenv::HomeGuard::new("browse-card");
        let child = home.dir.join("verb");
        let script = "#!/bin/sh\ntest \"$*\" = 'browses show --json -- --id' && \
                      echo '{\"text\":\"words\",\"site\":\"acme\"}'\n";
        std::fs::write(&child, script).unwrap();
        std::fs::set_permissions(&child, std::fs::Permissions::from_mode(0o700)).unwrap();
        let shown = super::super::review::JSON_CHILD_EXE
            .scope(child, card("browses", "--id".into()))
            .await;
        let body = axum::body::to_bytes(shown.into_body(), 1 << 16).await;
        let shown: serde_json::Value = serde_json::from_slice(&body.unwrap()).unwrap();
        assert_eq!(shown["site"], "acme", "{shown}");
        assert_eq!(shown["text"], "words");
    }

    /// Every store this pane offers must still be a queue the backlog reports
    /// *and* a store `review_source` knows the verbs for. A renamed queue
    /// would otherwise leave the pane routing to a 500 — the same silent half
    /// the home page's `queueTargets` guard exists to catch, one layer down.
    #[test]
    fn every_store_the_web_offers_is_a_reviewable_queue() {
        let names: Vec<&str> = include_str!("../review.rs")
            .lines()
            .filter_map(|l| l.trim().strip_prefix("name: \""))
            .filter_map(|l| l.split_once('"'))
            .map(|(n, _)| n)
            .collect();
        assert!(
            names.contains(&"rule proposals"),
            "the queue-row extraction found {names:?} — did the rows move?"
        );
        for (store, queue) in STORES {
            assert!(
                names.contains(&queue),
                "the web offers store {store:?} for queue {queue:?}, which \
                 `collect_queues` no longer reports"
            );
            assert!(
                review_source(queue).is_some(),
                "queue {queue:?} has no argv in `review_source` — the pane \
                 would list it and then fail to open it"
            );
        }
    }

    /// The two strings `graph_item_failed` keys on are `mecha-graph`'s own
    /// error arms, quoted from its `ProposalAction::Accept` loop. If it ever
    /// rewords them this test still passes — nothing here can see that repo —
    /// so the value is the opposite direction: it pins OUR side, so a
    /// well-meant tidy of the markers cannot quietly restore the bug where a
    /// failed merge toasted as a success.
    #[test]
    fn graph_failure_markers_match_the_graphs_own_arms() {
        // Verbatim from `mecha-graph`'s accept loop.
        assert_eq!(
            graph_item_failed("#125: NOT applied — node 4021 has no such alias"),
            Some("#125: NOT applied — node 4021 has no such alias"),
        );
        assert_eq!(
            graph_item_failed("#900: no such proposal"),
            Some("#900: no such proposal"),
        );
        // A failure anywhere in a multi-item report is still a failure — the
        // first line being fine is what made this look like a success.
        assert_eq!(
            graph_item_failed("#1: merged 12 facts\n#2: NOT applied — busy"),
            Some("#2: NOT applied — busy"),
        );
        // And the success arms must not read as failures, or every decision
        // 409s and the queue cannot be worked at all.
        assert_eq!(graph_item_failed("#125: merged 12 facts, 3 aliases"), None);
        assert_eq!(graph_item_failed("#125: rejected"), None);
        assert_eq!(graph_item_failed(""), None);
    }

    /// The graph's `proposals list` defaults to `--limit 20` while the depth
    /// beside it counts every pending row, so an unlimited-looking call shows
    /// 20 of 45 and says nothing. Only the graph store needs it: the other
    /// two answer with their whole store.
    #[test]
    fn the_graph_listing_asks_for_more_than_the_default_twenty() {
        let src =
            review_source("graph entities").expect("the graph store must still be reviewable");
        let argv = src.list.join(" ");
        assert!(
            argv.contains("--limit"),
            "the graph listing must name a limit, or it silently takes 20: {argv}"
        );
        // Read back out of the argv rather than compared as a constant:
        // asserting on the const directly is a comparison the compiler folds,
        // which clippy calls out as an assertion with a constant value — and
        // it would also pass while the argv named something else entirely.
        let limit: usize = src
            .list
            .iter()
            .skip_while(|a| *a != "--limit")
            .nth(1)
            .and_then(|v| v.parse().ok())
            .expect("--limit must be followed by a number");
        assert!(
            limit > 20,
            "a limit at or under the verb's own default is ceremony around the same truncation"
        );
        for store in [
            "rule proposals",
            "follow-ups",
            "proposed jobs",
            "proposed browses",
        ] {
            let src = review_source(store).expect(store);
            assert!(
                !src.list.join(" ").contains("--limit"),
                "{store} takes no --limit; passing one would make the verb fail to parse"
            );
        }
    }

    /// Nothing after clap's `--` may look like a flag, or it is read as a
    /// positional and the verb refuses the whole call. This is the test the
    /// second wave did not have: the argv lived inside an async handler, no
    /// test in this module spawns a child, and so `--reason` sat after the
    /// separator through a fully green suite while every reject 400ed at the
    /// child. Asserting on the composed argv is what makes it reachable.
    #[test]
    fn no_flag_is_ever_pushed_after_the_separator() {
        for store in [
            "rule proposals",
            "graph entities",
            "follow-ups",
            "proposed jobs",
            "proposed browses",
        ] {
            let src = review_source(store).expect(store);
            for accepting in [true, false] {
                let argv = decide_argv(&src, "the-id", accepting, "because");
                let Some(sep) = argv.iter().position(|a| a == "--") else {
                    panic!("{store}: the separator must be present — the id comes from a URL");
                };
                assert_eq!(
                    sep,
                    argv.len() - 2,
                    "{store} (accepting={accepting}): `--` must be second-to-last so only \
                     the id follows it, got {argv:?}"
                );
                assert!(
                    !argv[sep + 1..].iter().any(|a| a.starts_with('-')),
                    "{store} (accepting={accepting}): {argv:?} puts a flag after `--`, which \
                     clap reads as an unexpected positional and refuses"
                );
            }
        }
    }

    #[test]
    fn a_reason_rides_ahead_of_the_separator_and_only_where_it_is_kept() {
        for store in [
            "rule proposals",
            "follow-ups",
            "proposed jobs",
            "proposed browses",
        ] {
            let src = review_source(store).expect(store);
            let blank = decide_argv(&src, "id", false, "  ");
            assert!(!blank.iter().any(|a| a == "--reason"));
            let argv = decide_argv(&src, "id", false, "the evidence does not support it");
            let at = argv.iter().position(|a| a == "--reason").expect(store);
            assert_eq!(argv[at + 1], "the evidence does not support it");
            assert!(
                at < argv.iter().position(|a| a == "--").unwrap(),
                "{argv:?}"
            );
        }
        let graph = review_source("graph entities").expect("graph entities");
        let argv = decide_argv(&graph, "125", false, "typed but not kept");
        assert!(
            !argv.iter().any(|a| a == "--reason"),
            "mecha-graph takes no --reason; passing one makes the verb refuse: {argv:?}"
        );
    }

    /// The pane's URL segments are what `Home.svelte` routes to and what
    /// `Review.svelte` names as panes, so a store added here without a pane
    /// is a card with a chevron that lands nowhere.
    #[test]
    fn every_store_has_a_pane_and_a_card_that_reaches_it() {
        let review = include_str!("../../../../web/src/lib/Review.svelte");
        let home = include_str!("../../../../web/src/lib/Home.svelte");
        for (store, queue) in STORES {
            assert!(
                review.contains(&format!("'{store}'")),
                "Review.svelte names no pane {store:?} — the hash route \
                 `#review/{store}` falls back to Results"
            );
            assert!(
                home.contains(&format!("'{queue}': 'review/{store}'")),
                "Home.svelte's queueTargets does not route {queue:?} to \
                 `review/{store}` — the card stays flat while the pane exists"
            );
        }
    }
}
