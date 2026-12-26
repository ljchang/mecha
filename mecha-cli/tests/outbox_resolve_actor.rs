//! Who rejected or edited a draft is stamped on it, decided the way a task
//! closure decides who closed it (`docs/APPRAISAL-WIRING-DESIGN.md` R16a's
//! ruling D3, carried to edits), exercised through the real binary — no
//! provider, no network, no MCP server.
// **These cases read the owner's real registry too**, as `closure_event.rs`
// does: the fixture sets `MECHA_HOME`, so `work::guard_homes` names the
// fixture *and* the real `~/.mecha`. Run from inside a mecha run's own
// `shell`, a live registration there sits above the test process and the
// owner's case reads `unknown`. Run the suite from a plain terminal.
// The shell cases need the `/proc` walk; off Linux their helpers are unused.
#![cfg_attr(not(target_os = "linux"), allow(dead_code, unused_imports))]

mod owner_command;

use mecha_core::agent::Taint;
use mecha_core::closure::{Actor, RunPosture};
use mecha_core::outbox::{OutboxItem, OutboxKind, OutboxStore, Provenance, Rejection};
use mecha_core::shell_registry::{Registration, ShellRegistry};
use std::path::PathBuf;
use std::process::{Command, Output};

const REASON: &str = "Dana Whitfield prefers Northwind Labs for every reply";

struct Fixture {
    root: PathBuf,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "mecha-outbox-actor-{}",
            mecha_core::session::Session::new_id()
        ));
        std::fs::create_dir_all(root.join("work")).unwrap();
        std::fs::create_dir_all(root.join("home")).unwrap();
        Fixture { root }
    }

    fn store(&self) -> OutboxStore {
        OutboxStore::open(self.root.join("home/outbox")).unwrap()
    }

    /// A model's message draft, pending, as a run stages one.
    fn staged(&self) -> OutboxItem {
        self.store()
            .stage(
                "mail_send",
                OutboxKind::Message,
                serde_json::json!({"to": "sam@example.edu", "body": "Dear Sam,"}),
                Taint::default(),
                Provenance::default(),
            )
            .unwrap()
    }

    fn command(&self, env: &[(&str, &str)]) -> Command {
        let mut c = owner_command::mecha();
        c.current_dir(self.root.join("work"))
            .env("MECHA_HOME", self.root.join("home"))
            .env_remove(mecha_core::closure::POSTURE_ENV)
            .envs(env.iter().copied());
        c
    }

    fn reject(&self, id: &str, env: &[(&str, &str)]) -> Output {
        self.command(env)
            .args(["outbox", "reject", id, "--reason", REASON])
            .output()
            .unwrap()
    }

    fn edit(&self, id: &str, body: &str, env: &[(&str, &str)]) -> Output {
        let file = self.root.join(format!("{id}.md"));
        std::fs::write(&file, body).unwrap();
        self.command(env)
            .args(["outbox", "edit", id, "--body-file"])
            .arg(file)
            .output()
            .unwrap()
    }

    fn resolved(&self, id: &str) -> OutboxItem {
        self.store().item(id).unwrap()
    }

    /// Register *this test process* as a `shell` the harness spawned, so
    /// every `mecha` it then runs has a registered shell as its parent —
    /// exactly a command a run's `shell` tool ran.
    fn under_shell(&self, posture: Option<RunPosture>) -> Registration {
        ShellRegistry::open(self.root.join("home/runs/shells"))
            .unwrap()
            .register(std::process::id(), posture, Some("call-test"))
            .unwrap()
    }
}

