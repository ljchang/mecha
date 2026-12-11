//! Row 2a-2's acceptance through the real binary (`docs/APPRAISAL-WIRING-
//! DESIGN.md` I1, R18, R19, R25): `mecha distill` over fixture sessions
//! asks each session's appraisal in a follow-up turn on the episode call's
//! own conversation, and records it through the store's one door.
//!
//! - a clean session's appraisal is readable through the clean door, and a
//!   tainted one's is stored, labelled, and never served clean;
//! - a malformed reply stores nothing and is counted;
//! - a past clean appraisal of the same situation and goal reaches the next
//!   session's input, and a tainted one never does;
//! - the follow-up the server received opens with the episode call's bytes;
//! - a re-run does not append a second appraisal of any session, and pays
//!   no follow-up call for one already on record;
//! - `mecha sessions appraise <id>` shows the owner the prose with its
//!   taint label.
//!
//! No network and no real model: the provider is a loopback fixture that
//! keeps every request body, and the graph is `eval/fixtures/board_server.py`.
//! Fictional cast only.

use mecha_core::agent::Taint;
use mecha_core::appraisal_store::{AppraisalStore, ExpectedAct, Pointer};
use mecha_core::goal::GoalRef;
use mecha_core::message::{Block, Message};
use mecha_core::session::{Record, RunConfig, RunStats, Session, SessionKind, SessionMeta};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::process::Command;

struct Root(PathBuf);

impl Drop for Root {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn board_server() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("eval")
        .join("fixtures")
        .join("board_server.py")
}

fn python3() -> bool {
    let ok = std::process::Command::new("python3")
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success());
    if !ok {
        assert!(
            std::env::var_os("MECHA_TEST_REQUIRE_BACKENDS").is_none(),
            "python3 is required for the fixture board server"
        );
        eprintln!("skipping: no python3 for the fixture board server");
    }
    ok
}

const EPISODE: &str = "Riley Park asked when the budget review is; it moved to Thursday.";

/// The fixture model. The episode call (system + one user turn) gets an
/// episode; the follow-up (four messages) gets an appraisal naming the
/// session's marker word, citing the owner's own turn — or junk, for the
/// session whose owner turn says MALFORMED.
async fn fixture_model() -> (String, Arc<Mutex<Vec<Value>>>, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let seen: Arc<Mutex<Vec<Value>>> = Arc::default();
    let kept = Arc::clone(&seen);
    let app = axum::Router::new().route(
        "/v1/chat/completions",
        axum::routing::post(move |body: String| {
            let kept = Arc::clone(&kept);
            async move {
                let parsed: Value = serde_json::from_str(&body).unwrap_or_default();
                kept.lock().unwrap().push(parsed.clone());
                let messages = parsed["messages"].as_array().cloned().unwrap_or_default();
                let transcript = messages
                    .get(1)
                    .and_then(|m| m["content"].as_str())
                    .unwrap_or_default()
                    .to_string();
                let text = if messages.len() <= 2 {
                    json!({"skip": false, "episode": EPISODE, "corrections": []}).to_string()
                } else if transcript.contains("MALFORMED") {
                    "I would rather describe it in prose.".to_string()
                } else {
                    let marker = ["alpha", "bravo", "charlie"]
                        .into_iter()
                        .find(|m| transcript.contains(&format!("review date for {m}")))
                        .unwrap_or("nobody");
                    json!({
                        "interpretation": format!("Interpretation of {marker}: the run answered from the owner's own mail."),
                        "judgments": [
                            {"goal": "task:task-1", "bearing": "good", "because": [0, 0]},
                            {"goal": "task:t-ghost", "bearing": "bad"}
                        ],
                        "claims": [
                            {"statement": "The owner asked for the date",
                             "pointer": "turn:0", "quote": "check the budget review date"},
                            {"statement": "A call that never happened",
                             "pointer": "result:t9", "quote": "the room is confirmed"}
                        ],
                        "prediction": "The owner will ask for the agenda next.",
                        "expected_act": "no_act",
                        "lessons": ["Quote the date from the mail."]
                    })
                    .to_string()
                };
                let reply = json!({
                    "choices": [{"index": 0, "message": {"role": "assistant", "content": text},
                                 "finish_reason": "stop"}],
                    "usage": {"prompt_tokens": 1000, "completion_tokens": 40,
                              "prompt_tokens_details": {"cached_tokens": if messages.len() > 2 { 900 } else { 0 }}}
                });
                ([("content-type", "application/json")], reply.to_string())
            }
        }),
    );
    let server = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    (format!("http://{addr}"), seen, server)
}

