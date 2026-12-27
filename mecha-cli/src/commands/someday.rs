//! Someday (W25, `WORK-MANAGER-DESIGN.md` §12): a task nobody has touched
//! for sixty days, with no date ahead, moves out of the main view.
//!
//! The graph decides what is idle, and compares the activity stamp again as
//! it parks, so an edit made during the sweep wins. It cannot see mecha's
//! own stores, so what holds a task here is checked first. **A store that
//! cannot be read parks nothing**: moving a task the owner is being asked
//! about would hide the ask's subject, and "unreadable" is not "nothing".
use super::review::{graph_cli, graph_json};
use anyhow::{Context, Result};
use chrono::{DateTime, Duration, NaiveDate, Utc};
use mecha_core::{
    asks::{self, Ask, Board, Listing},
    mail_triage::{Record, TriageStore},
    work_brief::Store as Briefs,
    workflow::{Workflow, WorkflowStore},
};
use serde_json::Value;

const IDLE_DAYS: i64 = 60;

#[derive(serde::Deserialize)]
struct Idle {
    node_id: String,
    last_activity_at: String,
}

/// What mecha knows that can keep a task on the board.
struct Holds {
    work: Vec<Workflow>,
    asks: Vec<Ask>,
    mail: Vec<Record>,
    /// The tasks with a plan still in play, agreed or not.
    planned: Vec<String>,
}

impl Holds {
    fn read(board: &Value) -> Result<Self> {
        let asks = Listing::read(asks::outbox_root(), None).ordered(Board::Read(board));
        anyhow::ensure!(
            asks.gaps.is_empty(),
            "Could not read everything waiting on you ({}).",
            asks.gaps.iter().copied().collect::<Vec<_>>().join(", ")
        );
        Ok(Self {
            work: WorkflowStore::default_store()?.list()?,
            asks: asks.items,
            mail: match TriageStore::open_existing_default() {
                Some(store) => store.list_whole()?,
                None => vec![],
            },
            planned: Briefs::in_home(&mecha_core::work::mecha_home()?)
                .in_play()?
                .into_iter()
                .filter_map(|item| item.task_id)
                .collect(),
        })
    }

    fn hold(&self, row: &Value, now: DateTime<Utc>) -> bool {
        let Some(id) = row["id"].as_str() else {
            return true;
        };
        date_just_came(row, now)
            || self.asks.iter().any(|a| a.task.as_deref() == Some(id))
            || self.planned.iter().any(|task| task == id)
            || self
                .mail
                .iter()
                .any(|r| r.needs_reply_check() && (r.reply_task_id() == Some(id) || r.carries(row)))
            || self.work.iter().any(|w| held_by_work(w, row, now))
    }
}

/// A date the owner set arriving is news, though nothing was edited: a task
/// must not leave the board on the day it is due or comes back. A date that
/// cannot be read holds too.
fn date_just_came(row: &Value, now: DateTime<Utc>) -> bool {
    ["due_at", "defer_until"].iter().any(|key| {
        !row[key].is_null()
            && row[key]
                .as_str()
                .and_then(|s| s.get(..10)?.parse::<NaiveDate>().ok())
                .is_none_or(|day| day > (now - Duration::days(IDLE_DAYS)).date_naive())
    })
}

/// The run records that keep a task on the board: something unsettled, or
/// anything that happened inside the window. The graph's stamp does not
/// move when a run ends or a question is answered. An accepted follow-up
/// names the conversation and not the task. `updated_at` is not read,
/// because a daily reminder moves it with nobody involved.
fn held_by_work(w: &Workflow, row: &Value, now: DateTime<Utc>) -> bool {
    let id = row["id"].as_str();
    let session = row["session"].as_str().filter(|s| !s.is_empty());
    (Some(w.id.as_str()) == id
        || w.task_id.as_deref() == id
        || session.is_some_and(|s| w.names_session(s)))
        && w.closed_at.is_none()
        && (w.waiting()
            || w.runner_pid.is_some()
            || w.commitment.is_some()
            || !w.actions_resolved()
            || w.events
                .iter()
                .any(|e| e.at > now - Duration::days(IDLE_DAYS)))
}

