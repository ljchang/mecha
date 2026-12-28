//! Closing or reopening a board task is one recorded event (S8,
//! `docs/APPRAISAL-WIRING-DESIGN.md`), exercised through the real binary
//! against the fixture board server — no provider, no network.
// **These cases read the owner's real registry too.** The fixture sets
// `MECHA_HOME`, so `work::guard_homes` names the fixture *and* the real
// `~/.mecha`; run from inside a mecha run's own `shell`, a live registration
// there sits above the test process and a case that expects the owner's
// close to succeed reads `Redirected` and fails. Run the suite from a plain
// terminal, not from a mecha session's `shell` (review of #294).

use mecha_core::closure::{Actor, ClosureStore, Entry, Move, RunPosture, Surface};
use mecha_core::shell_registry::{Registration, ShellRegistry};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

struct Fixture {
    root: PathBuf,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn board_server() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("eval")
        .join("fixtures")
        .join("board_server.py")
}

impl Fixture {
    /// A home whose config names the fixture board as the graph server, a
    /// board holding one open task, and optional extra config.
    fn new(extra_config: &str) -> Option<Self> {
        if Command::new("python3").arg("--version").output().is_err() {
            eprintln!("skipping: no python3 for the fixture board server");
            return None;
        }
        let root = std::env::temp_dir().join(format!(
            "mecha-closure-event-{}",
            mecha_core::session::Session::new_id()
        ));
        let store = root.join("board");
        std::fs::create_dir_all(root.join("work")).unwrap();
        std::fs::create_dir_all(root.join("home")).unwrap();
        std::fs::create_dir_all(&store).unwrap();
        std::fs::write(
            store.join("board.json"),
            json!({"v": 1, "next": 2, "tasks": [
                {"id": "task-1", "name": "Write the quarterly summary", "status": "next"}
            ]})
            .to_string(),
        )
        .unwrap();
        // The board is the graph's (`tasks` is its part), and `mecha tasks`
        // asks the switch before anything else (FEATURES-DESIGN.md step 3a):
        // this fixture exercises a board that is switched on.
        let config = format!(
            "[features]\ngraph = true\n\
             [[mcp]]\nname = \"graph\"\ncommand = \"python3\"\nargs = [{:?}]\nprefix_tools = false\n\
             [mcp.env]\nMECHA_FIXTURE_DIR = {:?}\n{extra_config}",
            board_server().display().to_string(),
            store.display().to_string(),
        );
        std::fs::write(root.join("home/config.toml"), config).unwrap();
        Some(Fixture { root })
    }

    fn command(&self, args: &[&str], posture: Option<&str>) -> Output {
        self.command_with(args, posture, &[])
    }

    /// As [`Self::command`], with extra environment the command text could
    /// have exported — what a model's `bash -lc` hands the binary.
    fn command_with(&self, args: &[&str], posture: Option<&str>, env: &[(&str, &str)]) -> Output {
        let mut c = Command::new(env!("CARGO_BIN_EXE_mecha"));
        c.args(args)
            .current_dir(self.root.join("work"))
            .env("MECHA_HOME", self.root.join("home"))
            .env("MECHA_SESSION_KIND", "test")
            .env_remove(mecha_core::closure::POSTURE_ENV);
        if let Some(p) = posture {
            c.env(mecha_core::closure::POSTURE_ENV, p);
        }
        for (k, v) in env {
            c.env(k, v);
        }
        c.output().unwrap()
    }

    fn status(&self) -> String {
        let board: Value = serde_json::from_str(
            &std::fs::read_to_string(self.root.join("board/board.json")).unwrap(),
        )
        .unwrap();
        board["tasks"][0]["status"].as_str().unwrap().to_string()
    }

    /// The fixture home's shell registry (`MECHA_HOME/runs/shells`).
    fn shells(&self) -> ShellRegistry {
        ShellRegistry::open(self.root.join("home/runs/shells")).unwrap()
    }

    /// Register *this test process* as a `shell` the harness spawned, with
    /// `posture` — so every `mecha` this test then spawns has a registered
    /// shell as its parent, exactly as a command a run's `shell` tool ran.
    fn under_shell(&self, posture: Option<RunPosture>) -> Registration {
        self.shells()
            .register(std::process::id(), posture, Some("call-test"))
            .unwrap()
    }

