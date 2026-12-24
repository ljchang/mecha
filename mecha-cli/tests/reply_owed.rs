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
    fn empty() -> Self {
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
        Self(root)
    }
    fn new() -> Self {
        let desk = Self::empty();
        assert_eq!(desk.store().put(&serde_json::from_value(json!({
            "thread_id":"maple","account":"desk","state":"classified",
            "from":"sender@example.org","date":"2026-10-01T00:00:00Z","subject":"outside subject",
            "verdict":{"bucket":"respond","urgency":"week","proposed":"reply",
            "request_type":"meeting","one_line":"outside summary"}
        })).unwrap()).unwrap(),mecha_core::mail_triage::Put::Written);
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
    // A hook listing Mail sees the same delivered item. It must not
    // recursively initiate another close.
    d.hook("list --json");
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
fn reuses_a_live_capture_and_rejects_another_tasks_draft() {
    use mecha_core::outbox::TaskMail;
    let d = Desk::new();
    d.run(&["mail", "task", "maple"]);
    d.raw(|r| r["state"] = json!("parked"));
    d.run(&["mail", "reply-after", "maple", "--who", "mecha"]);
    assert_eq!(d.board().as_array().unwrap().len(), 1);
    let out = OutboxStore::open(d.0.join("home/outbox")).unwrap();
    let mut item = out
        .stage_by_owner(
            "mail__mail_reply",
            json!({"account":"desk","thread_id":"maple","body":"ready"}),
        )
        .unwrap();
    item.task_mail = Some(TaskMail {
        work: None,
        task: "task-elm".into(),
        server: "mail".into(),
    });
    fs::write(
        out.root().join(format!("{}.json", item.id)),
        serde_json::to_vec(&item).unwrap(),
    )
    .unwrap();
    d.run(&["mail", "list", "--json"]);
    assert!(d.link().returned.is_none());
    // Restore the wire record the first-party mail adapter leaves on
    // staging from the linked task. No run transcript is present.
    item.task_mail = Some(TaskMail {
        work: None,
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

impl Desk {
    fn raw(&self, change: impl FnOnce(&mut Value)) {
        let path = self.0.join("home/mail-triage/desk-maple.json");
        let mut record: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        change(&mut record);
        fs::write(path, record.to_string()).unwrap();
    }

    fn hook(&self, args: &str) {
        let config = self.0.join("home/config.toml");
        // Hooks start in the home. A graph-backed command needs a workspace
        // outside it, just as it does at the terminal.
        let command = format!(
            "cd '{}' && '{}' mail {args}",
            self.0.join("work").display(),
            env!("CARGO_BIN_EXE_mecha")
        );
        let prior = fs::read_to_string(&config).unwrap();
        fs::write(
            config,
            format!("{prior}\n[[hook]]\nevent = \"pre_task_close\"\ncommand = {command:?}\ntimeout_secs = 3\n"),
        ).unwrap();
    }
}

#[test]
fn an_unreadable_link_keeps_the_board_and_only_blocks_closing_its_task() {
    let d = Desk::new();
    d.run(&["mail", "reply-after", "maple"]);
    d.raw(|r| r[OWED]["since"] = json!("bad time"));
    let out = d.command(&["tasks", "list", "--json"]).output().unwrap();
    assert!(out.status.success(), "{out:?}");
    let board: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(board["items"][0]["id"], "task-fx0001");
    assert!(board["items"][0].get(OWED).is_none());
    assert_eq!(
        String::from_utf8_lossy(&out.stderr)
            .matches("unreadable reply link")
            .count(),
        1
    );
    d.run(&["tasks", "set", "task-fx0001", "--status", "next"]);
    let close = d
        .command(&["tasks", "set", "task-fx0001", "--status", "done"])
        .output()
        .unwrap();
    assert!(!close.status.success());
    assert!(String::from_utf8_lossy(&close.stderr).contains("drop-reply"));
    assert_eq!(d.board()[0]["status"], "next");
    d.run(&["mail", "drop-reply", "maple"]);
    assert_eq!(d.board()[0]["status"], "dropped");
    assert!(d.store().get("desk", "maple").unwrap().needs_me());
}

#[test]
fn future_link_words_stay_visible_and_never_choose_a_close() {
    let d = Desk::new();
    d.run(&["mail", "reply-after", "maple"]);
    d.raw(|r| r[OWED]["returned"] = json!("future"));
    assert!(d
        .run(&["mail", "list"])
        .contains("returned, reason unknown"));
    d.raw(|r| {
        r[OWED]["returned"] = Value::Null;
        r[OWED]["closing"] = json!("future");
    });
    assert!(d
        .run(&["mail", "list"])
        .contains("closing, outcome unknown"));
    d.run(&["tasks", "list", "--json"]);
    assert_eq!(d.board()[0]["status"], "inbox");
    assert!(!d
        .command(&["tasks", "set", "task-fx0001", "--status", "done"])
        .output()
        .unwrap()
        .status
        .success());
    d.run(&["mail", "drop-reply", "maple"]);
    assert_eq!(d.board()[0]["status"], "dropped");
}

#[test]
fn board_without_mail_never_creates_a_triage_store() {
    let d = Desk::empty();
    d.run(&["tasks", "add", "Check the gate"]);
    for args in [
        &["tasks", "shape", "task-fx0001", "decide"][..],
        &["tasks", "lane", "task-fx0001", "yours"],
        &["tasks", "set", "task-fx0001", "--status", "next"],
    ] {
        d.run(args);
        assert!(!d.0.join("home/mail-triage").exists(), "{args:?}");
    }
}

#[test]
fn a_close_hook_can_read_mail_without_reentering_the_close() {
    let d = Desk::new();
    d.run(&["mail", "reply-after", "maple"]);
    d.hook("list --json");
    d.run(&["mail", "replied-elsewhere", "maple"]);
    assert_eq!(d.board()[0]["status"], "done");
}

/// The mail store is not held over the hook of a task that owes no reply, so
/// a hook that writes to Mail does not wait on its own close.
#[test]
fn a_close_hook_can_write_mail_when_the_task_is_not_from_mail() {
    let d = Desk::new();
    let path = d.0.join("board/board.json");
    let mut board: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let mut plain = json!({"id":"task-plain","name":"Water the ferns","status":"next"});
    plain["captured_from"] = Value::Null;
    board["tasks"].as_array_mut().unwrap().push(plain);
    fs::write(&path, board.to_string()).unwrap();
    d.hook("dismiss maple");
    d.run(&["tasks", "set", "task-plain", "--status", "done"]);
    assert_eq!(d.store().get("desk", "maple").unwrap().state, "dismissed");
}

#[test]
fn a_close_hook_changing_the_debt_forces_a_recheck() {
    let d = Desk::new();
    d.run(&["mail", "reply-after", "maple"]);
    d.hook("work-done maple");
    let out = d
        .command(&["tasks", "set", "task-fx0001", "--status", "dropped"])
        .output()
        .unwrap();
    assert!(!out.status.success());
    let reason = String::from_utf8_lossy(&out.stderr);
    assert!(
        reason.contains("Reply changed during pre_task_close"),
        "{reason}"
    );
    assert_eq!(d.link().returned, Some(Return::Done));
    assert_eq!(d.board()[0]["status"], "inbox");
    assert!(ClosureStore::open(d.0.join("home/closures"))
        .unwrap()
        .transitions()
        .unwrap()
        .is_empty());
}

#[test]
fn an_interrupted_close_returns_a_single_json_document() {
    let d = Desk::new();
    d.run(&["mail", "reply-after", "maple"]);
    d.raw(|r| r[OWED]["closing"] = json!("elsewhere"));
    let path = d.0.join("board/board.json");
    let mut board: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    board["tasks"][0]["status"] = json!("done");
    fs::write(path, board.to_string()).unwrap();
    let answer: Value =
        serde_json::from_str(&d.run(&["tasks", "set", "task-fx0001", "--status", "done"])).unwrap();
    assert_eq!(answer["task"]["status"], "done");
    assert_eq!(d.store().get("desk", "maple").unwrap().state, "acted");
}

#[test]
fn reply_after_only_accepts_live_nonignored_mail() {
    for (state, bucket, allowed) in [
        ("acted", "respond", false),
        ("dismissed", "respond", false),
        ("classified", "ignore", false),
        ("drafted", "respond", true),
        ("parked", "notify", true),
    ] {
        let d = Desk::new();
        d.raw(|r| {
            r["state"] = json!(state);
            r["verdict"]["bucket"] = json!(bucket);
        });
        let out = d
            .command(&["mail", "reply-after", "maple"])
            .output()
            .unwrap();
        assert_eq!(out.status.success(), allowed, "{state} {bucket} {out:?}");
        assert_eq!(d.board().as_array().unwrap().len(), usize::from(allowed));
    }
}

#[test]
fn a_desk_draft_without_a_task_stamp_returns_the_thread() {
    let d = Desk::new();
    d.run(&["mail", "reply-after", "maple"]);
    let out = OutboxStore::open(d.0.join("home/outbox")).unwrap();
    out.stage_by_owner(
        "mail_reply",
        json!({"account":"desk","thread_id":"maple","body":"ready"}),
    )
    .unwrap();
    d.run(&["mail", "list", "--json"]);
    assert_eq!(d.link().returned, Some(Return::Draft));
    assert_eq!(d.board()[0]["status"], "inbox");
}

#[test]
fn dropping_a_broken_link_without_an_id_cannot_guess_a_graph_target() {
    let d = Desk::new();
    d.run(&["mail", "reply-after", "maple"]);
    d.raw(|r| r[OWED] = json!("damaged"));
    d.run(&["mail", "drop-reply", "maple", "--task", "*"]);
    assert!(d.store().get("desk", "maple").unwrap().dropped_reply());
    assert_eq!(d.board()[0]["status"], "inbox");
}

#[test]
fn a_desk_read_clears_the_badge_for_this_task_and_arrival() {
    let d = Desk::new();
    d.run(&["mail", "reply-after", "maple"]);
    d.store()
        .lock()
        .unwrap()
        .arrival("desk", "maple", "2026-10-02T02:00:00Z")
        .unwrap();
    assert!(d.link().new_message);
    d.run(&[
        "mail",
        "reply-seen",
        "--latest",
        "2026-10-02T02:00:00+00:00",
        "--account",
        "desk",
        "--task",
        "task-fx0001",
        "--",
        "maple",
    ]);
    assert!(!d.link().new_message);
    assert!(d.link().returned.is_none());
}

#[test]
fn unreadable_work_warns_after_the_board_has_dropped_the_task() {
    let d = Desk::empty();
    d.run(&["tasks", "add", "Water the ferns"]);
    let path = d.0.join("home/work-briefs");
    fs::create_dir_all(&path).unwrap();
    fs::write(path.join("broken.json"), "{").unwrap();
    let out = d
        .command(&["tasks", "set", "task-fx0001", "--status", "dropped"])
        .output()
        .unwrap();
    let message = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{message}");
    assert_eq!(d.board()[0]["status"], "dropped");
    assert!(message.contains("warning: task dropped"), "{message}");
}
