//! Owner inspection reads memory-marked transcripts without granting resume.
//! These actual CLI tests also run without the memory-prototype feature.

use mecha_core::message::{Block, Message};
use mecha_core::session::{ChatMemoryMarker, Record, Session, SessionKind, SessionMeta};
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Output};

struct Fixture {
    home: PathBuf,
    session: Session,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.home);
    }
}

impl Fixture {
    fn new(protocol: &str) -> Self {
        let home = std::env::temp_dir().join(format!("mecha-inspection-{}", Session::new_id()));
        std::fs::create_dir_all(&home).unwrap();
        let home = home.canonicalize().unwrap();
        let session = Session::create(
            &home.join("sessions"),
            SessionMeta {
                id: Session::new_id(),
                created_at: chrono::Utc::now(),
                provider: "fixture-provider".into(),
                model: "fixture-model".into(),
                workspace: home.join("workspace"),
                title: None,
                kind: Some(SessionKind::Chat),
            },
        )
        .unwrap();
        session
            .append(&Record::ChatMemory {
                marker: ChatMemoryMarker {
                    protocol: protocol.into(),
                    conversation_id: session.meta.id.clone(),
                    authority: "fixture-authority".into(),
                    attachment: "a".repeat(64),
                },
            })
            .unwrap();
        session
            .append_messages(&[
                Message::user("Inspect the garden."),
                Message::assistant(vec![Block::text("The north bed needs water.")]),
            ])
            .unwrap();
        Self { home, session }
    }

    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_mecha"))
            .args(args)
            .current_dir(&self.home)
            .env_clear()
            .env("HOME", self.home.join("user"))
            .env("MECHA_HOME", &self.home)
            .env("PATH", "/usr/bin:/bin")
            .output()
            .unwrap()
    }
}

#[test]
fn pretty_inspection_displays_memory_marked_transcripts_without_changing_them() {
    for protocol in [
        "ordinary-chat-memory-v1",
        "ordinary-chat-memory-v2",
        "ordinary-chat-memory-v3",
    ] {
        let f = Fixture::new(protocol);
        let before = std::fs::read(&f.session.path).unwrap();
        let pretty = f.run(&["sessions", "show", &f.session.meta.id]);
        assert!(
            pretty.status.success(),
            "{protocol}: {}",
            String::from_utf8_lossy(&pretty.stderr)
        );
        let text = String::from_utf8(pretty.stdout).unwrap();
        assert!(text.contains("fixture-model (fixture-provider)"), "{text}");
        assert!(text.contains("› Inspect the garden."), "{text}");
        assert!(text.contains("The north bed needs water."), "{text}");
        let raw = f.run(&["sessions", "show", &f.session.meta.id, "--json"]);
        assert!(raw.status.success());
        assert_eq!(raw.stdout, before);
        assert_eq!(std::fs::read(&f.session.path).unwrap(), before);
    }
}

#[test]
fn ordinary_chat_still_refuses_a_memory_marked_resume() {
    let f = Fixture::new("ordinary-chat-memory-v1");
    let before = std::fs::read(&f.session.path).unwrap();
    let output = f.run(&["chat", "--resume", &f.session.meta.id]);
    assert!(!output.status.success());
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(error.contains("memory-attached chat requires"), "{error}");
    assert_eq!(std::fs::read(&f.session.path).unwrap(), before);
}

#[test]
fn pretty_inspection_refuses_malformed_memory_marked_history() {
    let f = Fixture::new("ordinary-chat-memory-v1");
    std::fs::OpenOptions::new()
        .append(true)
        .open(&f.session.path)
        .unwrap()
        .write_all(b"{truncated\n")
        .unwrap();
    let before = std::fs::read(&f.session.path).unwrap();
    let output = f.run(&["sessions", "show", &f.session.meta.id]);
    assert!(!output.status.success());
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(
        error.contains("malformed dynamic goal context record"),
        "{error}"
    );
    assert!(
        output.stdout.is_empty(),
        "must not display a partial transcript"
    );
    assert_eq!(std::fs::read(&f.session.path).unwrap(), before);
}

#[test]
fn call_report_is_read_only_and_has_no_rate_without_evidence() {
    // The report leaves out sessions marked as tests. The fixture's session
    // is made in this process, so a mark exported in the shell running the
    // suite would relabel it and empty the report.
    mecha_core::session::ignore_kind_env_for_tests();
    let f = Fixture::new("ordinary-chat-memory-v3");
    let read = |extra: &[&str]| {
        let args = [&["sessions", "calls"][..], extra].concat();
        let output = f.run(&args);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let text = String::from_utf8(output.stdout).unwrap();
        for private in ["garden", "fixture-model", "private", &f.session.meta.id] {
            assert!(!text.contains(private), "{text}");
        }
        text
    };
    let empty = read(&[]);
    assert!(empty.contains("1 recorded before call records"));
    assert!(empty.contains('—') && !empty.contains('%'), "{empty}");

    let row = serde_json::json!({
        "record":"call","session_id":f.session.meta.id,"run_id":"private",
        "batch":0,"ordinal":0,"version":1,"tool_use_id":"","name":"private",
        "harness":false,"effect":"read","disposition":"ran","is_error":true,
        "not_dispatched":false,"input_sha256":"private","input_bytes":10,"completion_order":0
    });
    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .open(&f.session.path)
        .unwrap();
    writeln!(file, "{row}").unwrap();
    writeln!(
        file,
        r#"{{"record":"outcome","stop_cause":"no_output","boredom_rungs":{{"count":0}}}}"#
    )
    .unwrap();
    let before = std::fs::read(&f.session.path).unwrap();
    let text = read(&["-n", "1", "--kind", "chat"]);
    assert!(text.contains("no_output") && text.contains("100.0%"));
    let json: serde_json::Value = serde_json::from_str(&read(&["--json"])).unwrap();
    assert_eq!(json["model"]["total"]["failed"], 1);
    assert_eq!(json["runs"]["by_stop"]["no_output"]["failed"]["count"], 1);
    assert_eq!(json["runs"]["no_outcome"]["runs"], 0);
    assert_eq!(json["runs"]["all"]["failed"]["rate"], 1.0);
    assert_eq!(
        json["runs"]["all"]["repeats"],
        serde_json::json!({"count":0,"denominator":1,"rate":0.0})
    );
    assert_eq!(
        json["runs"]["no_outcome"]["failed"],
        serde_json::json!({"count":0,"denominator":0,"rate":null})
    );
    assert_eq!(std::fs::read(&f.session.path).unwrap(), before);
}