    fn store(&self) -> ClosureStore {
        ClosureStore::open(self.root.join("home/closures")).unwrap()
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

fn refused(out: &Output, needle: &str) {
    assert!(!out.status.success(), "must be refused");
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains(needle), "{err}");
}

fn records(root: &Path) -> Vec<Entry> {
    ClosureStore::open(root.join("home/closures"))
        .unwrap()
        .entries()
        .unwrap()
}

#[test]
fn a_closure_and_its_reopen_are_recorded_and_joined() {
    let Some(f) = Fixture::new("") else { return };
    ok(&f.command(
        &[
            "tasks",
            "set",
            "task-1",
            "--status",
            "done",
            "--surface",
            "web",
        ],
        None,
    ));
    assert_eq!(f.status(), "done");
    let closed = f
        .store()
        .latest_closure("task-1")
        .unwrap()
        .expect("recorded");
    assert_eq!(closed.kind, Move::Close);
    assert_eq!(closed.from.as_deref(), Some("next"));
    assert_eq!((closed.actor, closed.surface), (Actor::Owner, Surface::Web));
    // The readout line is written even when there is nothing to appraise —
    // a task nobody delegated — so a surface can tell "said nothing" from
    // "was not read".
    assert!(records(&f.root)
        .iter()
        .any(|e| matches!(e, Entry::Readout { of, readout: None, .. } if *of == closed.id)));

    ok(&f.command(
        &[
            "tasks",
            "set",
            "task-1",
            "--status",
            "next",
            "--reason",
            "not finished",
        ],
        None,
    ));
    assert_eq!(f.status(), "next");
    let (reopen, _) = f.store().latest_with_readout("task-1").unwrap().unwrap();
    assert_eq!(reopen.kind, Move::Reopen);
    assert_eq!(reopen.surface, Surface::Cli, "no flag is a terminal");
    assert_eq!(reopen.undoes.as_deref(), Some(closed.id.as_str()));
    assert_eq!(reopen.reason.as_deref(), Some("not finished"));

    // A status change that crosses no line is not recorded.
    let before = records(&f.root).len();
    ok(&f.command(&["tasks", "set", "task-1", "--status", "waiting"], None));
    assert_eq!(records(&f.root).len(), before);
}

/// The residue `closure_guard.rs` named: a run with nobody present used to be
/// able to close its own task through `shell: mecha tasks set`. It is refused
/// now, before anything is recorded or moved — the posture read from the
/// harness's shell registry, not from the command's environment (1b-2).
// Needs the `/proc` ancestry walk (Linux only); off Linux the registry
// fails closed instead, pinned by the test at the end of this file.
#[cfg(target_os = "linux")]
#[test]
fn a_run_with_nobody_present_cannot_close_through_the_shell() {
    let Some(f) = Fixture::new("") else { return };
    for (posture, stamp) in [
        (Some(RunPosture::Delegated), "delegated"),
        (Some(RunPosture::Unattended), "unattended"),
        (None, "unknown"),
    ] {
        let _shell = f.under_shell(posture);
        refused(
            &f.command(&["tasks", "set", "task-1", "--status", "done"], Some(stamp)),
            "owner",
        );
        assert_eq!(f.status(), "next", "{stamp}: the board must not move");
    }
    assert!(records(&f.root).is_empty(), "a refusal records nothing");

    // A chat the owner is in may, behind its approver — recorded as such,
    // and the surface cannot be claimed.
    let _shell = f.under_shell(Some(RunPosture::Interactive));
    ok(&f.command(
        &[
            "tasks",
            "set",
            "task-1",
            "--status",
            "done",
            "--surface",
            "web",
        ],
        Some("interactive"),
    ));
    let closed = f.store().latest_closure("task-1").unwrap().unwrap();
    assert_eq!(
        (closed.actor, closed.surface),
        (Actor::OwnerApproved, Surface::Chat)
    );
}

/// #293's review: a delegated run's command could set the posture variable
/// itself — `MECHA_RUN_POSTURE=interactive mecha tasks set …` — and be
/// recorded `owner-approved`. The registered shell's posture wins over the
/// variable, so it is refused. Fails on #293's code, which read the variable.
// Needs the `/proc` ancestry walk (Linux only); off Linux the registry
// fails closed instead, pinned by the test at the end of this file.
#[cfg(target_os = "linux")]
#[test]
fn a_delegated_shell_that_sets_the_variable_itself_is_still_refused() {
    let Some(f) = Fixture::new("") else { return };
    let _shell = f.under_shell(Some(RunPosture::Delegated));
    refused(
        &f.command(
            &["tasks", "set", "task-1", "--status", "done"],
            Some("interactive"),
        ),
        "delegated run's shell",
    );
    assert_eq!(f.status(), "next");
    assert!(records(&f.root).is_empty());
}

/// Review of #294: the registry's reader used to honour `MECHA_SHELLS_DIR`,
/// so a delegated run's command could point it at an empty directory, drop
/// the posture variable, and read as the owner's terminal (rule 4). The
/// location has no override now: the command is still refused under its
/// registered delegated shell. Fails on the head that honoured the variable.
// Needs the `/proc` ancestry walk (Linux only); off Linux the registry
// fails closed instead, pinned by the test at the end of this file.
#[cfg(target_os = "linux")]
#[test]
fn a_command_cannot_point_the_registry_somewhere_else() {
    let Some(f) = Fixture::new("") else { return };
    let _shell = f.under_shell(Some(RunPosture::Delegated));
    let decoy = f.root.join("decoy-shells");
    std::fs::create_dir_all(&decoy).unwrap();
    refused(
        &f.command_with(
            &["tasks", "set", "task-1", "--status", "done"],
            None,
            &[("MECHA_SHELLS_DIR", decoy.to_str().unwrap())],
        ),
        "delegated run's shell",
    );
    assert_eq!(f.status(), "next");
    assert!(records(&f.root).is_empty());
}

/// The variable with no registered shell behind it is a claim no marker
/// confirms, and refuses in every value — `interactive` first.
#[test]
fn a_claimed_posture_with_no_registered_shell_is_refused() {
    let Some(f) = Fixture::new("") else { return };
    for stamp in ["interactive", "delegated"] {
        refused(
            &f.command(&["tasks", "set", "task-1", "--status", "done"], Some(stamp)),
            "no registered mecha shell",
        );
    }
    assert_eq!(f.status(), "next");
    assert!(records(&f.root).is_empty());
}

/// Registering the *shell child*, not the hosting process: the owner's own
/// close — a `serve` board tap, whose parent is no registered shell — goes
/// through as the owner even while another run's delegated shell is live
/// and registered elsewhere.
// Needs the `/proc` ancestry walk (Linux only); off Linux the registry
// fails closed instead, pinned by the test at the end of this file.
#[cfg(target_os = "linux")]
#[test]
fn an_owner_close_is_unaffected_by_another_runs_registered_shell() {
    let Some(f) = Fixture::new("") else { return };
    let mut other = Command::new("sleep").arg("30").spawn().unwrap();
    let _elsewhere = f
        .shells()
        .register(other.id(), Some(RunPosture::Delegated), None)
        .unwrap();
    ok(&f.command(
        &[
            "tasks",
            "set",
            "task-1",
            "--status",
            "done",
            "--surface",
            "web",
        ],
        None,
    ));
    let closed = f.store().latest_closure("task-1").unwrap().unwrap();
    assert_eq!((closed.actor, closed.surface), (Actor::Owner, Surface::Web));
    let _ = other.kill();
    let _ = other.wait();
}

#[test]
fn a_denying_pre_task_close_hook_stops_the_move_with_nothing_changed() {
    let Some(f) = Fixture::new(
        "[[hook]]\nevent = \"pre_task_close\"\ncommand = \"echo 'not this week'; exit 2\"\n",
    ) else {
        return;
    };
    refused(
        &f.command(&["tasks", "set", "task-1", "--status", "done"], None),
        "not this week",
    );
    assert_eq!(f.status(), "next");
    assert!(records(&f.root).is_empty());
}

#[test]
fn an_observer_hook_receives_the_record() {
    let Some(f) = Fixture::new("") else { return };
    let seen = f.root.join("seen.json");
    std::fs::write(
        f.root.join("home/config.toml"),
        format!(
            "{}[[hook]]\nevent = \"task_closed\"\ncommand = \"cat > {}\"\n",
            std::fs::read_to_string(f.root.join("home/config.toml")).unwrap(),
            seen.display()
        ),
    )
    .unwrap();
    ok(&f.command(&["tasks", "set", "task-1", "--status", "dropped"], None));
    let payload: Value = serde_json::from_str(&std::fs::read_to_string(&seen).unwrap()).unwrap();
    assert_eq!(payload["event"], "task_closed");
    assert_eq!(payload["record"]["task"], "task-1");
    assert_eq!(payload["record"]["to"], "dropped");
    assert_eq!(payload["record"]["move"], "close");
}

#[test]
fn a_surface_the_build_cannot_name_is_refused_before_anything_moves() {
    let Some(f) = Fixture::new("") else { return };
    refused(
        &f.command(
            &[
                "tasks",
                "set",
                "task-1",
                "--status",
                "done",
                "--surface",
                "chat",
            ],
            None,
        ),
        "--surface",
    );
    assert_eq!(f.status(), "next");
}

/// The argv Slack's board taps derive (`slack::actions::Action::argv`, pinned
/// there by `a_drop_tap_round_trips_to_a_recorded_slack_closure`) — this
/// binary has no library target, so the test drives it with the same literal
/// words rather than through the executor.
fn slack_tap(status: &str) -> Vec<&str> {
    vec![
        "tasks",
        "set",
        "task-1",
        "--status",
        status,
        "--surface",
        "slack",
        "--only-open",
    ]
}

/// 1c's acceptance, Slack half: a Done tap and a Drop tap each close the
/// task through the one closure event, recorded as the owner on surface
/// `slack`, with the readout line written for the reply to read back.
#[test]
fn a_slack_tap_closure_is_recorded_on_the_slack_surface() {
    for status in ["done", "dropped"] {
        let Some(f) = Fixture::new("") else { return };
        ok(&f.command(&slack_tap(status), None));
        assert_eq!(f.status(), status);
        let (t, readout) = f.store().latest_with_readout("task-1").unwrap().unwrap();
        assert_eq!((t.kind, t.to.as_str()), (Move::Close, status));
        assert_eq!((t.actor, t.surface), (Actor::Owner, Surface::Slack));
        assert!(
            matches!(readout, Some(Entry::Readout { .. })),
            "the reply reads the readout from the record: {readout:?}"
        );
    }
}

/// A stale card: the listing was composed while the task was open, and the
/// owner closed it somewhere else since. Drop on a `done` task would have
/// turned the verdict into `dropped` with no record (it crosses no line), and
/// Next would have reopened it — against the session that did the work. The
/// row read at tap time refuses both, with nothing changed or recorded.
#[test]
fn a_stale_slack_tap_on_a_closed_task_changes_nothing() {
    let Some(f) = Fixture::new("") else { return };
    ok(&f.command(&["tasks", "set", "task-1", "--status", "done"], None));
    let before = records(&f.root).len();
    for status in ["dropped", "next", "done"] {
        refused(&f.command(&slack_tap(status), None), "already done");
        assert_eq!(f.status(), "done", "{status}");
        assert_eq!(records(&f.root).len(), before, "{status}");
    }
    // The guard is the tap's, not the verb's: the terminal can still move a
    // closed task, and that move is recorded as the reopen it is.
    ok(&f.command(&["tasks", "set", "task-1", "--status", "next"], None));
    assert_eq!(f.status(), "next");
}

/// 1c's acceptance, the mecha end of the graph-TUI half: `--surface
/// graph-tui` is a surface a caller may name, and the closure it makes is
/// recorded under it — what `mecha-graph tui` runs when `[board]
/// close_through` opts it in (A3, ljchang/mecha-graph#21).
#[test]
fn a_graph_tui_closure_is_recorded_on_the_graph_tui_surface() {
    let Some(f) = Fixture::new("") else { return };
    ok(&f.command(
        &[
            "tasks",
            "set",
            "task-1",
            "--status",
            "done",
            "--surface",
            "graph-tui",
        ],
        None,
    ));
    let t = f
        .store()
        .latest_closure("task-1")
        .unwrap()
        .expect("recorded");
    assert_eq!((t.actor, t.surface), (Actor::Owner, Surface::GraphTui));
}

/// A delegated run that strips the posture variable from its command is
/// still that run's child: the ancestry check refuses it. The test process
/// stands in for the run — its own pid in a live task-run marker makes it an
/// ancestor of the `mecha` it spawns.
// The ancestry check reads `/proc`, so it is Linux-only by construction
// (documented on `closure::parent_of` and in ARCHITECTURE); off Linux this
// test would assert a protection the platform cannot give (macOS CI).
#[cfg(target_os = "linux")]
#[test]
fn a_command_descended_from_a_live_task_run_is_refused_without_the_variable() {
    let Some(f) = Fixture::new("") else { return };
    let markers = mecha_core::runmarker::RunMarkers::new(f.root.join("home/taskruns"));
    std::fs::create_dir_all(markers.dir()).unwrap();
    std::fs::write(
        markers.dir().join("task-9.running"),
        json!({"pid": std::process::id(), "started_at": "2026-09-24T00:00:00Z"}).to_string(),
    )
    .unwrap();
    refused(
        &f.command(&["tasks", "set", "task-1", "--status", "done"], None),
        "delegated or scheduled run",
    );
    assert_eq!(f.status(), "next");
    assert!(records(&f.root).is_empty());
}

/// The silently-degrading guard: a closure whose record cannot be written
/// does not happen. The ledger's path is made a directory, so the append
/// fails whatever the process's privileges.
#[test]
fn a_closure_that_cannot_be_recorded_does_not_happen() {
    let Some(f) = Fixture::new("") else { return };
    std::fs::create_dir_all(f.root.join("home/closures/closures.jsonl")).unwrap();
    refused(
        &f.command(&["tasks", "set", "task-1", "--status", "done"], None),
        "nothing was changed",
    );
    assert_eq!(f.status(), "next");
}

/// A board the server truncated cannot say whether a missing row exists, so
/// a status change to a row past the cut is refused as *unknown* — naming
/// the truncation — never as "no such task" (found on review: the pre-read
/// is now load-bearing, and the old scan ignored `truncated`). With a cap of
/// one over two tasks, exactly one of the two moves falls past the cut.
#[test]
fn a_row_past_a_truncated_board_is_refused_as_unknown_not_missing() {
    let Some(f) = Fixture::new("MECHA_FIXTURE_BOARD_CAP = \"1\"\n") else {
        return;
    };
    std::fs::write(
        f.root.join("board/board.json"),
        json!({"v": 1, "next": 3, "tasks": [
            {"id": "task-1", "name": "Write the quarterly summary", "status": "next"},
            {"id": "task-2", "name": "Book the room", "status": "next"}
        ]})
        .to_string(),
    )
    .unwrap();
    // Which row the cap cut depends on the server's order, so ask it:
    // closing the visible one first would re-sort the board and bring the
    // other inside the cap.
    let listed: Value = serde_json::from_slice(
        &f.command(&["tasks", "list", "--json", "--closed"], None)
            .stdout,
    )
    .unwrap();
    assert_eq!(listed["truncated"], json!(true), "{listed}");
    let visible = listed["items"][0]["id"].as_str().unwrap().to_string();
    let hidden = if visible == "task-1" {
        "task-2"
    } else {
        "task-1"
    };
    let read = f.command(&["tasks", "read", hidden], None);
    refused(
        &read,
        &format!("The board returned only part of the list, so task {hidden} could not be found."),
    );
    let out = f.command(&["tasks", "set", hidden, "--status", "done"], None);
    refused(&out, "truncated");
    assert!(!String::from_utf8_lossy(&out.stderr).contains("no such task"));
    let board: Value =
        serde_json::from_str(&std::fs::read_to_string(f.root.join("board/board.json")).unwrap())
            .unwrap();
    let row = board["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == json!(hidden))
        .unwrap();
    assert_eq!(row["status"], json!("next"), "nothing moved");
}

/// Seed the fixture home's closure store with a transition whose board write
/// ended with an unknown outcome, as `mecha tasks set` records one when the
/// graph server's reply is lost.
fn seed_uncertain(f: &Fixture, from: &str, to: &str) -> String {
    use mecha_core::closure::{Actor, Move, Surface, Transition};
    let store = ClosureStore::open(f.root.join("home/closures")).unwrap();
    let t = Transition::new(
        "task-1",
        Some(from),
        to,
        Move::Close,
        Actor::Owner,
        Surface::Cli,
        vec![],
        None,
    );
    store.append(&Entry::Transition(t.clone())).unwrap();
    store
        .append(&Entry::Uncertain {
            of: t.id.clone(),
            at: chrono::Utc::now(),
            error: "connection reset".into(),
        })
        .unwrap();
    t.id
}

/// The fixture board's task log: `(task, kind, from, to, actor, surface)`.
fn log_lines(f: &Fixture) -> Vec<(String, String, String, String, String, String)> {
    let board: Value =
        serde_json::from_str(&std::fs::read_to_string(f.root.join("board/board.json")).unwrap())
            .unwrap();
    let word = |v: &Value| v.as_str().unwrap_or("-").to_string();
    board["events"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|e| {
                    (
                        word(&e["task"]),
                        word(&e["kind"]),
                        word(&e["from"]),
                        word(&e["to"]),
                        word(&e["actor"]),
                        word(&e["surface"]),
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Every task change mecha makes reaches the graph with who made it and
/// through which door: a capture, a capture from a named surface, a status
/// move, and a close. A change with no status sends nothing to log.
#[test]
fn every_task_change_tells_the_board_who_and_where() {
    let Some(f) = Fixture::new("") else { return };
    ok(&f.command(&["tasks", "add", "Book", "the", "room"], None));
    ok(&f.command(
        &["tasks", "add", "--surface", "slack", "--", "Order", "lunch"],
        None,
    ));
    ok(&f.command(
        &[
            "tasks",
            "set",
            "task-1",
            "--status",
            "waiting",
            "--surface",
            "web",
        ],
        None,
    ));
    ok(&f.command(&["tasks", "set", "task-1", "--due", "tomorrow"], None));
    ok(&f.command(
        &[
            "tasks",
            "set",
            "task-1",
            "--status",
            "done",
            "--surface",
            "tui",
        ],
        None,
    ));
    let line = |t: &str, k: &str, from: &str, to: &str, actor: &str, surface: &str| {
        (
            t.to_string(),
            k.to_string(),
            from.to_string(),
            to.to_string(),
            actor.to_string(),
            surface.to_string(),
        )
    };
    assert_eq!(
        log_lines(&f),
        vec![
            line("task-fx0002", "created", "-", "inbox", "owner", "cli"),
            line("task-fx0003", "created", "-", "inbox", "owner", "slack"),
            line("task-1", "status", "next", "waiting", "owner", "web"),
            line("task-1", "status", "waiting", "done", "owner", "tui"),
        ]
    );
}

/// A capture from a run with nobody present is logged as a run's, and the
/// surface the command text chose is not believed. Linux only, like the
/// other shell tests: placing a command under its registered shell reads
/// the process tree.
#[cfg(target_os = "linux")]
#[test]
fn a_capture_from_an_unattended_shell_is_logged_as_a_run_s() {
    let Some(f) = Fixture::new("") else { return };
    let _shell = f.under_shell(Some(RunPosture::Unattended));
    ok(&f.command(
        &[
            "tasks",
            "add",
            "--surface",
            "web",
            "--",
            "Chase",
            "the",
            "form",
        ],
        Some("unattended"),
    ));
    let lines = log_lines(&f);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!((lines[0].4.as_str(), lines[0].5.as_str()), ("run", "run"));
}

fn set_board_status(f: &Fixture, status: impl Into<Value>) {
    let path = f.root.join("board/board.json");
    let mut board: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    board["tasks"][0]["status"] = status.into();
    std::fs::write(&path, board.to_string()).unwrap();
}

/// A closure whose reply was lost but which did land is confirmed by the
/// next status change, not left unconfirmed forever — the retry finds the
/// board already `done`, classifies no move, and used to record nothing
/// (review of #293).
#[test]
fn an_uncertain_closure_that_landed_is_confirmed_by_the_next_status_change() {
    let Some(f) = Fixture::new("") else {
        return;
    };
    let id = seed_uncertain(&f, "next", "done");
    set_board_status(&f, "done");
    let out = f.command(&["tasks", "set", "task-1", "--status", "done"], None);
    ok(&out);
    assert!(String::from_utf8_lossy(&out.stderr).contains("did land"));
    assert!(records(&f.root)
        .iter()
        .any(|e| matches!(e, Entry::Confirmed { of, .. } if *of == id)));
    assert_eq!(f.store().unresolved_uncertain("task-1").unwrap(), None);
    assert_eq!(
        f.store().transitions().unwrap().len(),
        1,
        "the closure stands"
    );
}

/// And one that did not land is withdrawn, so a reader never counts it.
#[test]
fn an_uncertain_closure_that_did_not_land_is_withdrawn_by_the_next_status_change() {
    let Some(f) = Fixture::new("") else {
        return;
    };
    let id = seed_uncertain(&f, "next", "done");
    let out = f.command(&["tasks", "set", "task-1", "--status", "waiting"], None);
    ok(&out);
    assert!(String::from_utf8_lossy(&out.stderr).contains("did not land"));
    assert!(records(&f.root)
        .iter()
        .any(|e| matches!(e, Entry::Aborted { of, .. } if *of == id)));
    assert!(f.store().transitions().unwrap().is_empty());
}

/// A board at neither end of the uncertain move is evidence of nothing —
/// something else moved the row — so the record stays uncertain rather than
/// being withdrawn as a move that did not happen (review of #293: the
/// earlier two-way read withdrew it).
#[test]
fn an_uncertain_closure_with_the_board_at_neither_end_stays_uncertain() {
    let Some(f) = Fixture::new("") else {
        return;
    };
    let id = seed_uncertain(&f, "next", "done");
    set_board_status(&f, "waiting");
    let out = f.command(&["tasks", "set", "task-1", "--status", "next"], None);
    ok(&out);
    assert!(String::from_utf8_lossy(&out.stderr).contains("still unsettled"));
    assert!(!records(&f.root)
        .iter()
        .any(|e| matches!(e, Entry::Aborted { of, .. } if *of == id)));
    assert_eq!(
        f.store()
            .unresolved_uncertain("task-1")
            .unwrap()
            .map(|t| t.id),
        Some(id)
    );
}

/// The `shell` tool registers the pid of the process it spawned, and `bash
/// -lc '<one simple command>'` execs that command in place — so for a bare
/// `mecha tasks set …` the registered pid *is* the reader's own. The walk
/// must check its own pid first; on the previous head it started at the
/// parent, missed the registration, and refused an interactive run's
/// legitimate close under rule 5 (review of #294). `exec` makes the
/// in-place replacement deterministic here, and the shell waits on stdin so
/// the registration is written before the binary starts, as it is in the
/// harness (where `mecha tasks set`'s startup outlasts the write).
#[test]
fn a_command_exec_d_in_place_by_its_registered_shell_finds_its_own_registration() {
    use std::io::Write;
    let Some(f) = Fixture::new("") else {
        return;
    };
    let mut child = Command::new("bash")
        .args([
            "-c",
            "read -r _; exec \"$0\" tasks set task-1 --status done",
            env!("CARGO_BIN_EXE_mecha"),
        ])
        .current_dir(f.root.join("work"))
        .env("MECHA_HOME", f.root.join("home"))
        .env("MECHA_SESSION_KIND", "test")
        .env(mecha_core::closure::POSTURE_ENV, "interactive")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let _registration = f
        .shells()
        .register(child.id(), Some(RunPosture::Interactive), Some("call-exec"))
        .unwrap();
    child.stdin.take().unwrap().write_all(b"\n").unwrap();
    let out = child.wait_with_output().unwrap();
    ok(&out);
    let closed = f.store().latest_closure("task-1").unwrap().unwrap();
    assert_eq!(
        (closed.actor, closed.surface),
        (Actor::OwnerApproved, Surface::Chat)
    );
}

/// Off Linux there is no `/proc` to walk, so the check sees only the
/// command's own pid; with any live shell registered it refuses rather than
/// guess the command is the owner's (the fail-closed choice, documented on
/// `closure::decide`). The cost, named: the owner's own terminal cannot close
/// a task while a run's shell is live.
#[cfg(not(target_os = "linux"))]
#[test]
fn off_linux_a_live_registered_shell_refuses_a_close_it_cannot_place() {
    let Some(f) = Fixture::new("") else {
        return;
    };
    let _shell = f.under_shell(Some(RunPosture::Interactive));
    let out = f.command(&["tasks", "set", "task-1", "--status", "done"], None);
    assert!(!out.status.success(), "must be refused off Linux");
    assert_eq!(f.status(), "next", "nothing moved");
}

#[cfg(target_os = "linux")]
#[test]
fn a_runs_shell_cannot_correct_a_reading_even_with_an_owner_surface() {
    let Some(f) = Fixture::new("") else { return };
    for posture in [RunPosture::Interactive, RunPosture::Delegated] {
        let _shell = f.under_shell(Some(posture));
        for (verb, word) in [("lane", "mecha"), ("shape", "look-up")] {
            refused(
                &f.command(&["tasks", verb, "task-1", word, "--surface", "web"], None),
                "Only the owner can",
            );
        }
    }
    assert!(log_lines(&f).is_empty());
}

#[test]
fn correcting_the_shape_resets_the_lane_and_stamps_the_owner() {
    let Some(f) = Fixture::new("") else { return };
    for (verb, word) in [
        ("shape", "look-up"),
        ("lane", "yours"),
        ("shape", "reach-someone"),
        ("lane", "yours"),
        ("shape", "decide"),
        ("lane", "yours"),
        ("shape", "wait-for"),
    ] {
        ok(&f.command(&["tasks", verb, "task-1", word, "--surface", "web"], None));
    }
    let events = log_lines(&f);
    assert_eq!(
        events.iter().map(|e| e.3.as_str()).collect::<Vec<_>>(),
        [
            "look-up",
            "mecha",
            "yours",
            "reach-someone",
            "shared",
            "yours",
            "decide",
            "shared",
            "yours",
            "wait-for",
            "shared"
        ]
    );
    assert!(events.iter().all(|e| e.4 == "owner" && e.5 == "web"));
}

#[test]
fn whole_form_is_one_capture_and_private_notes_stay_out_of_the_receipt() {
    use std::io::Write;
    use std::process::Stdio;
    let Some(f) = Fixture::new("") else { return };
    std::fs::write(
        f.root.join("board/entities.json"),
        r#"{"entities":{"p-1":{"id":"p-1","name":"Indigo fins"}}}"#,
    )
    .unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_mecha"))
        .args([
            "tasks",
            "add",
            "--surface",
            "web",
            "--json",
            "--notes-stdin",
            "--project",
            "p-1",
            "--due",
            "2027-01-03",
            "--context",
            "@shed",
            "--lane",
            "shared",
            "--",
            "Polish brass",
        ])
        .current_dir(f.root.join("work"))
        .env("MECHA_HOME", f.root.join("home"))
        .env("MECHA_SESSION_KIND", "test")
        .env_remove(mecha_core::closure::POSTURE_ENV)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"thin sheets\n")
        .unwrap();
    let out = child.wait_with_output().unwrap();
    ok(&out);
    let reply: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(reply["lane"], "shared");
    assert!(!reply.to_string().contains("thin sheets"));
    let bad = f.command(
        &[
            "tasks",
            "add",
            "--project",
            "p-missing",
            "--lane",
            "mecha",
            "--",
            "Spare wings",
        ],
        None,
    );
    assert!(!bad.status.success());
    let board: Value =
        serde_json::from_slice(&std::fs::read(f.root.join("board/board.json")).unwrap()).unwrap();
    assert_eq!(board["tasks"].as_array().unwrap().len(), 2);
    let saved = &board["tasks"][1];
    assert_eq!(saved["id"], reply["id"]);
    assert_eq!(saved["name"], "Polish brass");
    assert_eq!(saved["notes"], "thin sheets\n");
    let home = f.root.join("home");
    let id = saved["id"].as_str().unwrap();
    assert!(mecha_core::capture::confirmed_notes(
        &home,
        id,
        "thin sheets\n"
    ));
    assert_eq!(saved["context"], "@shed");
    assert_eq!(saved["project_id"], "p-1");
    assert_eq!(saved["due_at"], "2027-01-03");
    assert_eq!(board["events"][0]["surface"], "web");
    assert_eq!(board["events"][0]["actor"], "owner");
    let listed = f.command(&["tasks", "list", "--include-parked", "--json"], None);
    ok(&listed);
    let older: Value = serde_json::from_slice(&listed.stdout).unwrap();
    assert_eq!(older["projects_supported"], false);
    assert_eq!(older["items"].as_array().unwrap().len(), 2);
}

#[test]
fn an_owner_chooses_any_lane_except_on_protected_mail_tasks() {
    let Some(f) = Fixture::new("") else { return };
    let path = f.root.join("board/board.json");
    let old = "Open the crates";
    for (shape, mail_name, allowed) in [
        ("reach-someone", None, "shared"),
        (
            "reach-someone",
            Some("Mail from parts@example.com"),
            "shared",
        ),
        ("reach-someone", Some(old), "yours"),
        ("look-up", None, "mecha"),
        ("look-up", Some("Mail"), "yours"),
        ("assemble-and-draft", None, "shared"),
        (
            "assemble-and-draft",
            Some("Mail from parts@example.com"),
            "shared",
        ),
        ("assemble-and-draft", Some(old), "yours"),
        ("unknown", None, "yours"),
    ] {
        let mut row = json!({"id":"task-1","name":mail_name.unwrap_or("Check the lamps"),
                             "status":"next","shape":shape,"lane":"yours"});
        if mail_name.is_some() {
            row["captured_from"] = json!({"kind":"mail","id":"gaskets"});
        }
        std::fs::write(&path, json!({"v":1,"next":2,"tasks":[row]}).to_string()).unwrap();
        for lane in ["shared", "mecha", "yours"] {
            let out = f.command(&["tasks", "lane", "task-1", lane], None);
            if mail_name.is_none() || lane == "yours" || lane == allowed {
                ok(&out);
            } else if mail_name == Some(old) {
                refused(&out, "Tasks from mail stay yours for now.");
            } else {
                refused(&out, "this kind of task");
            }
        }
    }
}

#[test]
fn task_list_cleans_secondary_labels_and_clips_secondary_names() {
    let Some(f) = Fixture::new("") else { return };
    let name = format!("Mail from {}@example.com", "lamp".repeat(14));
    let tasks = json!([
        {"id":"task-1","name":"Count the lamps","status":"next",
         "captured_from":{"kind":"mail","id":"lamps","label":"La\u{202e}mps\nordered"}},
        {"id":"task-2","name":name,"status":"next",
         "captured_from":{"kind":"mail","id":"crates","label":"Count the crates"}}
    ]);
    std::fs::write(
        f.root.join("board/board.json"),
        json!({"v":1,"next":3,"tasks":tasks}).to_string(),
    )
    .unwrap();
    let list = f.command(&["tasks", "list"], None);
    ok(&list);
    let text = String::from_utf8(list.stdout).unwrap();
    assert!(text.contains(" — Lamps ordered  ·"), "{text}");
    let second = text
        .lines()
        .find(|line| line.trim_start().starts_with("Mail from"))
        .unwrap();
    assert_eq!(second.trim().chars().count(), 52);
    assert!(second.ends_with('…'));
}

#[test]
fn mail_capture_keeps_prose_in_the_label_and_saves_a_typed_reading() {
    use mecha_core::mail_triage::{Record, TriageStore};
    let name = "Mail from parts@example.com on 2026-12-18 (review)";
    let label = "Lamp shades need a count";
    for mode in ["save", "ignore", "refuse"] {
        let Some(f) = Fixture::new(&format!("MECHA_FIXTURE_READING = {mode:?}\n")) else {
            return;
        };
        let config = f.root.join("home/config.toml");
        let settings = std::fs::read_to_string(&config).unwrap();
        std::fs::write(
            config,
            settings.replace("[features]", "[features]\nmail = true"),
        )
        .unwrap();
        let store = TriageStore::open(f.root.join("home/mail-triage")).unwrap();
        let mut rec: Record = serde_json::from_value(json!({
            "thread_id":"gaskets", "account":"crates", "state":"classified",
            "date":"2026-12-18T20:01:02Z", "from":"parts@example.com", "subject":"Shades, lot 12",
            "verdict":{"bucket":"respond","urgency":"week","proposed":"reply",
                       "one_line":label,"request_type":"review","deadline":"2026-12-24"}
        }))
        .unwrap();
        assert_eq!(
            store.put(&rec).unwrap(),
            mecha_core::mail_triage::Put::Written
        );
        let out = f.command(&["mail", "task", "gaskets"], None);
        ok(&out);
        let warning = String::from_utf8_lossy(&out.stderr);
        assert_eq!(
            warning.contains("To save task readings, update mecha-graph."),
            mode != "save",
            "{warning}"
        );
        let list = f.command(&["tasks", "list", "--json"], None);
        ok(&list);
        let board: Value = serde_json::from_slice(&list.stdout).unwrap();
        let items = board["items"].as_array().unwrap();
        assert_eq!(items.len(), 2);
        let row = items.iter().find(|t| t["id"] != "task-1").unwrap();
        assert_eq!(row["name"], name);
        assert_eq!(row["captured_from"]["label"], label);
        assert_eq!(row["due_at"], "2026-12-24");
        if mode != "save" {
            assert!(row["shape"].is_null());
            let id = row["id"].as_str().unwrap();
            ok(&f.command(&["--provider", "absent", "tasks", "read", id], None));
            continue;
        }
        assert_eq!(row["shape"], "reach-someone");
        assert_eq!(row["lane"], "shared");
        let events = log_lines(&f);
        assert_eq!(events.len(), 3);
        assert!(events[1..]
            .iter()
            .all(|e| e.4 == "harness" && e.5 == "capture"));
        let list = f.command(&["tasks", "list"], None);
        ok(&list);
        let text = String::from_utf8(list.stdout).unwrap();
        assert!(text.find(label).unwrap() < text.find(name).unwrap());
        assert_eq!(text.matches(label).count(), 1);

        rec.verdict = None;
        rec.date = "2026-12-18 open crates".into();
        assert_eq!(
            store.put(&rec).unwrap(),
            mecha_core::mail_triage::Put::Written
        );
        let out = f.command(
            &[
                "mail",
                "task",
                "gaskets",
                "--name",
                "Count the lamps",
                "--due",
                "2026-12-24",
            ],
            None,
        );
        ok(&out);
        let board: Value =
            serde_json::from_slice(&std::fs::read(f.root.join("board/board.json")).unwrap())
                .unwrap();
        let owner = &board["tasks"][2];
        assert_eq!(owner["name"], "Count the lamps");
        assert_eq!(owner["captured_from"]["label"], "Shades, lot 12");
        assert!(owner["captured_from"].get("at").is_none());
        assert_eq!(owner["due_at"], "2026-12-24");
        assert!(owner["shape"].is_null());
    }
}

#[test]
fn tasks_read_names_a_missing_id_on_one_line() {
    let Some(f) = Fixture::new("") else { return };
    let out = f.command(&["tasks", "read", "task-lamps"], None);
    assert!(!out.status.success(), "{out:?}");
    assert!(out.stdout.is_empty());
    assert_eq!(
        String::from_utf8(out.stderr).unwrap(),
        "mecha: No open task matches task-lamps.\n"
    );
}

#[test]
fn capture_skips_busy_readers_and_reports_the_unread_task_on_provider_failure() {
    let Some(f) = Fixture::new("") else { return };
    let read = || {
        f.command(
            &["--provider", "absent", "tasks", "read", "task-1", "--json"],
            None,
        )
    };
    let lock = std::fs::File::create(f.root.join("home/capture.lock")).unwrap();
    lock.lock().unwrap();
    let skipped = |why: &str| {
        let out = read();
        ok(&out);
        let said = String::from_utf8_lossy(&out.stderr);
        assert!(said.contains(why), "{said}");
    };
    skipped("another reading is under way");
    drop(lock);
    let seats = mecha_core::permit::Permits::new(
        f.root.join("home/permits"),
        mecha_core::permit::DEFAULT_BACKGROUND_PERMITS,
    );
    let held: Vec<_> = (0..seats.capacity())
        .map(|_| seats.take("lamp").unwrap().unwrap())
        .collect();
    skipped("other background work holds the model");
    drop(held);
    let out = read();
    refused(&out, "Could not read task-1");
    assert_eq!(
        serde_json::from_slice::<Value>(&out.stdout).unwrap()["items"],
        json!([])
    );
    assert!(log_lines(&f).is_empty());
    ok(&f.command(&["tasks", "shape", "task-1", "look-up"], None));
    ok(&read());
}

// The fixture advertises the older graph schema for notes, now and working.
#[test]
fn an_older_board_defaults_owner_fields_and_refuses_a_mixed_edit_before_closing() {
    let Some(f) = Fixture::new("") else { return };
    let out = f.command(&["tasks", "list", "--json"], None);
    ok(&out);
    let board: Value = serde_json::from_slice(&out.stdout).unwrap();
    let row = &board["items"][0];
    assert_eq!(row.get("notes"), Some(&Value::Null));
    assert_eq!(row["now"], false);
    for flags in [
        &["--notes", "private marker", "--status", "done"][..],
        &["--now", "false"],
        &["--status", "working"],
    ] {
        let mut args = vec!["tasks", "set", "task-1"];
        args.extend_from_slice(flags);
        let out = f.command(&args, None);
        refused(&out, "update mecha-graph");
        assert!(!String::from_utf8_lossy(&out.stderr).contains("private marker"));
        assert_eq!(f.status(), "next");
        assert!(records(&f.root).is_empty());
    }
}

#[cfg(target_os = "linux")]
#[test]
fn a_delegated_shell_cannot_move_a_task_with_an_unreadable_status() {
    let Some(f) = Fixture::new("") else { return };
    let _shell = f.under_shell(Some(RunPosture::Delegated));
    for status in [Value::Null, json!(false), json!("future")] {
        set_board_status(&f, status);
        refused(
            &f.command(
                &["tasks", "set", "task-1", "--status", "next"],
                Some("delegated"),
            ),
            "Blocked by policy:",
        );
    }
}

#[cfg(target_os = "linux")]
#[test]
fn even_an_interactive_shell_cannot_move_the_owners_working_task() {
    let Some(f) = Fixture::new("") else { return };
    let _shell = f.under_shell(Some(RunPosture::Interactive));
    set_board_status(&f, "working");
    for to in ["next", "done"] {
        refused(
            &f.command(
                &["tasks", "set", "task-1", "--status", to, "--surface", "web"],
                None,
            ),
            "Blocked by policy:",
        );
    }
    assert_eq!(f.status(), "working");
    assert!(records(&f.root).is_empty());
}

// Run this test binary as a small MCP peer so the older fixture stays useful.
// Return the row on every edit, as the graph does even on a schedule change.
fn task_field_server() {
    for line in std::io::stdin().lines() {
        let request: Value = serde_json::from_str(&line.unwrap()).unwrap();
        let Some(id) = request.get("id") else {
            continue;
        };
        let mut row =
            json!({"id":"task-1", "status":"working", "notes":"private marker", "now":true});
        let result = match request["method"].as_str().unwrap() {
            "initialize" => json!({}),
            "tools/list" => json!({"tools":[
                {"name":"kg_task_list","inputSchema":{"type":"object"}},
                {"name":"kg_task_update","inputSchema":{"type":"object","properties":{
                    "status":{"enum":mecha_core::closure::TASK_STATUSES},
                    "notes":{"type":["string","null"]},"now":{"type":"boolean"}
                }}}
            ]}),
            "tools/call" => {
                let answer = if request["params"]["name"] == "kg_task_list" {
                    json!({"items":[row]})
                } else {
                    let args = &request["params"]["arguments"];
                    let ok = args
                        == &json!({"task":"task-1","notes":"--private marker\n","now":true,"actor":"owner","surface":"web"})
                        || args
                            == &json!({"task":"task-1","status":"done","notes":"","now":false,"actor":"owner","surface":"cli"});
                    if !ok {
                        panic!("unexpected task edit");
                    }
                    if let Some(status) = args.get("status") {
                        row["status"] = status.clone();
                        row["notes"] = Value::Null;
                        row["now"] = args["now"].clone();
                    }
                    json!({"status":"updated","task":row})
                };
                json!({"content":[{"type":"text","text":answer.to_string()}]})
            }
            _ => continue,
        };
        println!("\n{}", json!({"jsonrpc":"2.0","id":id,"result":result}));
    }
}

#[test]
fn owner_fields_reach_the_graph_with_their_stamp_and_stay_out_of_the_ledger() {
    if std::env::var_os("MECHA_TEST_TASK_FIELDS_PEER").is_some() {
        return task_field_server();
    }
    let Some(f) = Fixture::new("") else { return };
    let config = format!(
        r#"
[features]
graph = true
[[mcp]]
name = "graph"
command = {:?}
args = ["--exact", "owner_fields_reach_the_graph_with_their_stamp_and_stay_out_of_the_ledger", "--nocapture"]
[mcp.env]
MECHA_TEST_TASK_FIELDS_PEER = "1"
"#,
        std::env::current_exe().unwrap()
    );
    std::fs::write(f.root.join("home/config.toml"), config).unwrap();
    let listed = f.command(&["tasks", "list", "--json"], None);
    ok(&listed);
    let board: Value = serde_json::from_slice(&listed.stdout).unwrap();
    assert_eq!(board["items"][0]["notes"], "private marker");
    assert_eq!(board["items"][0]["notes_confirmed"], false);
    assert_eq!(board["items"][0]["now"], true);

    let edit = f.command_with(
        &[
            "tasks",
            "set",
            "task-1",
            "--notes",
            "--private marker\n",
            "--now",
            "true",
            "--surface",
            "web",
        ],
        None,
        &[("MECHA_LOG", "debug")],
    );
    ok(&edit);
    let home = f.root.join("home");
    assert!(mecha_core::capture::confirmed_notes(
        &home,
        "task-1",
        "--private marker\n"
    ));
    assert!(!String::from_utf8_lossy(&edit.stderr).contains("private marker"));
    assert!(!String::from_utf8_lossy(&edit.stdout).contains("private marker"));
    assert!(records(&f.root).is_empty());

    let close = f.command(
        &[
            "tasks", "set", "task-1", "--notes", "", "--now", "false", "--status", "done",
        ],
        None,
    );
    ok(&close);
    assert!(!mecha_core::capture::confirmed_notes(
        &home,
        "task-1",
        "--private marker\n"
    ));
    let ledger = std::fs::read_to_string(f.root.join("home/closures/closures.jsonl")).unwrap();
    assert!(ledger.contains("working"));
    assert!(!ledger.contains("private marker"));
}

#[cfg(target_os = "linux")]
#[test]
fn only_the_owner_changes_automatic_starts_and_unknown_kinds_survive() {
    let Some(f) = Fixture::new("") else { return };
    let path = f.root.join("home/task-auto.json");
    std::fs::write(&path, r#"{"future":"2026-01-01T00:00:00Z"}"#).unwrap();
    let on = ["tasks", "auto", "look-up", "on"];
    ok(&f.command(&on, None));
    let saved = std::fs::read(&path).unwrap();
    let choices: Value = serde_json::from_slice(&saved).unwrap();
    assert!(choices["look-up"].is_string() && choices["future"].is_string());
    ok(&f.command(&on, None));
    assert_eq!(saved, std::fs::read(&path).unwrap());
    for shape in ["decide", "wait-for"] {
        refused(
            &f.command(&["tasks", "auto", shape, "on"], None),
            "cannot start",
        );
    }
    let off = ["tasks", "auto", "look-up", "off"];
    for posture in [
        RunPosture::Interactive,
        RunPosture::Delegated,
        RunPosture::Unattended,
    ] {
        let _shell = f.under_shell(Some(posture));
        refused(&f.command(&off, None), "owner");
    }
    assert_eq!(saved, std::fs::read(&path).unwrap());
    ok(&f.command(&off, None));
    let listing = f.command(&["tasks", "auto"], None);
    ok(&listing);
    let text = String::from_utf8(listing.stdout).unwrap();
    assert!(text.contains("look-up  off") && !text.contains("future"));
}