/// A delegated session on task-1 that searched the owner's mail, as a
/// front-end records one. `marker` names it in the owner's turn; `age`
/// orders the sessions.
fn session(home: &Path, marker: &str, untrusted: bool, age_mins: i64) -> String {
    session_on(
        home,
        marker,
        untrusted,
        age_mins,
        Some(GoalRef::Task("task-1".into())),
        "mail_search",
    )
}

/// [`session`], anchored to `goal` — or to nothing: a chat answer that
/// staged nothing, which leaves the owner no act to take.
fn session_on(
    home: &Path,
    marker: &str,
    untrusted: bool,
    age_mins: i64,
    goal: Option<GoalRef>,
    tool: &str,
) -> String {
    let session = Session::create(
        &home.join("sessions"),
        SessionMeta {
            id: Session::new_id(),
            created_at: chrono::Utc::now() - chrono::Duration::minutes(age_mins),
            provider: "fixture".into(),
            model: "fixture".into(),
            workspace: home.to_path_buf(),
            title: None,
            kind: Some(SessionKind::Task),
        },
    )
    .unwrap();
    session
        .append(&Record::Config(RunConfig {
            tools: vec![tool.into()],
            rules_surface: Some(SessionKind::Task),
            // The goal the run was matched toward (2c-1) — what "the same
            // situation and goal" is keyed on.
            rules_goal: goal.clone().map(mecha_core::situation::GoalKey::Named),
            ..Default::default()
        }))
        .unwrap();
    session.append(&Record::GoalAnchor { goal }).unwrap();
    for m in [
        Message::user(format!("Please check the budget review date for {marker}.")),
        Message::assistant(vec![Block::ToolUse {
            id: "t1".into(),
            name: tool.into(),
            input: json!({"query": "budget review"}),
        }]),
        Message::tool_results(vec![Block::ToolResult {
            tool_use_id: "t1".into(),
            content: "From Dana Rowe: the budget review moved to Thursday at 10.".into(),
            is_error: false,
        }]),
        Message::assistant(vec![Block::text("Thursday at 10.")]),
    ] {
        session.append(&Record::Message(m)).unwrap();
    }
    session
        .append(&Record::Outcome(RunStats {
            turns: 2,
            ..Default::default()
        }))
        .unwrap();
    session
        .append(&Record::Taint(Taint {
            untrusted,
            private: true,
        }))
        .unwrap();
    session.meta.id.clone()
}

fn seed(root: &Path, base_url: &str) -> PathBuf {
    let home = root.join("home");
    let board = root.join("board");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&board).unwrap();
    std::fs::create_dir_all(root.join("work")).unwrap();
    std::fs::write(
        board.join("board.json"),
        json!({"v": 1, "next": 2, "tasks": [
            {"id": "task-1", "name": "Confirm the budget review with Riley Park", "status": "next"}
        ]})
        .to_string(),
    )
    .unwrap();
    std::fs::write(
        home.join("config.toml"),
        format!(
            "default_provider = \"fixture\"\n\
             [providers.fixture]\nkind = \"local\"\nbase_url = \"{base_url}\"\n\
             model = \"fixture\"\nmax_retries = 0\n\
             [sandbox]\nkind = \"none\"\n\
             [[mcp]]\nname = \"graph\"\ncommand = \"python3\"\nargs = [{:?}]\n\
             prefix_tools = false\nsandbox = false\n\
             [mcp.env]\nMECHA_FIXTURE_DIR = {:?}\n",
            board_server().display().to_string(),
            board.display().to_string(),
        ),
    )
    .unwrap();
    home
}

async fn mecha(home: &Path, work: &Path, args: &[&str]) -> std::process::Output {
    tokio::time::timeout(
        Duration::from_secs(90),
        Command::new(env!("CARGO_BIN_EXE_mecha"))
            .args(args)
            .env("MECHA_HOME", home)
            .env("MECHA_SESSION_KIND", "test")
            .env_remove("MECHA_SESSION_DIR")
            .env_remove("MECHA_LEARNING_DIR")
            .env_remove("MECHA_COMPARISONS_DIR")
            .env_remove("MECHA_TRIGGERS_DIR")
            .env_remove("ANTHROPIC_API_KEY")
            .env_remove("OPENAI_API_KEY")
            .current_dir(work)
            .stdin(std::process::Stdio::null())
            .kill_on_drop(true)
            .output(),
    )
    .await
    .unwrap_or_else(|_| panic!("mecha {args:?} hung"))
    .unwrap()
}

