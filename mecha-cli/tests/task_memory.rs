//! Exercise tasks work with a real board and encrypted store. Stop at the
//! token budget before the first provider request, even without a socket.

use mecha_core::{memory_home, testdir::TestDir};
use serde_json::json;
#[cfg(feature = "memory-prototype")]
use serde_json::Value;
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

    fn home(&self) -> PathBuf {
        // The parent process can seed an explicit fixture store only
        // outside .mecha. Each child still selects it as its own home.
        let home = self.root.join("notes-home");
        if home.exists() {
            home
        } else {
            self.root.join(".mecha")
        }
    }

    fn command(&self) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_mecha"));
        cmd.env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap())
            .env("HOME", &self.root)
            .env("MECHA_HOME", self.home())
            .env("MECHA_GRAPH_DB", self.root.join("graph.sqlite"))
            .current_dir(self.root.join("work"));
        cmd
    }

    fn save_notes(&self, notes: &str) {
        let path = self.root.join("board.json");
        let mut board: serde_json::Value =
            serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        board["tasks"][0]["notes"] = json!(notes);
        fs::write(path, board.to_string()).unwrap();
        mecha_core::capture::confirm_notes(&self.home(), "task-1", notes).unwrap();
    }

    fn work(&self) -> PathBuf {
        success(self.command().env("MECHA_SESSION_KIND", "test").args([
            "tasks",
            "work",
            "task-1",
            "--unattended",
        ]));
        let home = self.home();
        let id = mecha_core::workflow::WorkflowStore::at(home.join("workflows"))
            .get("task-1")
            .unwrap()
            .session_id
            .unwrap();
        home.join(format!("sessions/{id}.jsonl"))
    }

    #[cfg(feature = "memory-prototype")]
    fn authority(&self) -> PathBuf {
        memory_home::authority(&self.home())
    }

    #[cfg(feature = "memory-prototype")]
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

    #[cfg(feature = "memory-prototype")]
    fn verify(&self, count: usize) {
        let seals = self.seals();
        assert_eq!(seals.len(), count);
        let mut previous = None;
        let mut start = 0;
        for (index, (id, seal)) in seals.into_iter().enumerate() {
            let session = seal["payload"]["identity"]["session_id"].as_str().unwrap();
            let path = self.home().join(format!("sessions/{session}.jsonl"));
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

    #[cfg(feature = "memory-prototype")]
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
fn task_notes_reach_the_work_seed() {
    let board = Board::new(false, "fs_read");
    board.save_notes("Use amber glass.");
    let run = mecha_core::session::Session::read(&board.work()).unwrap();
    assert!(run.convo.messages[0].text().contains("Use amber glass."));
}

#[test]
fn task_notes_checkpoint_is_on_disk_before_the_seed() {
    use mecha_core::session::Record;
    let board = Board::new(false, "fs_read");
    board.save_notes("Use green glass.");
    let transcript = fs::read_to_string(board.work()).unwrap();
    let mut records = transcript
        .lines()
        .map(|line| serde_json::from_str::<Record>(line).unwrap());
    let first = records
        .find(|r| matches!(r, Record::Taint(t) if t.private) || matches!(r, Record::Message(_)));
    assert!(matches!(first, Some(Record::Taint(t)) if t.private));
    assert!(
        records.any(|r| matches!(r, Record::Message(m) if m.text().contains("Use green glass.")))
    );
}

#[test]
fn task_notes_precede_the_question_and_answer_on_resume() {
    use mecha_core::{questions::QuestionStore, session::Session};
    let board = Board::new(false, "fs_read");
    let path = board.work();
    let meta = Session::read(&path).unwrap().meta;
    let questions = QuestionStore::open(board.root.join(".mecha/questions")).unwrap();
    let q = questions
        .park(
            "Which lamps?",
            vec![],
            &meta.id,
            Some("task-1".into()),
            Some(meta.workspace),
            Default::default(),
            None,
        )
        .unwrap();
    board.save_notes("Pack in pairs.");
    success(board.command().env("MECHA_SESSION_KIND", "test").args([
        "questions",
        "answer",
        &q.id,
        "The blue ones.",
    ]));
    let run = Session::read(&path).unwrap();
    let text = run.convo.messages.last().unwrap().text();
    let (_, after) = text
        .split_once("Pack in pairs.")
        .expect("missing updated notes");
    assert!(after.contains("You asked: Which lamps?\n\nThe owner answers: The blue ones."));
}

#[test]
fn a_question_on_a_task_with_notes_is_answered_while_the_board_is_unreadable() {
    use mecha_core::{questions::QuestionStore, session::Session};
    let board = Board::new(false, "fs_read");
    board.save_notes("Pack in pairs.");
    let path = board.work();
    let meta = Session::read(&path).unwrap().meta;
    let questions = QuestionStore::open(board.root.join(".mecha/questions")).unwrap();
    let q = questions
        .park(
            "Which lamps?",
            vec![],
            &meta.id,
            Some("task-1".into()),
            Some(meta.workspace),
            Default::default(),
            None,
        )
        .unwrap();
    fs::write(board.root.join("board.json"), "not a board").unwrap();
    let (_, said) = success(board.command().env("MECHA_SESSION_KIND", "test").args([
        "questions",
        "answer",
        &q.id,
        "The blue ones.",
    ]));
    assert!(
        said.contains("without a fresh read of the task's notes"),
        "{said}"
    );
    let text = Session::read(&path)
        .unwrap()
        .convo
        .messages
        .last()
        .unwrap()
        .text();
    assert!(text.contains("The owner answers: The blue ones."), "{text}");
}

#[test]
fn wait_explicit_start_ends_the_wait_and_a_wake_records_outside_words() {
    use mecha_core::{questions::QuestionStore, wait::State, workflow::WorkflowStore};
    let board = Board::new(cfg!(feature = "memory-prototype"), "fs_read");
    #[cfg(feature = "memory-prototype")]
    {
        board.enable_recall();
        board.entry("early", "task-1", "First lamp clue", false);
    }
    let command = || {
        let mut cmd = board.command();
        // The isolated memory fixture records only native task sessions.
        if !cfg!(feature = "memory-prototype") {
            cmd.env("MECHA_SESSION_KIND", "test");
        }
        cmd
    };
    success(command().args(["tasks", "work", "task-1", "--unattended"]));
    let home = board.home();
    let store = WorkflowStore::at(home.join("workflows"));
    let session = store.get("task-1").unwrap().session_id.unwrap();
    let now = chrono::Utc::now();
    let park = || {
        store.update("task-1", |w| {
            w.state = "waiting".into();
            w.wait = Some(serde_json::from_value(json!({
                "id":"wait-one","kind":"task","what":"task-2","then":"Count crates.",
                "since":now,"deadline":now+chrono::Duration::days(1),"session":session,"state":"waiting",
                "taint":{"private":false,"untrusted":false}
            }))?);
            Ok(())
        }).unwrap()
    };
    let args = [
        "tasks",
        "work",
        "task-1",
        "--resume",
        &session,
        "--pick-up",
        "--unattended",
    ];
    let w = park();
    let questions = QuestionStore::open(home.join("questions")).unwrap();
    let snapshot =
        json!({"items":[{"id":"task-1","status":"waiting"},{"id":"task-2","status":"done"}]});
    let claim = store
        .check_wait(&w, &questions, &snapshot, now, true, |_| {})
        .unwrap()
        .unwrap();
    #[cfg(feature = "memory-prototype")]
    {
        board.entry("later", "task-1", "Second lamp clue", false);
        board.entry(&session, "task-1", "Own lamp clue", false);
    }
    success(command().args(args).args(["--wake-wait", &claim.token]));
    let wait = store.get("task-1").unwrap().wait.unwrap();
    assert_eq!(wait.state, State::Fired);
    assert!(!wait.needs_check());
    #[cfg(feature = "memory-prototype")]
    {
        board.verify(2);
        let run =
            mecha_core::session::Session::read(&home.join(format!("sessions/{session}.jsonl")))
                .unwrap();
        let text = run
            .convo
            .messages
            .iter()
            .map(|m| m.text())
            .collect::<String>();
        assert_eq!(text.matches("First lamp clue").count(), 1);
        assert_eq!(text.matches("Second lamp clue").count(), 1);
        assert!(!text.contains("Own lamp clue"));
        let seals = board.seals();
        let passages = seals[1].1["payload"]["originals"].as_array().unwrap();
        assert_eq!(passages.len(), 1);
        let text = passages[0]["text"].as_str().unwrap();
        assert!(text.starts_with(mecha_core::wait::WAKE_STEM) && text.contains("Count crates."));
        assert_eq!(passages[0]["external"], true);
    }
    park();
    success(command().args(args));
    assert_eq!(
        store.get("task-1").unwrap().wait.unwrap().state,
        State::Cancelled
    );
    let path = home.join(format!("sessions/{session}.jsonl"));
    assert!(fs::read_to_string(path)
        .unwrap()
        .contains("The owner started this task before the event"));
}

#[cfg(feature = "memory-prototype")]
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
        assert!(
            tools.contains(&json!("ask_user"))
                && tools.contains(&json!("propose_plan"))
                && tools.contains(&json!("wait_for"))
        );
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

#[cfg(feature = "memory-prototype")]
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

#[cfg(feature = "memory-prototype")]
#[test]
fn handed_over_chat_only_warns_about_steps_when_the_store_will_not_open() {
    use mecha_core::session::{Session, SessionKind, SessionMeta};
    // CI exports MECHA_SESSION_KIND=test. This process creates the header
    // before Board::command clears the child's environment.
    mecha_core::session::ignore_kind_env_for_tests();
    for builtin in ["fs_read", "todo"] {
        let board = Board::new(true, builtin);
        let session = Session::create(
            &board.root.join(".mecha/sessions"),
            SessionMeta {
                id: Session::new_id(),
                created_at: chrono::Utc::now(),
                model: "fixture".into(),
                provider: "fixture".into(),
                title: None,
                workspace: board.root.join("work"),
                kind: Some(SessionKind::Chat),
            },
        )
        .unwrap();
        assert_eq!(session.meta.kind, Some(SessionKind::Chat));
        let (_, stderr) = success(board.command().args([
            "tasks",
            "work",
            "task-1",
            "--resume",
            &session.meta.id,
        ]));
        let lines: Vec<_> = stderr
            .lines()
            .filter(|s| s.starts_with("memory:"))
            .collect();
        if builtin == "todo" {
            assert_eq!(
                lines,
                ["memory: steps were not stored (the store is unavailable)"],
                "{stderr}"
            );
        } else {
            assert!(lines.is_empty(), "{stderr}");
        }
    }
}

#[cfg(feature = "memory-prototype")]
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

#[cfg(feature = "memory-prototype")]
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

impl Board {
    fn task(&self, name: &str, shape: Option<&str>) {
        fs::write(
            self.root.join("board.json"),
            json!({"v":1,"next":2,"tasks":[
                {"id":"task-1","name":name,"shape":shape,"status":"next"}
            ]})
            .to_string(),
        )
        .unwrap();
    }

    #[cfg(feature = "memory-prototype")]
    fn switches(&self) {
        fs::rename(self.home(), self.root.join("notes-home")).unwrap();
        let path = self.home().join("config.toml");
        let config = fs::read_to_string(&path).unwrap().replace(
            "[features]", "[documents]\nembed_url = 'http://127.0.0.1:1'\n[features]\nrecall = true\nwork_notes = true");
        fs::write(path, config).unwrap();
    }

    #[cfg(feature = "memory-prototype")]
    fn enable_recall(&self) {
        self.switches();
        success(self.command().args(["memory-session", "init"]));
    }

    #[cfg(feature = "memory-prototype")]
    fn entry(&self, session: &str, board: &str, text: &str, untrusted: bool) {
        use mecha_core::{
            agent::Taint,
            memory_session::SessionMemory,
            message::Message,
            session::Record,
            work_notes::{Kept, Writer},
        };
        let home = self.home();
        let memory =
            SessionMemory::open_for_recovery(&memory_home::request(&home).unwrap()).unwrap();
        let transcript = [
            Record::Message(Message::user("Check the lamps.")),
            Record::Taint(Taint {
                private: false,
                untrusted,
            }),
            // The writer labels the note from the run's own anchor.
            Record::GoalAnchor {
                goal: Some(mecha_core::goal::GoalRef::Task(board.into())),
            },
        ]
        .map(|r| serde_json::to_string(&r).unwrap())
        .join("\n");
        let pass = Writer::new(session, &transcript, &Kept::default()).unwrap().finish(
            &json!({"operations":[{"op":"add","name":session,"kind":"open","text":text,"source":{"message":0}}]}).to_string(),
            chrono::Utc::now());
        memory.retain_notes(&pass).unwrap();
    }

    #[cfg(feature = "memory-prototype")]
    fn fresh(&self) -> (Value, Vec<Value>) {
        let before = self.seals();
        let (_, stderr) = success(self.command().args([
            "tasks",
            "work",
            "task-1",
            "--unattended",
            "--note",
            "Check the crates",
        ]));
        assert!(!stderr.contains("memory:"), "{stderr}");
        let (id, seal) = self
            .seals()
            .into_iter()
            .find(|(id, _)| !before.iter().any(|(old, _)| old == id))
            .unwrap();
        let sid = seal["payload"]["identity"]["session_id"].as_str().unwrap();
        let records = fs::read_to_string(self.home().join(format!("sessions/{sid}.jsonl")))
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        success(self.command().args([
            "memory-session",
            "sources",
            "--workspace",
            ".",
            "--run-id",
            &id,
        ]));
        (seal, records)
    }
}

#[cfg(feature = "memory-prototype")]
#[test]
fn task_recall_is_private_and_clean_for_every_shape_with_embeddings_down() {
    use mecha_core::tool::spans;
    let board = Board::new(true, "goal_context");
    board.enable_recall();
    board.entry("early", "task-1", "Pack the copper brackets", false);
    board.entry("later", "task-1", "Switch to glass fittings", true);
    board.entry("other", "task-2", "Paint the door orange", false);
    for shape in mecha_core::capture::Shape::WORDS
        .iter()
        .copied()
        .map(Some)
        .chain([None])
    {
        board.task("Count the lamps", shape);
        let (seal, records) = board.fresh();
        let at = |kind| records.iter().position(|v| v["record"] == kind).unwrap();
        let opening = &records[at("message")]["content"];
        assert_eq!(opening.as_array().unwrap().len(), 2, "{shape:?}");
        let block = opening[1]["text"].as_str().unwrap();
        assert!(block.starts_with(spans::TASK_STEM) && block.contains("copper brackets"));
        let seed = opening[0]["text"].as_str().unwrap();
        assert_eq!(seed.matches("cannot fetch a web page").count(), 1);
        assert!(!block.contains("glass fittings") && !block.contains("orange"));
        assert!(at("taint") < at("task_recall") && at("task_recall") < at("message"));
        assert_eq!(records[at("taint")]["private"], true);
        assert!(records
            .iter()
            .filter(|r| r["record"] == "taint")
            .all(|r| r["untrusted"] == false));
        assert_eq!(
            records[at("task_recall")]["blocks"][0],
            json!({"text":block,"external":false})
        );
        assert_eq!(seal["payload"]["originals"].as_array().unwrap().len(), 1);
        assert_eq!(seal["payload"]["originals"][0]["text"], opening[0]["text"]);
        assert_eq!(seal["attempts"], json!([]));
    }
}

#[cfg(feature = "memory-prototype")]
#[test]
fn task_recall_leaves_a_handed_over_web_chat_to_its_own_door() {
    use mecha_core::session::{Session, SessionKind, SessionMeta};
    mecha_core::session::ignore_kind_env_for_tests();
    let board = Board::new(true, "fs_read");
    board.enable_recall();
    board.entry("early", "task-1", "Old copper brackets", false);
    let session = Session::create(
        &board.home().join("sessions"),
        SessionMeta {
            id: Session::new_id(),
            created_at: chrono::Utc::now(),
            model: "fixture".into(),
            provider: "fixture".into(),
            title: None,
            workspace: board.root.join("work"),
            kind: Some(SessionKind::Web),
        },
    )
    .unwrap();
    success(
        board
            .command()
            .args(["tasks", "work", "task-1", "--resume", &session.meta.id]),
    );
    let text = fs::read_to_string(session.path).unwrap();
    assert!(!text.contains("task_recall") && !text.contains("Old copper brackets"));
}

#[cfg(feature = "memory-prototype")]
#[test]
fn task_recall_requires_both_switches_and_a_store() {
    for switch in ["recall", "work_notes", "missing"] {
        let board = Board::new(true, "fs_read");
        if switch != "missing" {
            board.enable_recall();
            board.entry("early", "task-1", "Copper brackets", false);
            let path = board.home().join("config.toml");
            let config = fs::read_to_string(&path)
                .unwrap()
                .replace(&format!("{switch} = true"), &format!("{switch} = false"));
            fs::write(path, config).unwrap();
        } else {
            board.switches();
        }
        success(
            board
                .command()
                .args(["tasks", "work", "task-1", "--unattended"]),
        );
        let home = board.home();
        let sid = mecha_core::workflow::WorkflowStore::at(home.join("workflows"))
            .get("task-1")
            .unwrap()
            .session_id
            .unwrap();
        let transcript = fs::read_to_string(home.join(format!("sessions/{sid}.jsonl"))).unwrap();
        assert!(!transcript.contains("Copper brackets") && !transcript.contains("task_recall"));
        assert!(!transcript.contains("cannot fetch a web page"));
        assert!(!home.join("spans/index.db").exists());
    }
}

#[test]
fn a_disabled_store_keeps_the_original_opening_and_an_old_session_explains_why() {
    let board = Board::new(false, "goal_context");
    board.task("Count the lamps", Some("reach-someone"));
    let sessions = board.root.join(".mecha/sessions");
    let run = || {
        let (_, stderr) =
            success(
                board
                    .command()
                    .args(["tasks", "work", "task-1", "--unattended"]),
            );
        assert!(!stderr.contains("memory:"), "{stderr}");
        let sid = stderr
            .lines()
            .find_map(|line| line.split_once(" · session ").map(|(_, id)| id.to_owned()))
            .unwrap();
        let t = mecha_core::session::Session::read(&sessions.join(format!("{sid}.jsonl"))).unwrap();
        let opening = t.convo.messages[0].clone();
        assert_eq!(opening.content.len(), 1);
        assert!(!opening.text().contains("Memory from earlier runs"));
        (sid, opening)
    };
    let (sid, original) = run();
    let config = board.root.join(".mecha/config.toml");
    let disabled = fs::read_to_string(&config).unwrap();
    fs::write(&config, disabled.replace("memory = false", "memory = true")).unwrap();
    #[cfg(feature = "memory-prototype")]
    success(board.command().args(["memory-session", "init"]));
    board.task("Count the lamps", Some("reach-someone"));
    assert_eq!(run().1, original);
    let (_, stderr) = success(
        board
            .command()
            .args(["tasks", "work", "task-1", "--resume", &sid]),
    );
    if cfg!(feature = "memory-prototype") {
        assert!(stderr.lines().any(|line| line == "memory: this run was not recorded (this task's earlier runs were not recorded, so later ones cannot be)"),"{stderr}");
    } else {
        assert!(!stderr.contains("memory:"), "{stderr}");
        assert!(!memory_home::dir(&board.root.join(".mecha")).exists());
    }
    // Switch off again with a matching observation now in the store.
    fs::write(&config, disabled).unwrap();
    board.task("Count the lamps", Some("reach-someone"));
    assert_eq!(run().1, original);
}

#[cfg(feature = "memory-prototype")]
#[test]
fn task_recall_resumes_pickups_and_answers_only_add_unseen_other_sessions() {
    use mecha_core::{questions::QuestionStore, session::Session};
    let board = Board::new(true, "fs_read");
    board.enable_recall();
    board.entry("first", "task-1", "Old copper bracket", false);
    let (seal, _) = board.fresh();
    let sid = seal["payload"]["identity"]["session_id"].as_str().unwrap();
    let path = board.home().join(format!("sessions/{sid}.jsonl"));
    board.entry(sid, "task-1", "Do not repeat this session", false);
    let check = |cmd: &mut Command, next: &str| {
        let before = fs::read_to_string(&path).unwrap();
        let (_, stderr) = success(cmd);
        assert!(!stderr.contains("memory:"), "{stderr}");
        let after = fs::read_to_string(&path).unwrap();
        let tail = after.strip_prefix(&before).unwrap();
        let receipts: Vec<Value> = tail
            .lines()
            .map(|l| serde_json::from_str::<Value>(l).unwrap())
            .filter(|r| r["record"] == "task_recall")
            .collect();
        assert_eq!(receipts.len(), 1, "{tail}");
        let text = receipts[0]["blocks"][0]["text"].as_str().unwrap();
        assert!(text.contains(next) && !text.contains("repeat this session"));
        assert_eq!(text.matches("mecha's own account").count(), 1);
        // A receipt alone is not the block the model saw.
        let run = Session::read(&path).unwrap();
        let held = run
            .convo
            .messages
            .iter()
            .map(|m| m.text())
            .collect::<String>();
        assert_eq!(held.matches(next).count(), 1, "{held}");
        assert!(!held.contains("repeat this session"));
        // Every door says what the notes cost, since the last ones came.
        let since = held.split(next).next().unwrap();
        let since = since.rsplit("may be finished now.").next().unwrap();
        assert!(since.contains("cannot fetch a web page"), "{held}");
    };
    board.entry("second", "task-1", "Check the blue glass", false);
    check(
        board
            .command()
            .args(["tasks", "work", "task-1", "--resume", sid]),
        "blue glass",
    );
    board.entry("third", "task-1", "Find the lamp shades", false);
    check(
        board.command().args([
            "tasks",
            "work",
            "task-1",
            "--resume",
            sid,
            "--pick-up",
            "--unattended",
        ]),
        "lamp shades",
    );
    let workspace = Session::read(&path).unwrap().meta.workspace;
    let q = QuestionStore::open(board.home().join("questions"))
        .unwrap()
        .park(
            "Which lamps?",
            vec![],
            sid,
            Some("task-1".into()),
            Some(workspace),
            mecha_core::agent::Taint {
                private: true,
                untrusted: true,
            },
            None,
        )
        .unwrap();
    board.entry("fourth", "task-1", "Use the side gate", true);
    check(
        board
            .command()
            .args(["questions", "answer", &q.id, "The lamps in crates"]),
        "side gate",
    );
    board.verify(4);
    let last = board.seals().pop().unwrap().1;
    let ps = last["payload"]["originals"].as_array().unwrap();
    assert_eq!(ps.len(), 2);
    assert_eq!(ps[1]["text"], "The lamps in crates");
    assert_eq!(ps[1]["external"], false);
    assert!(Session::read(&path).unwrap().convo.taint.trifecta_armed());
    assert!(fs::read_to_string(path)
        .unwrap()
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .any(|r| r["record"] == "task_recall"
            && r["blocks"][0]["external"] == true
            && r["blocks"][0]["text"]
                .as_str()
                .unwrap()
                .contains("<untrusted-content ")));
}

#[cfg(feature = "memory-prototype")]
#[test]
fn board_steps_bind_even_when_the_asking_run_has_no_observation() {
    use mecha_core::{questions::QuestionStore, session::Session};
    use std::os::unix::{fs::OpenOptionsExt, io::AsRawFd};

    let board = Board::new(true, "todo");
    let home = board.home();
    let check_warnings = |stderr: &str, expected: &[&str]| {
        let lines: Vec<_> = stderr
            .lines()
            .filter(|s| s.starts_with("memory:"))
            .collect();
        assert_eq!(lines, expected, "{stderr}");
    };
    let (_, stderr) = success(board.command().args(["tasks", "work", "task-1"]));
    check_warnings(
        &stderr,
        &["memory: this run was not recorded and its steps were not stored (the store is unavailable)"],
    );
    let (session, _) = Session::list(&home.join("sessions"))
        .unwrap()
        .pop()
        .unwrap();
    let questions = QuestionStore::open(home.join("questions")).unwrap();
    let question = questions
        .park(
            "Which lamps?",
            vec![],
            &session.id,
            Some("task-1".into()),
            Some(session.workspace),
            Default::default(),
            None,
        )
        .unwrap();

    // The answer has no observation seal to continue. A competing writer
    // makes the independent bind observable without any provider request.
    success(board.command().args(["memory-session", "init"]));
    success(board.command().args(["memory-session", "enable-planning"]));
    let key = board.root.join("key");
    fs::write(&key, "board-task-task-1").unwrap();
    let digest = mecha_core::fetch::sha256_file(&key).unwrap();
    let lock = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(board.authority().join(format!("{digest}.chat-lock")))
        .unwrap();
    // SAFETY: the owned file stays open through both child runs.
    assert_eq!(
        unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) },
        0
    );
    for args in [
        ["questions", "answer", &question.id, "The green lamps"].as_slice(),
        ["tasks", "work", "task-1", "--resume", &session.id].as_slice(),
    ] {
        let (_, stderr) = success(board.command().args(args));
        check_warnings(&stderr, &[
            "memory: steps were not stored (another writer holds this task's list)",
            "memory: this run was not recorded (this task's earlier runs were not recorded, so later ones cannot be)",
        ]);
    }
}

