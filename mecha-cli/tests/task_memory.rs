//! Exercise tasks work with a real board and encrypted store. Stop at the
//! token budget before the first provider request, even without a socket.
#![cfg(feature = "memory-prototype")]

use mecha_core::{memory_home, testdir::TestDir};
use serde_json::{json, Value};
use std::{fs, path::PathBuf, process::Command};

struct Board {
    _dir: TestDir,
    root: PathBuf,
}

impl Board {
    fn new(memory: bool, builtin: &str) -> Self {
        let dir = TestDir::new("task-memory");
        let root = dir.canonicalize().unwrap();
        let home = root.join(".mecha");
        mecha_core::create_private_dir(&home).unwrap();
        fs::create_dir(root.join("work")).unwrap();
        let server =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../eval/fixtures/board_server.py");
        fs::write(
            root.join("board.json"),
            json!({"v":1,"next":2,"tasks":[
                {"id":"task-1","name":"Count the lamps","status":"next"}
            ]})
            .to_string(),
        )
        .unwrap();
        fs::write(
            home.join("config.toml"),
            format!(
                r#"
default_provider = "fixture"
[providers.fixture]
kind = "openai-compatible"
base_url = "http://127.0.0.1:1"
model = "fixture"
max_retries = 0
[agent]
force_final_answer = false
max_output_tokens = 0
[tools]
enabled = ["{builtin}"]
[sandbox]
kind = "none"
[features]
graph = true
memory = {memory}
[outbox]
tools = ["mail_send"]
[[mcp]]
name = "graph"
command = "python3"
args = [{server:?}]
prefix_tools = false
sandbox = false
[mcp.env]
MECHA_FIXTURE_DIR = {root:?}
"#
            ),
        )
        .unwrap();
        Self { _dir: dir, root }
    }

    fn command(&self) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_mecha"));
        cmd.env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap())
            .env("HOME", &self.root)
            .env("MECHA_HOME", self.root.join(".mecha"))
            .env("MECHA_GRAPH_DB", self.root.join("graph.sqlite"))
            .current_dir(self.root.join("work"));
        cmd
    }

    fn authority(&self) -> PathBuf {
        memory_home::authority(&self.root.join(".mecha"))
    }

    fn seals(&self) -> Vec<(String, Value)> {
        let mut seals: Vec<_> = self
            .files()
            .into_iter()
            .filter(|p| p.extension().is_some_and(|s| s == "seal"))
            .map(|p| {
                (
                    p.file_stem().unwrap().to_str().unwrap().to_owned(),
                    serde_json::from_slice::<Value>(&fs::read(&p).unwrap()).unwrap(),
                )
            })
            .collect();
        seals.sort_by_key(|(_, s)| s["length"].as_u64());
        seals
    }

    fn verify(&self, count: usize) {
        let seals = self.seals();
        assert_eq!(seals.len(), count);
        let mut previous = None;
        let mut start = 0;
        for (index, (id, seal)) in seals.into_iter().enumerate() {
            let session = seal["payload"]["identity"]["session_id"].as_str().unwrap();
            let path = self.root.join(format!(".mecha/sessions/{session}.jsonl"));
            let bytes = fs::read(&path).unwrap();
            let end = seal["length"].as_u64().unwrap() as usize;
            let prefix = self.root.join("prefix");
            fs::write(&prefix, &bytes[..end]).unwrap();
            assert_eq!(
                seal["source_digest"],
                mecha_core::fetch::sha256_file(&prefix).unwrap()
            );
            let records: Vec<Value> = std::str::from_utf8(&bytes[start..end])
                .unwrap()
                .lines()
                .map(|line| serde_json::from_str(line).unwrap())
                .collect();
            assert_eq!(records.last().unwrap()["record"], "outcome");
            assert_eq!(
                records.iter().filter(|v| v["record"] == "config").count(),
                1
            );
            let begin: Value = serde_json::from_slice(
                &fs::read(self.authority().join(format!("{id}.begin"))).unwrap(),
            )
            .unwrap();
            assert_eq!(begin["range"]["previous"], json!(previous));
            assert_eq!(begin["range"]["prefix_start"], start);
            start = end;
            previous = Some(id.clone());
            let (sources, _) = success(self.command().args([
                "memory-session",
                "sources",
                "--workspace",
                ".",
                "--run-id",
                &id,
            ]));
            assert_eq!(
                serde_json::from_str::<Value>(&sources).unwrap()["sources"][0]["text"],
                seal["payload"]["originals"][0]["text"]
            );
            if index + 1 == count {
                assert_eq!(end, bytes.len());
            }
        }
    }

    fn files(&self) -> Vec<PathBuf> {
        let mut files: Vec<_> = fs::read_dir(self.authority())
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect();
        files.sort();
        files
    }
}