fn ok(out: &std::process::Output, what: &str) -> String {
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(
        out.status.success(),
        "{what} failed: {stdout}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    stdout
}

/// The follow-up requests the fixture saw, from `from` on.
fn follow_ups(seen: &Arc<Mutex<Vec<Value>>>, from: usize) -> Vec<Value> {
    seen.lock().unwrap()[from..]
        .iter()
        .filter(|b| b["messages"].as_array().is_some_and(|m| m.len() > 2))
        .cloned()
        .collect()
}

#[tokio::test]
async fn distill_appraises_each_session_once_behind_the_right_door() {
    if !python3() {
        return;
    }
    // The fixture sessions stand for the owner's delegated work. CI runs
    // the suite again with MECHA_SESSION_KIND=test exported, which marks
    // every session this process creates as `Test` — and distill passes
    // over test sessions (#313), so the fixture must keep its own kind.
    mecha_core::session::ignore_kind_env_for_tests();
    let root =
        Root(std::env::temp_dir().join(format!("mecha-distill-appraises-{}", Session::new_id())));
    let (base_url, seen, server) = fixture_model().await;
    let home = seed(&root.0, &base_url);
    let work = root.0.join("work");

    let alpha = session(&home, "alpha", false, 30);
    let charlie = session(&home, "charlie", true, 20);
    let broken = session(&home, "MALFORMED", false, 10);

    // A home with a memory store: each appraisal is written there too.
    #[cfg(feature = "memory-prototype")]
    ok(
        &mecha(&home, &work, &["memory-session", "init"]).await,
        "memory-session init",
    );

    // First night: a clean, a tainted and a malformed session.
    let first = ok(&mecha(&home, &work, &["distill"]).await, "distill");
    // The store already holds both, tainted included, so the backfill
    // finds nothing to add.
    #[cfg(feature = "memory-prototype")]
    {
        let report: Value = serde_json::from_str(&ok(
            &mecha(&home, &work, &["memory-session", "appraisals-backfill"]).await,
            "appraisals-backfill",
        ))
        .unwrap();
        assert_eq!(
            (&report["in_file"], &report["kept_before"], &report["kept"]),
            (&json!(2), &json!(2), &json!(2)),
            "{report:#}"
        );
    }
    assert!(
        first.contains("appraised 2 session(s) (1 clean, 1 not clean"),
        "{first}"
    );
    assert!(
        first.contains("1 malformed, nothing stored (no_json 1)"),
        "{first}"
    );
    // Row 2b-2: both appraisals expect no act; the sessions staged nothing,
    // so the window is the doctor's constant from the session's end, still
    // open — scored nothing, and no rate over nothing.
    assert!(
        first.contains("appraisals' predictions: 0 scored of 2 (0 hit, 0 surprise(s), 0 of them on clean appraisals; no rate) · 2 waiting"),
        "{first}"
    );
    assert!(
        first.contains(
            "over 3 follow-up call(s), 2700 of 3000 prompt token(s) from the server's cache"
        ),
        "{first}"
    );

    let store = AppraisalStore::open(home.join("appraisals")).unwrap();
    let clean = store.clean().unwrap();
    assert_eq!(clean.appraisals.len(), 1, "{:?}", clean.appraisals);
    assert_eq!(clean.withheld, 1);
    let a = &clean.appraisals[0];
    assert_eq!(a.session_id, alpha, "never {charlie}");
    assert!(a.interpretation.starts_with("Interpretation of alpha"));
    assert_eq!(
        a.claims.len(),
        1,
        "the ungrounded claim is dropped before storage"
    );
    assert_eq!(a.claims[0].pointer, Pointer::Turn(0));
    assert_eq!(a.judgments[0].goal, Some(GoalRef::Task("task-1".into())));
    assert_eq!(a.judgments[0].because, vec![0], "deduplicated");
    assert_eq!(a.judgments[1].goal, None, "t-ghost is not on the board");
    assert_eq!(a.goals_unresolved, 1);
    assert_eq!(a.expected_act, Some(ExpectedAct::NoAct));
    assert_eq!(a.model, "fixture");
    let (owner, _) = store.for_owner().unwrap();
    assert_eq!(owner.len(), 2, "the malformed reply stored nothing");
    assert!(owner
        .iter()
        .any(|r| r.session_id == charlie && !r.is_clean()));
    assert!(owner.iter().all(|r| r.session_id != broken));

    // The follow-up opens with the episode call's bytes, as the server saw them.
    {
        let bodies = seen.lock().unwrap().clone();
        let episode = bodies
            .iter()
            .find(|b| b["messages"].as_array().is_some_and(|m| m.len() == 2))
            .unwrap();
        let follow = follow_ups(&seen, 0)
            .into_iter()
            .find(|b| b["messages"][1]["content"] == episode["messages"][1]["content"])
            .expect("a follow-up on the same transcript");
        assert_eq!(follow["messages"][0], episode["messages"][0]);
        assert_eq!(follow["messages"][1], episode["messages"][1]);
        assert_eq!(follow["messages"][2]["role"], "assistant");
        assert!(follow["messages"][2]["content"]
            .as_str()
            .unwrap()
            .contains(EPISODE));
    }

    // The episode leg is unchanged: every session's episode reached the graph.
    let staged = std::fs::read_to_string(root.0.join("board").join("staged.jsonl")).unwrap();
    assert_eq!(staged.lines().count(), 3, "{staged}");

    // Second night: a later session in the same situation and goal is shown
    // the clean appraisal of alpha, and never the tainted one of charlie.
    let bravo = session(&home, "bravo", false, 0);
    let before = seen.lock().unwrap().len();
    let second = ok(&mecha(&home, &work, &["distill"]).await, "distill");
    assert!(
        second.contains("appraised 1 session(s) (1 clean, 0 not clean"),
        "{second}"
    );
    let asked = follow_ups(&seen, before);
    assert_eq!(asked.len(), 1);
    let inputs = asked[0]["messages"][3]["content"].as_str().unwrap();
    assert!(inputs.contains("Interpretation of alpha"), "{inputs}");
    assert!(!inputs.contains("Interpretation of charlie"), "{inputs}");
    assert!(inputs.contains(
        "[turn:0] the owner's own words:\nPlease check the budget review date for bravo."
    ));
    assert!(inputs.contains("for each of these, and for no other: task:task-1."));
    assert!(AppraisalStore::open(home.join("appraisals"))
        .unwrap()
        .on_record(&bravo)
        .unwrap()
        .is_some());

    // A re-run of every session — the distill ledger lost — appends no
    // second appraisal and pays no follow-up for a session on record; the
    // malformed one is asked again, and again stores nothing.
    std::fs::remove_file(home.join("learning").join("distilled.jsonl")).unwrap();
    let before = seen.lock().unwrap().len();
    let third = ok(&mecha(&home, &work, &["distill"]).await, "distill");
    assert!(third.contains("appraised 0 session(s)"), "{third}");
    assert!(third.contains("3 already on record"), "{third}");
    assert_eq!(
        follow_ups(&seen, before).len(),
        1,
        "only the unappraised session is asked"
    );
    let (owner, _) = AppraisalStore::open(home.join("appraisals"))
        .unwrap()
        .for_owner()
        .unwrap();
    assert_eq!(owner.len(), 3, "one appraisal per session");
    // The command hands the store the list it showed the appraiser: without
    // it every row reads as though no goal was asked about (review of #977).
    assert!(
        owner
            .iter()
            .any(|r| (r.goals_asked, r.goals_unjudged) == (1, 0)),
        "{:?}",
        owner
            .iter()
            .map(|r| (r.goals_asked, r.goals_unjudged))
            .collect::<Vec<_>>()
    );
    server.abort();

    // A quiet night — nothing left to distill, and no model to ask — still
    // scores the appraisals' predictions: R37's windows close on nights
    // like this (review of #324).
    let quiet = ok(&mecha(&home, &work, &["distill"]).await, "distill");
    assert!(quiet.contains("nothing to distill"), "{quiet}");
    assert!(
        quiet.contains("appraisals' predictions: 0 scored of 3"),
        "{quiet}"
    );

    // The owner's readout: the prose, with its taint label.
    let shown = ok(
        &mecha(
            &home,
            &work,
            &["sessions", "appraise", &charlie[..charlie.len() - 2]],
        )
        .await,
        "sessions appraise <id>",
    );
    assert!(
        shown.contains("NOT CLEAN — third-party content entered the run"),
        "{shown}"
    );
    assert!(shown.contains("Interpretation of charlie"), "{shown}");
    assert!(
        shown.contains("claim 1: The owner asked for the date — turn:0"),
        "{shown}"
    );
    let json = ok(
        &mecha(&home, &work, &["sessions", "appraise", &alpha, "--json"]).await,
        "sessions appraise <id> --json",
    );
    let rows: Value = serde_json::from_str(&json).unwrap();
    assert_eq!(rows.as_array().unwrap().len(), 1);
    assert_eq!(rows[0]["clean"], true);
    assert_eq!(rows[0]["expected_act"], "no_act");
    let every = ok(
        &mecha(&home, &work, &["sessions", "appraise", "--text"]).await,
        "sessions appraise --text",
    );
    assert_eq!(every.matches("text appraisal apr-").count(), 3, "{every}");

    // The readout's coverage of the appraisals' predictions (row 2b-2).
    let readout = ok(
        &mecha(
            &home,
            &work,
            &["sessions", "appraise", "--json", "--include-tests"],
        )
        .await,
        "sessions appraise --json",
    );
    let v: Value = serde_json::from_str(&readout).unwrap();
    let e = &v["expectations"];
    assert_eq!(e["read"], true, "{e:#}");
    assert_eq!(e["with_expectation"], 3, "{e:#}");
    // The sessions are anchored to a task and staged nothing, so each
    // output's window is the task's due date — read from the board by
    // `mecha distill`, not by this read-only readout (R37, refined).
    assert_eq!(e["board_not_read"], 3, "{e:#}");
    assert_eq!(e["unknown"], 0, "{e:#}");
    assert_eq!(e["scored"], 0);
    assert!(e["hit_rate"].is_null(), "no rate over nothing: {e:#}");

    // A record made while alpha ran, in its own ledger: the owner's readout
    // shows it beside the session's, with its decision point and what it
    // assumed, and the backfill writes it to the store under its own id.
    use std::io::Write as _;
    let mut ledger = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(home.join("appraisals").join("in-run.jsonl"))
        .unwrap();
    writeln!(
        ledger,
        "{}",
        json!({
            "id": "apr-during", "at": "2026-12-10T00:00:00Z", "session_id": alpha,
            "origin": "clean", "taint": {"private": false, "untrusted": false},
            "interpretation": "The edit is about to land.",
            "point": {"kind": "before_write", "turn": 2, "messages": 5},
            "assumed": [{"state": "the file is unchanged", "check": "read it again"}],
            "implication": "verify", "expectation_kind": "next_result", "goals_asked": 3,
            "goals_unjudged": 1
        })
    )
    .unwrap();
    drop(ledger);
    let shown = ok(
        &mecha(&home, &work, &["sessions", "appraise", &alpha]).await,
        "sessions appraise <id>, with an in-run record",
    );
    for line in [
        "in-run appraisal (before_write, after 2 turn(s) of its run, 5 message(s) in) apr-during",
        "assumed without checking: the file is unchanged — would be settled by: read it again",
        "calls for: verify",
        "settled by: next_result",
        "goals asked about: 3 · 1 left without a judgment",
    ] {
        assert!(shown.contains(line), "{line}\n{shown}");
    }
    assert_eq!(shown.matches("text appraisal apr-").count(), 1, "{shown}");
    #[cfg(feature = "memory-prototype")]
    {
        let report: Value = serde_json::from_str(&ok(
            &mecha(&home, &work, &["memory-session", "appraisals-backfill"]).await,
            "appraisals-backfill, with an in-run record",
        ))
        .unwrap();
        assert_eq!(
            (
                &report["in_run_in_file"],
                &report["kept_in_run"],
                &report["refused"]
            ),
            (&json!(1), &json!(1), &json!([])),
            "{report:#}"
        );
        assert_eq!(
            report["kept"].as_u64().unwrap(),
            report["kept_before"].as_u64().unwrap() + 1,
            "{report:#}"
        );
        // The store forgets alpha; its rows stay in both ledgers. A later
        // backfill counts them apart and does not fail: they are never
        // kept again, and a refusal would fail every run for good.
        ok(
            &mecha(&home, &work, &["memory-session", "forget-session", &alpha]).await,
            "forget-session",
        );
        let report: Value = serde_json::from_str(&ok(
            &mecha(&home, &work, &["memory-session", "appraisals-backfill"]).await,
            "appraisals-backfill, after a forget",
        ))
        .unwrap();
        assert_eq!(
            (
                &report["forgotten"],
                &report["kept_in_run"],
                &report["refused"]
            ),
            (&json!(2), &json!(0), &json!([])),
            "{report:#}"
        );
    }
}

/// Ruling 3D→D end to end: `mecha distill --backfill-appraisals` appraises
/// exactly the distilled sessions whose clean steer or denial waits only on
/// an appraisal — nothing pushed to the graph, nothing re-marked, no
/// prediction on the row — and never shows a later session's appraisal to
/// an older one as an earlier appraisal.
#[tokio::test]
async fn a_backfill_appraises_only_what_row_2e_1_waits_on_and_pushes_nothing() {
    if !python3() {
        return;
    }
    mecha_core::session::ignore_kind_env_for_tests();
    let root =
        Root(std::env::temp_dir().join(format!("mecha-distill-backfill-{}", Session::new_id())));
    let (base_url, seen, server) = fixture_model().await;
    let home = seed(&root.0, &base_url);
    let work = root.0.join("work");

    // The situation a past appraisal is looked up by needs a workspace
    // key, which `session`'s config does not record: give these sessions
    // one, so an earlier appraisal *could* be shown and the check below
    // means something.
    let keyed = |id: &str| {
        use std::io::Write;
        let config = Record::Config(RunConfig {
            tools: vec!["mail_search".into()],
            rules_workspace: Some(PathBuf::from("/project")),
            rules_surface: Some(SessionKind::Task),
            rules_goal: Some(mecha_core::situation::GoalKey::Named(GoalRef::Task(
                "task-1".into(),
            ))),
            ..Default::default()
        });
        let mut f = std::fs::File::options()
            .append(true)
            .open(home.join("sessions").join(format!("{id}.jsonl")))
            .unwrap();
        writeln!(f, "{}", serde_json::to_string(&config).unwrap()).unwrap();
    };

    // A session appraised the ordinary way, now, in the same situation.
    let india = session(&home, "india", false, 5);
    keyed(&india);
    ok(&mecha(&home, &work, &["distill"]).await, "distill");
    let staged_before = std::fs::read_to_string(root.0.join("board").join("staged.jsonl"))
        .unwrap_or_default()
        .lines()
        .count();

    // Two older sessions distilled before the appraisal leg: one with a
    // clean steer the reflector learned from, one with nothing.
    let golf = session(&home, "golf", false, 60 * 24 * 30);
    let hotel = session(&home, "hotel", false, 60 * 24 * 29);
    keyed(&golf);
    keyed(&hotel);
    let month_ago = std::time::SystemTime::now() - Duration::from_secs(30 * 24 * 3600);
    for id in [&golf, &hotel] {
        std::fs::File::options()
            .write(true)
            .open(home.join("sessions").join(format!("{id}.jsonl")))
            .unwrap()
            .set_modified(month_ago)
            .unwrap();
    }
    let learning = mecha_core::learning::LearningStore::open(home.join("learning")).unwrap();
    learning.mark_distilled(&golf).unwrap();
    learning.mark_distilled(&hotel).unwrap();
    let steer: mecha_core::learning::Reflexion = serde_json::from_value(json!({
        "id": "refl-golf",
        "domain": "behavior",
        "session_id": golf,
        "trigger": "steer",
        "context": "the run searched the wrong folder",
        "intervention": "look in the mail instead",
        "reflexion_text": "Search the owner's mail before the files.",
        "error_type": null,
        "confidence": null,
        "created_at": "2026-08-29T00:00:00Z",
        "origin": "clean"
    }))
    .unwrap();
    learning.append_reflexion(&steer).unwrap();
    // A target the distill ledger does not hold yet — reflected on, not yet
    // distilled — is the ordinary pass's, never the backfill's (review of
    // #388).
    let juliet = session(&home, "juliet", false, 60 * 24 * 28);
    keyed(&juliet);
    let mut undistilled = steer.clone();
    undistilled.id = "refl-juliet".into();
    undistilled.session_id = juliet.clone();
    learning.append_reflexion(&undistilled).unwrap();
    let ledger_before =
        std::fs::read_to_string(home.join("learning").join("distilled.jsonl")).unwrap();

    let dry = ok(
        &mecha(
            &home,
            &work,
            &["distill", "--backfill-appraisals", "--dry-run"],
        )
        .await,
        "distill --backfill-appraisals --dry-run",
    );
    assert!(
        dry.contains(&golf) && !dry.contains(&hotel) && !dry.contains(&juliet),
        "{dry}"
    );
    assert!(
        dry.contains("1 session(s) would be appraised after the fact"),
        "{dry}"
    );

    let passes =
        || std::fs::read_to_string(home.join("learning").join("passes.jsonl")).unwrap_or_default();
    let passes_before = passes();
    let asked_from = seen.lock().unwrap().len();
    let out = ok(
        &mecha(&home, &work, &["distill", "--backfill-appraisals"]).await,
        "distill --backfill-appraisals",
    );
    assert!(
        out.contains("backfilled: written after the outcome"),
        "{out}"
    );
    // A target it passed over is said beside the ones it appraised, not
    // only when nothing is left (review of #388): juliet waits on the
    // ordinary pass.
    assert!(
        out.contains("backfill: 1 session(s) to appraise; also 1 waiting on the ordinary pass"),
        "{out}"
    );
    // It reports the backfill it did, not a distill it did not do, and
    // logs no pass to a store it did not write (review of #388).
    assert!(
        out.contains("backfill: nothing pushed to the graph"),
        "{out}"
    );
    assert!(!out.contains("distilled 0 session(s)"), "{out}");
    assert_eq!(passes(), passes_before, "no pass logged");

    let store = AppraisalStore::open(home.join("appraisals")).unwrap();
    let (rows, _) = store.for_owner().unwrap();
    let of = |id: &str| rows.iter().find(|r| r.session_id == id);
    let golf_row = of(&golf).expect("golf appraised");
    assert!(golf_row.backfilled);
    assert_eq!(golf_row.expected_act, None, "no prediction after the fact");
    assert!(of(&hotel).is_none(), "nothing waits on hotel's appraisal");
    assert!(
        of(&juliet).is_none(),
        "not yet distilled: left to the ordinary pass"
    );
    assert!(!of(&india).unwrap().backfilled);

    // Nothing pushed, nothing re-marked.
    let staged_after = std::fs::read_to_string(root.0.join("board").join("staged.jsonl"))
        .unwrap_or_default()
        .lines()
        .count();
    assert_eq!(staged_after, staged_before, "no episode pushed");
    assert_eq!(
        std::fs::read_to_string(home.join("learning").join("distilled.jsonl")).unwrap(),
        ledger_before,
        "no session re-marked"
    );

    // Run again: golf is on record, and juliet waits on the ordinary pass —
    // said so, never read as "nothing waits".
    let again = ok(
        &mecha(&home, &work, &["distill", "--backfill-appraisals"]).await,
        "distill --backfill-appraisals, again",
    );
    assert!(
        again.contains(
            "nothing to backfill now: 1 session(s) wait on an appraisal but are not distilled yet"
        ),
        "{again}"
    );

    // A torn appraisal line would hide its session from what is on record,
    // and the backfill would appraise it twice: refused (review of #388).
    {
        use std::io::Write;
        let mut f = std::fs::File::options()
            .append(true)
            .open(home.join("appraisals").join("appraisals.jsonl"))
            .unwrap();
        writeln!(f, "{{\"id\":\"apr-torn\",\"session_i").unwrap();
    }
    let torn = mecha(&home, &work, &["distill", "--backfill-appraisals"]).await;
    assert!(
        !torn.status.success(),
        "a torn appraisal store must stop the backfill"
    );
    assert!(
        String::from_utf8_lossy(&torn.stderr).contains("refusing to backfill"),
        "{}",
        String::from_utf8_lossy(&torn.stderr)
    );

    // India's appraisal came after golf ended: not shown as an earlier one.
    let asks = follow_ups(&seen, asked_from);
    assert_eq!(asks.len(), 1, "one follow-up: golf's");
    // (The fixture labels every appraisal it writes from the request's
    // marker, which the ordinary pass's request does not carry, so the
    // section is checked, not a name in it.)
    assert!(
        asks[0].to_string().contains(
            "Earlier appraisals of the same situation and goal (clean runs only)\\nNone is on record."
        ),
        "a later session's appraisal is not an earlier one: {}",
        asks[0]
    );
    // This home had no memory store while it was appraised. Made now, it
    // holds nothing until the file's rows are written across, and a second
    // pass adds nothing.
    #[cfg(feature = "memory-prototype")]
    {
        ok(
            &mecha(&home, &work, &["memory-session", "init"]).await,
            "memory-session init",
        );
        // A hand-written row that names no session cannot be kept: it is
        // counted, and it is not a failure on this run or any later one.
        {
            use std::io::Write;
            let mut file = std::fs::OpenOptions::new()
                .append(true)
                .open(home.join("appraisals/appraisals.jsonl"))
                .unwrap();
            writeln!(
                file,
                r#"{{"id":"apr-sparse","at":"2026-12-10T00:00:00Z","interpretation":"A sparse row."}}"#
            )
            .unwrap();
        }
        let mut pass = Vec::new();
        for _ in 0..2 {
            let report: Value = serde_json::from_str(&ok(
                &mecha(&home, &work, &["memory-session", "appraisals-backfill"]).await,
                "appraisals-backfill",
            ))
            .unwrap();
            assert_eq!(report["refused"], json!([]), "{report:#}");
            assert_eq!(report["no_session"], json!(1), "{report:#}");
            assert_eq!(
                report["kept"].as_u64().unwrap() + 1,
                report["in_file"].as_u64().unwrap(),
                "{report:#}"
            );
            pass.push((report["kept_before"].clone(), report["kept"].clone()));
        }
        assert_eq!(pass[0].0, json!(0));
        assert_ne!(pass[0].1, json!(0));
        assert_eq!(pass[1].0, pass[0].1);
    }
    server.abort();
}

/// Ruling 1B end to end: `mecha distill` asks an output with nothing for the
/// owner to act on for no expected act, and stores none even though the
/// fixture's reply carries one — while the task-anchored session beside it
/// is asked and keeps its `no_act`.
#[tokio::test]
async fn distill_asks_no_expected_act_of_an_output_with_nothing_to_act_on() {
    if !python3() {
        return;
    }
    mecha_core::session::ignore_kind_env_for_tests();
    let root =
        Root(std::env::temp_dir().join(format!("mecha-distill-no-act-{}", Session::new_id())));
    let (base_url, seen, server) = fixture_model().await;
    let home = seed(&root.0, &base_url);
    let work = root.0.join("work");

    let chat = session_on(&home, "delta", false, 30, None, "mail_search");
    let tasked = session(&home, "echo", false, 20);
    // Unanchored, but it touched the board: the owner may close that task
    // later, naming this session, so the question is still asked.
    let board = session_on(&home, "foxtrot", false, 10, None, "kg_task_update");
    let out = ok(&mecha(&home, &work, &["distill"]).await, "distill");
    assert!(
        out.contains("1 not asked: the output offered nothing to act on"),
        "{out}"
    );

    let store = AppraisalStore::open(home.join("appraisals")).unwrap();
    let (rows, _) = store.for_owner().unwrap();
    let of = |id: &str| rows.iter().find(|r| r.session_id == id).unwrap();
    assert_eq!(
        (of(&chat).expected_act, of(&chat).expected_act_withheld),
        (None, true),
        "nothing to act on: withheld, and the row says so"
    );
    assert_eq!(of(&tasked).expected_act, Some(ExpectedAct::NoAct));
    assert!(!of(&tasked).expected_act_withheld);
    assert_eq!(of(&board).expected_act, Some(ExpectedAct::NoAct));

    // What each follow-up asked, told apart by the owner's turn's marker.
    let asks = follow_ups(&seen, 0);
    let ask_of = |marker: &str| {
        asks.iter()
            .find(|b| b.to_string().contains(&format!("for {marker}.")))
            .unwrap()
            .to_string()
    };
    assert!(ask_of("delta").contains("so leave out expected_act"));
    assert!(!ask_of("echo").contains("so leave out expected_act"));
    assert!(!ask_of("foxtrot").contains("so leave out expected_act"));
    server.abort();
}