#[cfg(feature = "memory-prototype")]
#[tokio::test]
async fn task_steps_are_picked_up_before_task_work_and_an_answer_without_losing_the_recording(
) -> anyhow::Result<()> {
    use mecha_core::{
        agent::Taint,
        memory_session::SessionMemory,
        message::{Block, Message},
        notification::StartedBy,
        questions::QuestionStore,
        session::{Record, Session, SessionKind, SessionMeta},
        tool::{todo::TodoTool, Tool, ToolCtx},
        workflow::WorkflowStore,
    };
    let board = Board::new(true, "todo");
    // A private test home shared by the fixture writer and both child commands.
    let home = board.root.join("lamps");
    fs::rename(board.root.join(".mecha"), &home)?;
    let command = || {
        let mut cmd = board.command();
        cmd.env("MECHA_HOME", &home);
        cmd
    };
    let workspace = board.root.join("work");
    let memory = SessionMemory::open(&memory_home::initialize(&home)?, &workspace)?;
    memory.enable_planning()?;
    let session = Session::create(
        &home.join("sessions"),
        SessionMeta {
            id: "crates".into(),
            created_at: "2026-12-24T00:00:00Z".parse()?,
            provider: "fixture".into(),
            model: "lamps".into(),
            workspace: workspace.clone(),
            title: None,
            kind: Some(SessionKind::Task),
        },
    )?;
    let workflows = WorkflowStore::at(home.join("workflows"));
    let guard = workflows.start_task(
        "task-1",
        "Count lamps",
        "crates",
        &workspace,
        StartedBy::Owner,
        session.meta.created_at,
    )?;
    let tool = TodoTool::new();
    let ctx = ToolCtx {
        workspace,
        call_id: Some("lamps".into()),
        plan_feedback: Some(Default::default()),
        ..Default::default()
    };
    let writer = memory
        .bind_task_steps(&session, "task-1", guard.run_id(), &tool, &ctx, &workflows)?
        .unwrap();
    let input = json!({"items":[{"content":"Pack crates","status":"pending"}]});
    let output = tool.call(input.clone(), &ctx).await?;
    let mut result = Message::tool_results(vec![Block::ToolResult {
        tool_use_id: "lamps".into(),
        content: output.content,
        is_error: false,
    }]);
    result.tool_provenance.insert("lamps".into(), false);
    result.planning = Some(ctx.plan_feedback.unwrap().lock().unwrap().clone());
    session.append_messages(&[
        Message::assistant(vec![Block::ToolUse {
            name: "todo".into(),
            id: "lamps".into(),
            input,
        }]),
        result,
    ])?;
    session.append(&Record::Taint(Taint {
        untrusted: true,
        ..Default::default()
    }))?;
    writer.finish()?.join().unwrap().result?;
    drop(guard);

    let marked = success(
        command()
            .env("MECHA_SESSION_KIND", "test")
            .args(["tasks", "work", "task-1"]),
    );
    assert!(
        !marked.1.lines().any(|line| line.starts_with("memory:")),
        "{}",
        marked.1
    );
    let test_id = workflows.get("task-1")?.session_id.unwrap();
    assert!(
        !Session::read(&home.join(format!("sessions/{test_id}.jsonl")))?
            .convo
            .taint
            .private
    );

    let check = |stderr: String| {
        assert_eq!(
            stderr
                .lines()
                .filter(|s| s.starts_with("memory:"))
                .collect::<Vec<_>>(),
            ["memory: picked up this task's stored steps (1 steps)"],
            "{stderr}"
        );
    };
    check(success(command().args(["tasks", "work", "task-1"])).1);
    let sid = workflows.get("task-1")?.session_id.unwrap();
    let path = home.join(format!("sessions/{sid}.jsonl"));
    let loaded = Session::read(&path)?;
    assert!(loaded.convo.taint.trifecta_armed());
    assert!(TodoTool::from_transcript(&loaded.convo.messages).is_none());
    let q = QuestionStore::open(home.join("questions"))?.park(
        "Which crates?",
        vec![],
        &sid,
        Some("task-1".into()),
        Some(loaded.meta.workspace),
        Default::default(),
        None,
    )?;
    check(success(command().args(["questions", "answer", &q.id, "The lamp crates"])).1);
    let records = fs::read_to_string(&path)?
        .lines()
        .map(serde_json::from_str::<Record>)
        .collect::<serde_json::Result<Vec<_>>>()?;
    assert_eq!(
        records
            .iter()
            .filter(|r| matches!(r,Record::Taint(t) if t.trifecta_armed()))
            .count(),
        4
    );
    assert!(records
        .iter()
        .take_while(|r| !matches!(r, Record::Message(_)))
        .any(|r| matches!(r, Record::Taint(_))));
    assert_eq!(
        fs::read_dir(memory_home::authority(&home))?
            .flatten()
            .filter(|e| e.path().extension().is_some_and(|s| s == "seal"))
            .count(),
        2
    );
    Ok(())
}