fn success(cmd: &mut Command) -> (String, String) {
    let out = cmd.output().unwrap();
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert!(out.status.success(), "{stderr}");
    (String::from_utf8(out.stdout).unwrap(), stderr)
}

#[test]
fn task_memory_fresh_resume_and_pick_up_keep_separate_outside_requests() {
    for unattended in [false, true] {
        // Exercise both the existing board tool and a free name.
        let board = Board::new(
            true,
            if unattended {
                "fs_read"
            } else {
                "goal_context"
            },
        );
        success(board.command().args(["memory-session", "init"]));
        let mut work = board.command();
        work.args(["tasks", "work", "task-1", "--note", "Check the crates"]);
        if unattended {
            work.arg("--unattended");
        }
        let (_, stderr) = success(&mut work);
        assert!(!stderr.contains("memory:"), "{stderr}");
        board.verify(1);
        let seals = board.seals();
        let seal = &seals[0].1;
        let payload = &seal["payload"];
        let request = &payload["originals"][0];
        assert_eq!(request["kind"], "UserRequest");
        assert_eq!(request["external"], true);
        let text = request["text"].as_str().unwrap();
        assert!(text.contains("Count the lamps") && text.contains("Check the crates"));
        assert!(seal["attempts"].as_array().unwrap().is_empty());
        let id = payload["identity"]["session_id"].as_str().unwrap();
        let path = board
            .root
            .join(".mecha/sessions")
            .join(format!("{id}.jsonl"));
        let records: Vec<Value> = fs::read_to_string(path)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        let config = records.iter().find(|r| r["record"] == "config").unwrap();
        let tools = config["tools"].as_array().unwrap();
        assert!(tools.contains(&json!("goal_context")));
        assert!(!tools.contains(&json!("kg_task_update")));
        assert!(tools.contains(&json!("ask_user")) && tools.contains(&json!("propose_plan")));
        assert_eq!(records.last().unwrap()["record"], "outcome");
        for (index, extra) in [
            vec!["--note", "Use the gaskets"],
            vec!["--pick-up", "--unattended", "--note", "Use the gaskets"],
            vec![],
        ]
        .into_iter()
        .enumerate()
        {
            let (_, stderr) = success(
                board
                    .command()
                    .args(["tasks", "work", "task-1", "--resume", id])
                    .args(extra),
            );
            assert!(!stderr.contains("memory:"), "{stderr}");
            board.verify(index + 2);
            let seals = board.seals();
            let originals = seals.last().unwrap().1["payload"]["originals"]
                .as_array()
                .unwrap();
            assert_eq!(originals.len(), if index < 2 { 2 } else { 1 });
            assert!(originals
                .iter()
                .all(|p| p["external"] == true && p["kind"] == "UserRequest"));
            let stem = if index == 1 {
                mecha_core::agent::PICK_UP_STEM
            } else {
                mecha_core::agent::HANDOVER_STEM
            };
            assert!(originals[0]["text"].as_str().unwrap().starts_with(stem));
            if index < 2 {
                assert_eq!(originals[1]["text"], "The owner adds: Use the gaskets");
            }
        }
    }
}