/// Move what is idle and unheld. Returns how many moved. With `dry_run`,
/// say which would, and change nothing. `board` is the open tasks, read
/// only when something is idle.
pub(super) async fn sweep(
    dry_run: bool,
    board: impl AsyncFnOnce() -> Result<Value>,
) -> Result<usize> {
    let now = Utc::now();
    let idle: Vec<Idle> = serde_json::from_value(graph_json(&[
        "task-park-candidates",
        "--json",
        "--days",
        &IDLE_DAYS.to_string(),
        "--now",
        &now.format("%Y-%m-%d %H:%M:%S").to_string(),
    ])?)
    .context("The graph's list of idle tasks could not be read.")?;
    if idle.is_empty() {
        return Ok(0);
    }
    let board = board().await?;
    let rows = board["items"]
        .as_array()
        .context("The board did not return a task list.")?;
    let holds = Holds::read(&board)?;
    let mut moved = 0;
    for Idle {
        node_id: id,
        last_activity_at,
    } in idle
    {
        // A row the board left out is unknown, so its task stays.
        let row = rows.iter().find(|row| row["id"] == id.as_str());
        if row.is_none_or(|row| holds.hold(row, now)) {
            continue;
        }
        if dry_run {
            println!("{id} would move to Someday. Last activity: {last_activity_at} UTC.");
            moved += 1;
            continue;
        }
        // One refusal is usually an edit that landed since the list was
        // read. It must not keep the others on the board.
        match graph_cli(&[
            "task-park",
            "--json",
            "--actor",
            "harness",
            "--surface",
            "someday",
            "--last-activity-at",
            &last_activity_at,
            "--",
            &id,
        ]) {
            Ok(_) => {
                println!("{id} moved to Someday.");
                moved += 1;
            }
            Err(e) => eprintln!("mecha: {id} stays on the board: {e:#}"),
        }
    }
    Ok(moved)
}

