//! Exercise the two stores and the real board protocol. No model or mailbox.
use mecha_core::{
    closure::{Actor, ClosureStore, Surface, POSTURE_ENV},
    mail_events,
    mail_triage::{
        reply::{Reply, Return, OWED},
        TriageStore,
    },
    outbox::OutboxStore,
    testdir::TestDir,
};
use serde_json::{json, Value};
use std::{fs, path::Path, process::Command};

struct Desk(TestDir);

impl Desk {
    fn new() -> Self {
        let root = TestDir::new("reply-desk");
        for d in ["home", "board", "work"] {
            fs::create_dir(root.join(d)).unwrap();
        }
        fs::write(
            root.join("board/board.json"),
            json!({"v":1,"next":1,"tasks":[]}).to_string(),
        )
        .unwrap();
        let server = Path::new(env!("CARGO_MANIFEST_DIR")).join("../eval/fixtures/board_server.py");
        fs::write(
            root.join("home/config.toml"),
            format!(
                r#"
[features]
graph = true
mail = true
[[mcp]]
name = "graph"
command = "python3"
args = [{server:?}]
prefix_tools = false
[mcp.env]
MECHA_FIXTURE_DIR = {:?}
"#,
                root.join("board")
            ),
        )
        .unwrap();
        let desk = Self(root);
        desk.store().put(&serde_json::from_value(json!({
            "thread_id":"maple","account":"desk","state":"classified",
            "from":"sender@example.org","date":"2026-10-01T00:00:00Z","subject":"outside subject",
            "verdict":{"bucket":"respond","urgency":"week","proposed":"reply",
            "request_type":"meeting","one_line":"outside summary"}
        })).unwrap()).unwrap();
        desk
    }
    fn store(&self) -> TriageStore {
        TriageStore::open(self.0.join("home/mail-triage")).unwrap()
    }
    fn command(&self, args: &[&str]) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_mecha"));
        cmd.current_dir(self.0.join("work"))
            .args(args)
            .env("MECHA_HOME", self.0.join("home"))
            .env("MECHA_SESSION_KIND", "test")
            .env_remove(POSTURE_ENV)
            .env_remove("MECHA_OUTBOX_DIR");
        cmd
    }
    fn run(&self, args: &[&str]) -> String {
        let out = self.command(args).output().unwrap();
        assert!(
            out.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    }
    fn board(&self) -> Value {
        serde_json::from_slice::<Value>(&fs::read(self.0.join("board/board.json")).unwrap())
            .unwrap()["tasks"]
            .take()
    }
    fn link(&self) -> Reply {
        self.store()
            .get("desk", "maple")
            .unwrap()
            .reply()
            .unwrap()
            .unwrap()
    }
}

#[test]
fn simultaneous_marks_interrupted_link_done_and_confirmed_send() {
    let d = Desk::new();
    let mark = || {
        d.run(&[
            "mail",
            "reply-after",
            "maple",
            "--who",
            "both",
            "--first",
            "Check the room",
        ])
    };
    std::thread::scope(|s| {
        s.spawn(mark);
        s.spawn(mark);
    });
    let rows = d.board();
    assert_eq!(rows.as_array().unwrap().len(), 1);
    assert_eq!(rows[0]["lane"], "shared");
    assert_eq!(rows[0]["captured_from"]["id"], "maple");
    assert!(!rows[0]["name"].as_str().unwrap().contains("outside"));
    assert!(rows[0]["session"].is_null());
    let store = d.store();
    let mut r = store.get("desk", "maple").unwrap();
    assert_eq!(r.state, OWED);
    let mut link = d.link();
    assert_eq!(link.task.as_deref(), Some("task-fx0001"));
    // Lose the id and the link acknowledgement, retaining the original
    // intent and graph write. A read must reattach, with no second event.
    link.linked = false;
    link.task = None;
    store.lock().unwrap().save(&mut r, &link).unwrap();
    d.run(&["mail", "list", "--json"]);
    assert!(d.link().linked);
    assert_eq!(d.board().as_array().unwrap().len(), 1);
    d.run(&["tasks", "set", "task-fx0001", "--status", "done"]);
    d.run(&["mail", "work-done", "maple"]);
    assert_eq!(d.link().returned, Some(Return::Done));
    assert_eq!(d.board()[0]["status"], "inbox");
    let out = OutboxStore::open(d.0.join("home/outbox")).unwrap();
    let item = out
        .stage_by_owner(
            "mail_reply",
            json!({"account":"desk","thread_id":"maple","body":"outside body"}),
        )
        .unwrap();
    out.begin_delivery(&item.id).unwrap();
    out.resolve(&item.id, "sent", None, Actor::Owner).unwrap();
    for _ in 0..2 {
        d.run(&["mail", "list", "--json"]);
    }
    assert_eq!(d.board()[0]["status"], "done");
    assert_eq!(store.get("desk", "maple").unwrap().state, "acted");
    let moves = ClosureStore::open(d.0.join("home/closures"))
        .unwrap()
        .transitions()
        .unwrap();
    assert_eq!(moves.len(), 1);
    assert_eq!(
        (moves[0].actor, moves[0].surface),
        (Actor::Harness, Surface::Outbox)
    );
    let log = mail_events::Store::in_home(&d.0.join("home"));
    let lines = log.load().unwrap().lines;
    for ev in [
        mail_events::REPLY_OWED,
        mail_events::REPLY_RETURNED,
        mail_events::REPLY_SENT,
    ] {
        assert_eq!(lines.iter().filter(|l| l.event == ev).count(), 1);
    }
    let text = fs::read_to_string(log.path()).unwrap();
    assert!(!text.contains("outside") && !text.contains("Check the room"));
}