#[test]
fn task_memory_only_the_enabled_fresh_task_reports_an_unopenable_store() {
    for (enabled, test) in [(false, false), (true, true), (true, false)] {
        let board = Board::new(enabled, "fs_read");
        let dir = memory_home::dir(&board.root.join(".mecha"));
        fs::write(&dir, "no directory here").unwrap();
        let mut work = board.command();
        if test {
            work.env("MECHA_SESSION_KIND", "test");
        }
        let (stdout, stderr) = success(work.args(["tasks", "work", "task-1", "--unattended"]));
        assert!(stdout.contains("nothing staged."), "{stdout}");
        let lines: Vec<_> = stderr
            .lines()
            .filter(|s| s.starts_with("memory:"))
            .collect();
        if enabled && !test {
            assert_eq!(lines.len(), 1, "{stderr}");
            assert!(lines[0].starts_with("memory: this run was not recorded ("));
        } else {
            assert!(lines.is_empty(), "{stderr}");
        }
        assert_eq!(fs::read_to_string(dir).unwrap(), "no directory here");
    }
}

#[test]
fn question_resume_keeps_only_the_authenticated_answer_local() {
    use mecha_core::questions::{QuestionKind, QuestionStore};
    let board = Board::new(true, "fs_read");
    success(board.command().args(["memory-session", "init"]));
    success(board.command().args(["tasks", "work", "task-1"]));
    let sid = board.seals()[0].1["payload"]["identity"]["session_id"]
        .as_str()
        .unwrap()
        .to_string();
    let workspace = mecha_core::session::Session::read(
        &board.root.join(format!(".mecha/sessions/{sid}.jsonl")),
    )
    .unwrap()
    .meta
    .workspace;
    let questions = QuestionStore::open(board.root.join(".mecha/questions")).unwrap();
    for (i, answer) in ["  Two lamps\nwith gaskets  ", "Check the crates", "Approve"]
        .into_iter()
        .enumerate()
    {
        let mut q = questions
            .park(
                "Which lamps?",
                vec![],
                &sid,
                Some("task-1".into()),
                Some(workspace.clone()),
                Default::default(),
                None,
            )
            .unwrap();
        if i > 0 {
            q.kind = QuestionKind::Plan;
            q.plan = Some(
                serde_json::from_value(json!({"steps":[{"text":"Count crates","by":"mecha"}]}))
                    .unwrap(),
            );
            questions.put(&q).unwrap();
        }
        let args = ["questions", "answer", &q.id, answer];
        let denied = board
            .command()
            .env("MECHA_RUN_POSTURE", "delegated")
            .args(args)
            .output()
            .unwrap();
        assert!(String::from_utf8_lossy(&denied.stderr).contains("Only the owner can answer"));
        assert!(questions.get(&q.id).unwrap().is_open());
        let (_, stderr) = success(board.command().args(args));
        assert!(!stderr.contains("memory:"), "{stderr}");
        board.verify(i + 2);
        let seals = board.seals();
        let ps = seals.last().unwrap().1["payload"]["originals"]
            .as_array()
            .unwrap();
        assert_eq!(ps.len(), if i == 0 { 2 } else { 1 });
        if i == 0 {
            assert_eq!(
                ps[0]["text"],
                "You asked: Which lamps?\n\nThe owner answers: "
            );
            assert_eq!(ps[0]["external"], true);
        }
        let p = ps.last().unwrap();
        assert_eq!(p["kind"], "UserRequest");
        assert_eq!(p["text"], answer);
        assert_eq!(p["external"], false);
        let path = board.root.join(format!(".mecha/sessions/{sid}.jsonl"));
        let bytes = fs::read_to_string(path).unwrap();
        let record: Value = serde_json::from_str(
            bytes
                .lines()
                .nth(p["line"].as_u64().unwrap() as usize - 1)
                .unwrap(),
        )
        .unwrap();
        assert_eq!(
            record.pointer(p["pointer"].as_str().unwrap()).unwrap(),
            answer
        );
    }
}

#[test]
fn failed_task_leaves_no_claim() {
    let board = Board::new(true, "fs_read");
    success(board.command().args(["memory-session", "init"]));
    let before = board.files();
    let config = board.root.join(".mecha/config.toml");
    fs::write(
        &config,
        fs::read_to_string(&config)
            .unwrap()
            .replace("max_output_tokens = 0", "max_output_tokens = 128"),
    )
    .unwrap();
    let output = board
        .command()
        .args(["tasks", "work", "task-1"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(
        stderr.contains("memory: this run was not recorded ("),
        "{stderr}"
    );
    assert_eq!(board.files(), before);
}