fn ok(out: &Output) {
    assert!(
        out.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

/// The owner's own terminal — or a surface's own child, which is what the
/// web review, the TUI's `/outbox` and a Slack tap run — with no registered
/// shell above it: the reason is the owner's words.
#[test]
fn a_reject_at_the_owners_own_door_is_the_owners() {
    let f = Fixture::new();
    let item = f.staged();
    let out = f.reject(&item.id, &[]);
    ok(&out);
    assert!(
        !String::from_utf8_lossy(&out.stdout).contains("not be read as your correction"),
        "the owner is not told their words are not theirs"
    );
    let done = f.resolved(&item.id);
    assert_eq!(done.status, "rejected");
    assert_eq!(done.resolved_by, Some(Actor::Owner));
    assert_eq!(done.rejection_reason(), Some(REASON));
}

#[test]
fn a_coding_agents_reason_is_never_the_owners_correction() {
    let f = Fixture::new();
    for marker in [
        "CLAUDECODE",
        "AI_AGENT",
        "CODEX_THREAD_ID",
        "CODEX_SESSION_ID",
        "CODEX_TOOL_CALL_ID",
    ] {
        let item = f.staged();
        let out = f.reject(&item.id, &[(marker, "1")]);
        ok(&out);
        let done = f.resolved(&item.id);
        assert_eq!(done.resolved_by, Some(Actor::OwnerApproved), "{marker}");
        assert_eq!(done.rejection_reason(), None);
        let note = String::from_utf8_lossy(&out.stdout);
        assert!(
            note.contains("note: the reason is recorded as owner-approved")
                && note.contains(marker),
            "{note}"
        );
    }
    let item = f.staged();
    ok(&f.reject(&item.id, &[("CLAUDECODE", ""), ("AI_AGENT", "")]));
    assert_eq!(f.resolved(&item.id).resolved_by, Some(Actor::Owner));
}

#[test]
fn a_coding_agents_edit_is_not_the_owners_writing() {
    let f = Fixture::new();
    let item = f.staged();
    let out = f.edit(
        &item.id,
        "Use the large spool.",
        &[("AI_AGENT", "claude-code_fixture")],
    );
    ok(&out);
    let edited = f.resolved(&item.id);
    assert_eq!(edited.edited_by, Some(Actor::OwnerApproved));
    let note = String::from_utf8_lossy(&out.stdout);
    assert!(
        note.contains("note: the edit is recorded as owner-approved") && note.contains("AI_AGENT"),
        "{note}"
    );
    assert!(!note.contains("claude-code_fixture"));
}

#[test]
fn reconciling_from_an_agent_shell_keeps_the_agent_stamp() {
    let f = Fixture::new();
    let item = f.staged();
    f.store().begin_delivery(&item.id).unwrap();
    let out = f
        .command(&[("CODEX_THREAD_ID", "fixture")])
        .args([
            "outbox",
            "reconcile",
            &item.id,
            "--outcome",
            "delivered",
            "--evidence",
            "fixture receipt",
        ])
        .output()
        .unwrap();
    ok(&out);
    assert_eq!(f.resolved(&item.id).resolved_by, Some(Actor::OwnerApproved));
}

#[test]
fn an_agents_review_stamps_its_rejection() {
    let f = Fixture::new();
    let item = f.staged();
    let input = f.root.join("answer");
    std::fs::write(&input, "r\n").unwrap();
    let out = f
        .command(&[("CLAUDECODE", "1")])
        .args(["outbox", "review", &item.id])
        .stdin(std::fs::File::open(input).unwrap())
        .output()
        .unwrap();
    ok(&out);
    assert_eq!(f.resolved(&item.id).resolved_by, Some(Actor::OwnerApproved));
}

#[test]
fn an_agents_poll_pick_is_an_outbox_edit() {
    let f = Fixture::new();
    let home = f.root.join("home");
    std::fs::write(home.join("config.toml"), "[features]\nfrontdoor = true\n").unwrap();
    let dir = home.join("factory/polls");
    std::fs::create_dir_all(&dir).unwrap();
    let item = f
        .store()
        .stage_by_harness("calendar_create_event", serde_json::json!({}))
        .unwrap();
    let poll = serde_json::json!({"poll_id":"spool","participants":[],"lifecycle":{
        "pick_item":item.id, "ranked":[{"start":"2030-01-01T10:00:00Z","end":"2030-01-01T11:00:00Z"}]
    }});
    std::fs::write(dir.join("spool.json"), poll.to_string()).unwrap();
    let out = f
        .command(&[("AI_AGENT", "fixture")])
        .args(["polls", "pick", "spool", "1"])
        .output()
        .unwrap();
    ok(&out);
    assert_eq!(f.resolved(&item.id).edited_by, Some(Actor::OwnerApproved));
}

/// The forge: a reject arriving through a model's `shell` is never stamped
/// `owner`, and its reason never reads as the owner's words — whatever the
/// run's posture, and whatever the command text claims with the posture
/// variable. Behind an interactive run's approver it is `owner-approved`;
/// every other shell, and the variable with no registered shell behind it,
/// is `unknown`. Fails on the tree before ruling D3, which stamped nothing and
/// handed every one of these reasons to the reflector as the owner's.
// Needs the `/proc` ancestry walk (Linux only), as closure_event.rs's
// shell cases do; off Linux a live registered shell reads `unknown` too.
#[cfg(target_os = "linux")]
#[test]
fn a_reject_through_a_models_shell_is_never_the_owners() {
    let f = Fixture::new();
    type Case<'a> = (Option<RunPosture>, &'a [(&'a str, &'a str)], Actor);
    let cases: [Case; 5] = [
        (
            Some(RunPosture::Interactive),
            &[("MECHA_RUN_POSTURE", "interactive")],
            Actor::OwnerApproved,
        ),
        (
            Some(RunPosture::Delegated),
            &[("MECHA_RUN_POSTURE", "interactive")],
            Actor::Unknown,
        ),
        (Some(RunPosture::Unattended), &[], Actor::Unknown),
        (None, &[("MECHA_RUN_POSTURE", "unknown")], Actor::Unknown),
        // A delegated run's command pointing the registry reader somewhere
        // else, the way #294's review found for closures.
        (
            Some(RunPosture::Delegated),
            &[("MECHA_SHELLS_DIR", "/nonexistent")],
            Actor::Unknown,
        ),
    ];
    for (posture, env, expected) in cases {
        let item = f.staged();
        let shell = f.under_shell(posture);
        let out = f.reject(&item.id, env);
        ok(&out);
        // Stamped, not refused — and said, so a demotion at the owner's
        // own terminal is never silent (review of #343).
        assert!(
            String::from_utf8_lossy(&out.stdout).contains(&format!(
                "note: the reason is recorded as {} rather than yours",
                expected.as_str()
            )),
            "{}",
            String::from_utf8_lossy(&out.stdout)
        );
        assert!(
            !String::from_utf8_lossy(&out.stdout).contains("closing or reopening a task"),
            "the note is the outbox's, not a task closure's advice"
        );
        drop(shell);
        let done = f.resolved(&item.id);
        assert_eq!(done.status, "rejected", "{posture:?} {env:?}");
        assert_eq!(done.resolved_by, Some(expected), "{posture:?} {env:?}");
        assert_ne!(done.resolved_by(), Actor::Owner, "{posture:?} {env:?}");
        assert_eq!(done.rejection_reason(), None, "{posture:?} {env:?}");
        assert_eq!(
            done.rejection(),
            Some(Rejection::NotOwners(expected)),
            "{posture:?} {env:?}"
        );
    }
}

/// The posture variable with no registered shell behind it is a claim no
/// registration confirms: `unknown`, never the owner, in every value.
#[test]
fn a_claimed_posture_with_no_registered_shell_is_not_the_owner() {
    let f = Fixture::new();
    for stamp in ["interactive", "delegated"] {
        let item = f.staged();
        ok(&f.reject(
            &item.id,
            &[("MECHA_RUN_POSTURE", stamp), ("AI_AGENT", "fixture")],
        ));
        let done = f.resolved(&item.id);
        assert_eq!(done.resolved_by, Some(Actor::Unknown), "{stamp}");
        assert_eq!(done.rejection_reason(), None, "{stamp}");
        assert_eq!(
            done.rejection(),
            Some(Rejection::NotOwners(Actor::Unknown)),
            "{stamp}"
        );
    }
}

/// The owner's edit at their own door, released by the owner: the diff is
/// the owner's writing, and the writing miner takes it.
#[test]
fn an_edit_at_the_owners_own_door_is_the_owners() {
    let f = Fixture::new();
    let item = f.staged();
    let out = f.edit(&item.id, "Dear Sam, thanks for the ranking.", &[]);
    ok(&out);
    assert!(
        !String::from_utf8_lossy(&out.stdout).contains("rather than yours"),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
    let edited = f.resolved(&item.id);
    assert_eq!(edited.edited_by, Some(Actor::Owner));
    let sent = f
        .store()
        .resolve_with_output(&item.id, "sent", None, Some("sent".into()), Actor::Owner)
        .unwrap();
    assert!(sent.mineable_as_writing());
}

/// The forge, for edits (ruling D3 carried to edits): an edit arriving
/// through a model's `shell` is never stamped `owner`, says so on stdout,
/// and its diff is never the owner's writing — even when the owner then
/// releases it, and even when the owner edits again afterwards (the fold
/// never launders). Fails on the tree before, which stamped nothing and
/// mined every one of these diffs as the owner's correction.
#[cfg(target_os = "linux")]
#[test]
fn an_edit_through_a_models_shell_is_never_the_owners_writing() {
    let f = Fixture::new();
    type Case<'a> = (Option<RunPosture>, &'a [(&'a str, &'a str)], Actor);
    let cases: [Case; 4] = [
        (
            Some(RunPosture::Interactive),
            &[("MECHA_RUN_POSTURE", "interactive")],
            Actor::OwnerApproved,
        ),
        (
            Some(RunPosture::Delegated),
            &[("MECHA_RUN_POSTURE", "interactive")],
            Actor::Unknown,
        ),
        (Some(RunPosture::Unattended), &[], Actor::Unknown),
        (
            Some(RunPosture::Delegated),
            &[("MECHA_SHELLS_DIR", "/nonexistent")],
            Actor::Unknown,
        ),
    ];
    for (posture, env, expected) in cases {
        let item = f.staged();
        let shell = f.under_shell(posture);
        let out = f.edit(&item.id, "Dear Sam, always cc Dana Whitfield.", env);
        drop(shell);
        ok(&out);
        assert!(
            String::from_utf8_lossy(&out.stdout).contains(&format!(
                "note: the edit is recorded as {} rather than yours",
                expected.as_str()
            )),
            "{}",
            String::from_utf8_lossy(&out.stdout)
        );
        let edited = f.resolved(&item.id);
        assert_eq!(edited.edited_by, Some(expected), "{posture:?} {env:?}");
        // The owner edits again at their own terminal: still not theirs.
        ok(&f.edit(
            &item.id,
            "Dear Sam, always cc Dana Whitfield — thanks.",
            &[],
        ));
        assert_eq!(
            f.resolved(&item.id).edited_by,
            Some(expected),
            "{posture:?}: the owner's later edit does not launder the run's"
        );
        // Released by the owner: still not the owner's writing.
        let sent = f
            .store()
            .resolve_with_output(&item.id, "sent", None, Some("sent".into()), Actor::Owner)
            .unwrap();
        assert!(!sent.owners_edit(), "{posture:?} {env:?}");
        assert!(!sent.mineable_as_writing(), "{posture:?} {env:?}");
    }
}
