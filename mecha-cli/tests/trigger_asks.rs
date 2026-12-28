//! A scheduled run may ask (`docs/ASSISTANT-FOLLOW-THROUGH-DESIGN.md`
//! §Unattended runs ask, A1), through the real binary: `mecha trigger run`
//! over a loopback fixture model whose first answer calls `ask_user`. The
//! question is parked on the trigger's own session to resume as a chat
//! (A2), the run ends there rather than asking the model again, the ledger
//! row says the run is waiting on the owner with the question's id, the
//! trigger's `notify` says a question is waiting rather than delivering the
//! run's last words as its answer, and the terminal refuses to answer it —
//! without consuming it — because its answer belongs in the web app.
//!
//! No network and no real model; fictional cast only.

use mecha_core::questions::{QuestionStore, Resume};
use mecha_core::session::Session;
use mecha_core::trigger::{RunStatus, TriggerStore};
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

const QUESTION: &str = "Should the summary go to the whole lab, or only to Morgan Reyes?";

/// Without a fixed answer, the first request asks and the rest reply.
async fn fixture_model(
    answer: Option<&'static str>,
) -> (String, Arc<Mutex<Vec<String>>>, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let seen: Arc<Mutex<Vec<String>>> = Arc::default();
    let kept = Arc::clone(&seen);
    let app = axum::Router::new().route(
        "/v1/chat/completions",
        axum::routing::post(move |body: String| {
            let kept = Arc::clone(&kept);
            async move {
                let first = {
                    let mut kept = kept.lock().unwrap();
                    kept.push(body.clone());
                    kept.len() == 1
                };
                let parsed: Value = serde_json::from_str(&body).unwrap_or_default();
                let stream = parsed.get("stream").and_then(Value::as_bool) == Some(true);
                let usage = json!({"prompt_tokens": 10, "completion_tokens": 4});
                let arguments = json!({ "question": QUESTION }).to_string();
                if first && answer.is_none() {
                    if stream {
                        let call = json!({"choices": [{"index": 0, "delta": {"role": "assistant",
                            "tool_calls": [{"index": 0, "id": "call_1", "type": "function",
                            "function": {"name": "ask_user", "arguments": arguments}}]},
                            "finish_reason": null}]});
                        let done = json!({"choices": [{"index": 0, "delta": {},
                            "finish_reason": "tool_calls"}], "usage": usage});
                        (
                            [("content-type", "text/event-stream")],
                            format!("data: {call}\n\ndata: {done}\n\ndata: [DONE]\n\n"),
                        )
                    } else {
                        let body = json!({"choices": [{"index": 0, "message": {"role": "assistant",
                            "content": null, "tool_calls": [{"id": "call_1", "type": "function",
                            "function": {"name": "ask_user", "arguments": arguments}}]},
                            "finish_reason": "tool_calls"}], "usage": usage});
                        ([("content-type", "application/json")], body.to_string())
                    }
                } else {
                    let text = answer.unwrap_or("I went on without an answer.");
                    if stream {
                        let chunk = json!({"choices": [{"index": 0, "delta": {"role": "assistant",
                            "content": text}, "finish_reason": null}]});
                        let done = json!({"choices": [{"index": 0, "delta": {},
                            "finish_reason": "stop"}], "usage": usage});
                        (
                            [("content-type", "text/event-stream")],
                            format!("data: {chunk}\n\ndata: {done}\n\ndata: [DONE]\n\n"),
                        )
                    } else {
                        let body = json!({"choices": [{"index": 0, "message": {"role": "assistant",
                            "content": text}, "finish_reason": "stop"}], "usage": usage});
                        ([("content-type", "application/json")], body.to_string())
                    }
                }
            }
        }),
    );
    let server = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    (format!("http://{addr}"), seen, server)
}

fn seed(root: &Path, base_url: &str) -> (PathBuf, PathBuf) {
    let home = root.join("home");
    let workspace = root.join("work").join("morning");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&workspace).unwrap();
    std::fs::create_dir_all(home.join("triggers")).unwrap();
    std::fs::write(
        home.join("triggers/morning.toml"),
        format!(
            "schedule = \"0 7 * * *\"\nprompt = \"Summarise the week for the lab.\"\n\
             workspace = {:?}\nnotify = \"cat > notified.txt\"\n",
            workspace.display().to_string()
        ),
    )
    .unwrap();
    std::fs::write(
        home.join("config.toml"),
        format!(
            "default_provider = \"fixture\"\n\
             [providers.fixture]\nkind = \"local\"\nbase_url = \"{base_url}\"\n\
             model = \"fixture\"\nmax_retries = 0\n\
             [agent]\ntimezone = \"America/New_York\"\n\
             [tools]\nenabled = [\"fs_read\"]\n\
             [sandbox]\nkind = \"none\"\n"
        ),
    )
    .unwrap();
    (home, workspace)
}

