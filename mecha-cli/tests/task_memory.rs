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
fn task_memory_fresh_task_keeps_one_outside_request_and_resume_adds_nothing() {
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
        let files = board.files();
        let seals: Vec<_> = files
            .iter()
            .filter(|p| p.extension().is_some_and(|s| s == "seal"))
            .collect();
        assert_eq!(seals.len(), 1, "{files:?} {stderr}");
        let seal: Value = serde_json::from_slice(&fs::read(seals[0]).unwrap()).unwrap();
        let payload = &seal["payload"];
        let request = &payload["originals"][0];
        assert_eq!(request["kind"], "UserRequest");
        assert_eq!(request["external"], true);
        let text = request["text"].as_str().unwrap();
        assert!(text.contains("Count the lamps") && text.contains("Check the crates"));
        assert!(seal["attempts"].as_array().unwrap().is_empty());
        // The sealed observation actually reached the store.
        let (sources, _) = success(board.command().args([
            "memory-session",
            "sources",
            "--workspace",
            ".",
            "--run-id",
            seals[0].file_stem().unwrap().to_str().unwrap(),
        ]));
        assert_eq!(
            serde_json::from_str::<Value>(&sources).unwrap()["sources"][0]["text"],
            text
        );

        let id = payload["identity"]["session_id"].as_str().unwrap();
        let path = board
            .root
            .join(".mecha/sessions")
            .join(format!("{id}.jsonl"));
        // The rest of work must leave the entire sealed session intact.
        assert_eq!(
            seal["source_digest"],
            mecha_core::fetch::sha256_file(&path).unwrap()
        );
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
        let (_, stderr) = success(
            board
                .command()
                .args(["tasks", "work", "task-1", "--resume", id]),
        );
        assert!(!stderr.contains("memory:"), "{stderr}");
        assert_eq!(board.files(), files);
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