/// Where the last failed sweep is kept until one works. The scheduler starts
/// the sweep detached, so nobody sees its error; the doctor reads this.
pub(super) fn note(outcome: &Result<usize>) -> Result<()> {
    let path = mecha_core::doctor::someday_failure(&mecha_core::work::mecha_home()?);
    match outcome {
        Err(e) if !path.exists() => std::fs::write(
            &path,
            serde_json::json!({"since": Utc::now(), "why": format!("{e:#}")}).to_string(),
        )?,
        Err(_) => {}
        Ok(_) => match std::fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
            _ => {}
        },
    }
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use mecha_core::questions::QuestionStore;
    use serde_json::json;
    use std::os::unix::fs::PermissionsExt;

    /// A stand-in graph: three idle tasks, and a log of what was parked.
    struct Graph {
        home: crate::testenv::HomeGuard,
        was: Option<String>,
    }
    impl Graph {
        fn new(tag: &str) -> Self {
            let home = crate::testenv::HomeGuard::new(tag);
            let bin = home.dir.join("graph");
            std::fs::write(
                &bin,
                format!(
                    r#"#!/bin/sh
case "$1" in
task-park-candidates) echo '[{{"node_id":"task-lamp","last_activity_at":"2026-01-02 03:04:05"}},{{"node_id":"task-crate","last_activity_at":"2026-01-03 03:04:05"}},{{"node_id":"task-gasket","last_activity_at":"2026-01-04 03:04:05"}}]';;
task-park) [ "${{10}}" = task-lamp ] && [ -e "{0}/edited" ] && {{ echo changed >&2; exit 1; }}
  echo "$4 $6 $8 ${{10}}" >> "{0}/parked"; echo '{{}}';;
*) exit 2;;
esac
"#,
                    home.dir.display()
                ),
            )
            .unwrap();
            std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
            // HomeGuard holds the environment lock for as long as this lives.
            let was = std::env::var("MECHA_GRAPH_BIN").ok();
            std::env::set_var("MECHA_GRAPH_BIN", &bin);
            Self { home, was }
        }
        fn parked(&self) -> String {
            std::fs::read_to_string(self.home.dir.join("parked")).unwrap_or_default()
        }
    }
    impl Drop for Graph {
        fn drop(&mut self) {
            match &self.was {
                Some(v) => std::env::set_var("MECHA_GRAPH_BIN", v),
                None => std::env::remove_var("MECHA_GRAPH_BIN"),
            }
        }
    }

    fn rows() -> Value {
        json!({"today": "2026-06-01", "truncated": false, "items": [
            {"id": "task-lamp", "name": "lamp", "status": "next", "session": "s-lamp"},
            {"id": "task-crate", "name": "crate", "status": "next"},
            {"id": "task-gasket", "name": "gasket", "status": "inbox"},
        ]})
    }
    async fn go(dry_run: bool) -> Result<usize> {
        sweep(dry_run, async || Ok(rows())).await
    }
    fn work(id: &str, at: DateTime<Utc>) -> Workflow {
        let mut w = Workflow::new(id.into(), id.into(), std::env::temp_dir(), at);
        w.task_id = Some(id.into());
        w
    }

    #[tokio::test]
    async fn idle_tasks_move_as_the_harness_and_a_changed_one_holds_up_no_other() {
        let g = Graph::new("someday-moves");
        assert_eq!(go(true).await.unwrap(), 3);
        assert_eq!(g.parked(), "", "a preview changes nothing");
        std::fs::write(g.home.dir.join("edited"), "").unwrap();
        assert_eq!(go(false).await.unwrap(), 2);
        assert_eq!(
            g.parked(),
            "harness someday 2026-01-03 03:04:05 task-crate\n\
             harness someday 2026-01-04 03:04:05 task-gasket\n"
        );
    }

    #[tokio::test]
    async fn a_task_the_board_left_out_stays() {
        let g = Graph::new("someday-missing");
        let one = async || Ok(json!({"items": [{"id": "task-crate"}]}));
        assert_eq!(sweep(false, one).await.unwrap(), 1);
        assert!(g.parked().ends_with("task-crate\n"));
    }

    /// Each store alone: a damaged file in it moves nothing.
    #[tokio::test]
    async fn an_unreadable_store_moves_nothing_and_the_doctor_says_so() {
        let g = Graph::new("someday-unread");
        for file in [
            "workflows/task-x.json",
            "mail-triage/x.json",
            "work-briefs/x.json",
            "questions/x.json",
        ] {
            let path = g.home.dir.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, "{").unwrap();
            let out = go(false).await;
            assert!(out.is_err(), "{file}");
            assert_eq!(g.parked(), "", "{file}");
            note(&out).unwrap();
            std::fs::remove_file(&path).unwrap();
        }
        let found = mecha_core::doctor::check_someday(&g.home.dir);
        assert_eq!(found.len(), 1);
        let out = go(false).await;
        assert_eq!(*out.as_ref().unwrap(), 3);
        note(&out).unwrap();
        assert!(mecha_core::doctor::check_someday(&g.home.dir).is_empty());
    }

    #[test]
    fn what_holds_a_task_is_unsettled_or_recent_work_of_its_own() {
        let now = Utc::now();
        let old = now - Duration::days(90);
        let board = rows();
        let (lamp, crate_) = (&board["items"][0], &board["items"][1]);
        let mut w = work("task-lamp", old);
        w.record("run_finished", "", old);
        // A daily reminder is not somebody touching the task.
        w.updated_at = now;
        assert!(!held_by_work(&w, lamp, now));
        let holds = |why: &str, change: &dyn Fn(&mut Workflow)| {
            let mut w = w.clone();
            change(&mut w);
            assert!(held_by_work(&w, lamp, now), "{why}");
            assert!(!held_by_work(&w, crate_, now), "{why}: another task's");
            w.closed_at = Some(now);
            assert!(!held_by_work(&w, lamp, now), "{why}: closed");
        };
        holds("a live run", &|w| w.runner_pid = Some(7));
        holds("an open question", &|w| {
            w.observed.insert("question:q".into(), "open".into());
        });
        holds("a recent event", &|w| {
            w.record("run_finished", "", now - Duration::days(59))
        });
        // An accepted follow-up has its own id and only the conversation.
        holds("a follow-up", &|w| {
            w.id = "followup-1".into();
            w.task_id = None;
            w.session_id = Some("s-lamp".into());
            w.commitment = Some(
                serde_json::from_value(json!({"party": "owner", "source": "followup:1"})).unwrap(),
            );
        });
    }

    #[test]
    fn asks_plans_owed_replies_and_dates_hold_their_own_task_only() {
        let now = Utc::now();
        let none = || Holds {
            work: vec![],
            asks: vec![],
            mail: vec![],
            planned: vec![],
        };
        let mut lamp = rows()["items"][0].clone();
        lamp["captured_from"] = json!({"kind": "mail", "account": "a", "id": "t"});
        let other = &rows()["items"][1];
        assert!(!none().hold(&lamp, now));
        let holds = |why: &str, h: Holds| {
            assert!(h.hold(&lamp, now), "{why}");
            assert!(!h.hold(other, now), "{why}: another task's");
        };
        holds(
            "a plan not agreed yet",
            Holds {
                planned: vec!["task-lamp".into()],
                ..none()
            },
        );
        // An owed reply holds by its link, and by the thread when the link
        // is damaged.
        for link in [json!({"task": "task-lamp"}), json!({})] {
            let record: Record = serde_json::from_value(json!({
                "account": "a", "thread_id": "t", "state": "reply_owed", "reply_owed": link
            }))
            .unwrap();
            holds(
                "a reply owed",
                Holds {
                    mail: vec![record],
                    ..none()
                },
            );
        }
        let day = |n: i64| (now - Duration::days(n)).format("%Y-%m-%d").to_string();
        for key in ["due_at", "defer_until"] {
            let on = |v: Value| {
                let mut row = other.clone();
                row[key] = v;
                none().hold(&row, now)
            };
            assert!(on(json!(day(0))), "{key} arrived today");
            assert!(on(json!(day(59))));
            assert!(on(json!("soon")), "unreadable");
            assert!(!on(json!(day(61))));
        }
    }

    #[tokio::test]
    async fn a_question_for_the_owner_holds_its_task() {
        let g = Graph::new("someday-asked");
        let store = QuestionStore::open(QuestionStore::default_root().unwrap()).unwrap();
        store
            .park(
                "Which shade?",
                vec![],
                "s-lamp",
                Some("task-lamp".into()),
                None,
                Default::default(),
                None,
            )
            .unwrap();
        assert_eq!(go(false).await.unwrap(), 2);
        assert!(!g.parked().contains("task-lamp"));
    }
}