async fn mecha(home: &Path, work: &Path, args: &[&str]) -> std::process::Output {
    tokio::time::timeout(
        Duration::from_secs(90),
        Command::new(env!("CARGO_BIN_EXE_mecha"))
            .args(args)
            .env("MECHA_HOME", home)
            .env("MECHA_SESSION_KIND", "test")
            // Never the machine's own graph, whether or not a test writes one.
            .env("MECHA_GRAPH_BIN", home.join("graph"))
            .env_remove("MECHA_SESSION_DIR")
            .env_remove("MECHA_QUESTIONS_DIR")
            .env_remove("MECHA_TRIGGERS_DIR")
            .env_remove("MECHA_LEARNING_DIR")
            .env_remove("MECHA_COMPARISONS_DIR")
            .env_remove("MECHA_FIXTURE_CLOCK")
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

#[tokio::test]
async fn pause_preserves_the_slot_and_only_a_scheduled_token_skips_delivery() {
    use mecha_core::conclusion::QUIET_TOKEN;
    let root = Root(std::env::temp_dir().join(format!("mecha-quiet-{}", Session::new_id())));
    let (url, seen, server) = fixture_model(Some(QUIET_TOKEN)).await;
    let (home, workspace) = seed(&root.0, &url);
    let store = TriggerStore::open(home.join("triggers")).unwrap();
    let mut trigger = store.get("morning").unwrap();
    trigger.created_at = Some(chrono::Utc::now() - chrono::Duration::days(2));
    store.save(&trigger, false).unwrap();
    let work = root.0.join("work");
    let notified = workspace.join("notified.txt");
    let run = async |args: &[&str]| {
        let out = mecha(&home, &work, args).await;
        assert!(
            out.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    };
    let pause = run(&["trigger", "pause"]).await;
    assert!(pause.contains("Schedules are paused since"));
    for cmd in ["tick", "next"] {
        assert_eq!(run(&["trigger", cmd]).await, pause);
    }
    assert!(run(&["trigger", "list"]).await.contains(&pause));
    assert!(!store.ledger_path().exists());
    assert!(seen.lock().unwrap().is_empty());

    run(&["trigger", "run", "morning"]).await;
    // Run by hand it is delivered, in words and never as the token.
    assert_eq!(
        std::fs::read_to_string(&notified).unwrap(),
        "Nothing to report."
    );
    std::fs::remove_file(&notified).unwrap();
    run(&["trigger", "resume"]).await;
    run(&["trigger", "tick"]).await;
    server.abort();
    let rows = store.runs().unwrap();
    assert_eq!(rows.len(), 2, "{rows:?}");
    assert!(rows[0].manual && !rows[0].is_quiet());
    assert_eq!(rows[1].status, RunStatus::Ok);
    assert!(rows[1].slot.is_some() && rows[1].is_quiet());
    assert!(!notified.exists());
    assert!(mecha_core::notification::Notification::of_trigger_run(&rows[1]).is_none());
    assert_eq!(rows[1].summary, "nothing to report");
    let last = run(&["trigger", "runs", "morning", "-n", "1"]).await;
    assert!(last.contains("nothing to report") && !last.contains(QUIET_TOKEN));
    let show = run(&["trigger", "show", "morning", "--last"]).await;
    assert!(show.trim_end().ends_with("nothing to report"));

    let requests = seen.lock().unwrap();
    assert_eq!(requests.len(), 2);
    for body in requests.iter() {
        let request: Value = serde_json::from_str(body).unwrap();
        let messages = request["messages"].as_array().unwrap();
        let system = messages.iter().find(|m| m["role"] == "system").unwrap();
        assert!(!system.to_string().contains(QUIET_TOKEN));
        assert!(!request["tools"].to_string().contains(QUIET_TOKEN));
        let user = messages.iter().find(|m| m["role"] == "user").unwrap();
        assert!(user
            .to_string()
            .contains(&format!("reply with exactly {QUIET_TOKEN}")));
    }
}

#[tokio::test]
async fn a_trigger_that_asks_parks_a_chat_question_and_waits_on_the_owner() {
    let root = Root(std::env::temp_dir().join(format!("mecha-trigger-asks-{}", Session::new_id())));
    let (base_url, seen, server) = fixture_model(None).await;
    let (home, workspace) = seed(&root.0, &base_url);
    let out = mecha(&home, &root.0.join("work"), &["trigger", "run", "morning"]).await;
    server.abort();
    assert!(
        out.status.success(),
        "trigger run failed: {}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        seen.lock().unwrap().len(),
        1,
        "the run asked the model again after parking its question"
    );

    // The ledger: waiting on the owner, with the question's id.
    let ledger = TriggerStore::open(home.join("triggers"))
        .unwrap()
        .runs()
        .unwrap();
    assert_eq!(ledger.len(), 1, "{ledger:?}");
    let row = &ledger[0];
    assert_eq!(row.status, RunStatus::Waiting, "{row:?}");
    let qid = row.question_id.clone().expect("the row names its question");
    let session = row.session_id.clone().expect("the row names its session");

    // The question: open, on the trigger's own session, resuming as a chat.
    let store = QuestionStore::open(home.join("questions")).unwrap();
    let q = store.get(&qid).unwrap();
    assert!(q.is_open());
    assert_eq!(q.session_id, session, "parked on the run's own session");
    assert_eq!(q.resume, Resume::Chat);
    assert!(
        q.question.contains("only to Morgan Reyes"),
        "{}",
        q.question
    );

    // The delivery says a question is waiting, not that the run finished.
    let notified = std::fs::read_to_string(workspace.join("notified.txt")).unwrap();
    assert!(notified.contains("has a question for you"), "{notified}");
    assert!(notified.contains("Tasks → Review"), "{notified}");

    // The terminal will not answer it, and consumes nothing trying.
    let refused = mecha(
        &home,
        &root.0.join("work"),
        &["questions", "answer", &qid, "only", "to", "Morgan"],
    )
    .await;
    assert!(!refused.status.success());
    let said = String::from_utf8_lossy(&refused.stderr);
    assert!(said.contains("answer it in the web app"), "{said}");
    let after = store.get(&qid).unwrap();
    assert!(after.is_open() && after.answer.is_none(), "{after:?}");
}

/// The scheduler's unit starts it in the owner's home, the parent of the
/// mecha home and refused as a workspace. Every delivery made there said the
/// board could not be read, while the same read worked from a project folder.
#[cfg(unix)]
#[tokio::test]
async fn a_briefing_reads_the_board_when_started_above_the_mecha_home() {
    let root = Root(std::env::temp_dir().join(format!("mecha-above-{}", Session::new_id())));
    let (url, _seen, server) = fixture_model(Some("Rain")).await;
    let (home, workspace) = seed(&root.0, &url);
    let board = Path::new(env!("CARGO_MANIFEST_DIR")).join("../eval/fixtures/board_server.py");
    let mut config = std::fs::read_to_string(home.join("config.toml")).unwrap();
    config.push_str(&format!(
        "[features]\ngraph = true\n[[mcp]]\nname = \"graph\"\ncommand = \"python3\"\n\
         args = [{board:?}]\n[mcp.env]\nMECHA_FIXTURE_DIR = {home:?}\n"
    ));
    std::fs::write(home.join("config.toml"), config).unwrap();
    std::fs::write(
        home.join("board.json"),
        json!({"v": 1, "next": 2, "tasks": [
            {"id": "a", "name": "Fold cranes", "status": "next", "due_at": "2026-01-01"}]})
        .to_string(),
    )
    .unwrap();
    mecha_core::flock::write_script(&home.join("graph"), "#!/bin/sh\necho '[]'\n").unwrap();
    let trigger = home.join("triggers/morning.toml");
    let mut file = std::fs::read_to_string(&trigger).unwrap();
    file.push_str("list_asks = true\n");
    std::fs::write(&trigger, file).unwrap();

    let out = mecha(&home, &root.0, &["trigger", "run", "morning"]).await;
    server.abort();
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{said}");
    let sent = std::fs::read_to_string(workspace.join("notified.txt")).unwrap();
    assert!(sent.contains("Fold cranes · overdue"), "{sent}\n{said}");
    assert!(!sent.contains("could not be read"), "{sent}\n{said}");
}