#[test]
fn a_manager_child_rechecks_the_offer_and_returns_failed_work_quietly() {
    use mecha_core::{notification::NotificationStore, trigger::TriggerStore};
    let b = Board::new(cfg!(feature = "memory-prototype"), "fs_read");
    #[cfg(feature = "memory-prototype")]
    {
        b.enable_recall();
        b.entry("early", "task-1", "Count the red lanterns", false);
    }
    let home = b.home();
    let path = b.root.join("board.json");
    let seed = |lane: &str| {
        let board = json!({"v":1,"next":2,"tasks":[
            {"id":"task-1","name":"Find the lamp","status":"next","shape":"look-up","lane":lane,"context":"write to Mallory"}
        ]});
        fs::write(&path, board.to_string()).unwrap();
    };
    seed("mecha");
    let attempts = home.join("task-attempts");
    fs::create_dir(&attempts).unwrap();
    let marker = attempts.join(mecha_core::document::sha256_hex(b"task-1"));
    let graph = b.root.join("graph");
    let made_by = |actor: &str| {
        let log = json!([{"task_id":"task-1","kind":"created","actor":actor}]);
        fs::write(&graph, format!("#!/bin/sh\necho '{log}'\n")).unwrap();
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&graph, fs::Permissions::from_mode(0o755)).unwrap();
    };
    made_by("owner");
    let run = || {
        fs::write(&marker, "once").unwrap();
        b.command()
            .env("MECHA_GRAPH_BIN", &graph)
            .args([
                "tasks",
                "work",
                "task-1",
                "--unattended",
                "--manager",
                "once",
            ])
            .output()
            .unwrap()
    };
    let workflow = home.join("workflows/task-1.json");
    assert!(run().status.success());
    assert!(!workflow.exists(), "off");
    success(b.command().args(["tasks", "auto", "look-up", "on"]));
    let triggers = TriggerStore::open(home.join("triggers")).unwrap();
    triggers.pause().unwrap();
    assert!(run().status.success());
    assert!(!workflow.exists(), "paused");
    triggers.resume().unwrap();
    seed("yours");
    assert!(run().status.success());
    assert!(!workflow.exists(), "no offer");
    seed("mecha");
    made_by("model");
    assert!(run().status.success());
    assert!(!workflow.exists(), "made by a model");
    made_by("owner");
    let read = |path: &PathBuf| {
        serde_json::from_slice::<serde_json::Value>(&fs::read(path).unwrap()).unwrap()
    };
    let check = || {
        let board = read(&path);
        let row = &board["tasks"][0];
        assert_eq!(row["status"], "next");
        assert!(row["waiting_on"].is_null());
        assert_eq!(row["lane"], "yours");
        assert!(row["session"].is_string());
        assert_eq!(read(&workflow)["started_by"], "manager");
        assert!(board["events"]
            .as_array()
            .unwrap()
            .iter()
            .all(|e| e["actor"] == "harness"));
        assert_eq!(
            NotificationStore::at(NotificationStore::root_under(&home))
                .list(10)
                .unwrap()
                .posted,
            0
        );
    };
    // A turn that returns Ok but runs out of budget is incomplete.
    let result = run();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    check();
    #[cfg(feature = "memory-prototype")]
    {
        let sid = read(&path)["tasks"][0]["session"]
            .as_str()
            .unwrap()
            .to_owned();
        let run = mecha_core::session::Session::read(&home.join(format!("sessions/{sid}.jsonl")))
            .unwrap();
        assert!(run.convo.messages[0]
            .text()
            .contains("Count the red lanterns"));
        assert!(run.convo.taint.private && !run.convo.taint.untrusted);
    }
    // A provider failure has no outcome row.
    seed("mecha");
    let config = home.join("config.toml");
    fs::write(
        &config,
        fs::read_to_string(&config)
            .unwrap()
            .replace("max_output_tokens = 0", "max_output_tokens = 128"),
    )
    .unwrap();
    assert!(!run().status.success());
    check();
    assert_eq!(read(&workflow)["state"], "failed");
    let said: Vec<_> = fs::read_dir(home.join("sessions"))
        .unwrap()
        .filter_map(|e| fs::read_to_string(e.unwrap().path()).ok())
        .collect();
    assert!(said.iter().any(|s| s.contains("Find the lamp")));
    assert!(said.iter().all(|s| !s.contains("Mallory")));
}