#[test]
fn late_drop_mark_again_and_replied_elsewhere() {
    let d = Desk::new();
    d.run(&["mail", "reply-after", "maple", "--due", "2020-01-01"]);
    d.run(&["mail", "list", "--json"]);
    assert_eq!(d.link().returned, Some(Return::Late));
    assert_eq!(d.link().line, "Check availability");
    d.run(&["tasks", "set", "task-fx0001", "--status", "dropped"]);
    assert!(d.store().get("desk", "maple").unwrap().needs_me());
    assert_eq!(d.board()[0]["status"], "dropped");
    d.run(&["mail", "reply-after", "maple", "--who", "mecha"]);
    let args = [
        "mail",
        "replied-elsewhere",
        "maple",
        "--task",
        "task-fx0002",
    ];
    assert!(!d
        .command(&args)
        .env(POSTURE_ENV, "delegated")
        .output()
        .unwrap()
        .status
        .success());
    assert!(!d
        .command(&["mail", "drop-reply", "maple", "--task", "task-fx0001"])
        .output()
        .unwrap()
        .status
        .success());
    d.run(&args);
    d.run(&args);
    assert_eq!(d.board()[1]["status"], "done");
    assert_eq!(d.store().get("desk", "maple").unwrap().state, "acted");
}

#[test]
fn reuses_an_ordinary_capture_and_returns_only_on_a_task_draft() {
    use mecha_core::outbox::TaskMail;
    let d = Desk::new();
    d.run(&["mail", "task", "maple"]);
    d.run(&["mail", "reply-after", "maple", "--who", "mecha"]);
    assert_eq!(d.board().as_array().unwrap().len(), 1);
    let out = OutboxStore::open(d.0.join("home/outbox")).unwrap();
    let mut item = out
        .stage_by_owner(
            "mail__mail_reply",
            json!({"account":"desk","thread_id":"maple","body":"ready"}),
        )
        .unwrap();
    d.run(&["mail", "list", "--json"]);
    assert!(d.link().returned.is_none());
    // Restore the wire record the first-party mail adapter leaves on
    // staging from the linked task. No run transcript is present.
    item.task_mail = Some(TaskMail {
        task: "task-fx0001".into(),
        server: "mail".into(),
    });
    fs::write(
        out.root().join(format!("{}.json", item.id)),
        serde_json::to_vec(&item).unwrap(),
    )
    .unwrap();
    let list = d.run(&["tasks", "list", "--closed", "--json"]);
    let board: Value = serde_json::from_str(&list).unwrap();
    assert_eq!(board["items"][0]["reply_owed"]["returned"], "draft");
    assert_eq!(board["items"][0]["status"], "inbox");
    let r = d.store().get("desk", "maple").unwrap();
    assert!(r.needs_me());
    assert_eq!(r.rest[mecha_core::mail_triage::DRAFT_SESSION], item.id);
}
