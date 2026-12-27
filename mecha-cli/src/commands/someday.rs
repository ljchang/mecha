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
use chrono::{DateTime, Duration, Utc};
use mecha_core::{
    asks::Ask, mail_triage::TriageStore, work_brief::Store as Briefs, workflow::Workflow,
};

const IDLE_DAYS: i64 = 60;

#[derive(serde::Deserialize)]
struct Idle {
    node_id: String,
    last_activity_at: String,
}

/// The run records that keep a task on the board: something unsettled, or
/// anything that happened inside the window. The graph's stamp does not
/// move when a run ends or a question is answered. `updated_at` is not
/// read, because a daily reminder moves it with nobody involved.
fn held_by_work(w: &Workflow, task: &str, now: DateTime<Utc>) -> bool {
    (w.id == task || w.task_id.as_deref() == Some(task))
        && w.closed_at.is_none()
        && (w.waiting()
            || w.runner_pid.is_some()
            || w.commitment.is_some()
            || !w.actions_resolved()
            || w.events
                .iter()
                .any(|e| e.at > now - Duration::days(IDLE_DAYS)))
}

fn asked_about(items: &[Ask], task: &str) -> bool {
    items.iter().any(|a| a.task.as_deref() == Some(task))
}

/// Move what is idle and unheld. Returns how many moved. With `dry_run`,
/// say which would, and change nothing.
pub(super) async fn sweep(dry_run: bool) -> Result<usize> {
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
    let home = mecha_core::work::mecha_home()?;
    let work = mecha_core::workflow::WorkflowStore::default_store()?.list()?;
    let briefs = Briefs::in_home(&home);
    let mail = match TriageStore::open_existing_default() {
        Some(store) => store.list()?,
        None => vec![],
    };
    let asks = super::asks::read(None).await?;
    anyhow::ensure!(
        asks.gaps.is_empty(),
        "Could not read everything waiting on you ({}), so no task was moved to Someday.",
        asks.gaps.iter().copied().collect::<Vec<_>>().join(", ")
    );
    let mut moved = 0;
    for Idle {
        node_id: id,
        last_activity_at,
    } in idle
    {
        if work.iter().any(|w| held_by_work(w, &id, now))
            || asked_about(&asks.items, &id)
            || mail
                .iter()
                .any(|r| r.needs_reply_check() && r.reply_task_id() == Some(&id))
            || briefs.for_task(&id)?.is_some_and(|b| !b.ended())
        {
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

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use mecha_core::workflow::WorkflowStore;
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

    fn work(id: &str, at: DateTime<Utc>) -> Workflow {
        let mut w = Workflow::new(id.into(), id.into(), std::env::temp_dir(), at);
        w.task_id = Some(id.into());
        w
    }

    #[tokio::test]
    async fn idle_tasks_move_as_the_harness_and_a_changed_one_holds_up_no_other() {
        let g = Graph::new("someday-moves");
        assert_eq!(sweep(true).await.unwrap(), 3);
        assert_eq!(g.parked(), "", "a preview changes nothing");
        std::fs::write(g.home.dir.join("edited"), "").unwrap();
        assert_eq!(sweep(false).await.unwrap(), 2);
        assert_eq!(
            g.parked(),
            "harness someday 2026-01-03 03:04:05 task-crate\n\
             harness someday 2026-01-04 03:04:05 task-gasket\n"
        );
    }

    #[tokio::test]
    async fn a_task_worked_on_recently_stays_and_an_unreadable_store_moves_nothing() {
        let g = Graph::new("someday-held");
        let store = WorkflowStore::default_store().unwrap();
        let mut w = work("task-lamp", Utc::now());
        w.record("run_finished", "", Utc::now());
        store.create(w).unwrap();
        assert_eq!(sweep(false).await.unwrap(), 2);
        assert!(!g.parked().contains("task-lamp"));
        let before = g.parked();
        std::fs::write(g.home.dir.join("workflows/task-x.json"), "{").unwrap();
        assert!(sweep(false).await.is_err());
        assert_eq!(g.parked(), before);
    }

    #[test]
    fn what_holds_a_task_is_unsettled_or_recent_work_of_its_own() {
        let now = Utc::now();
        let old = now - Duration::days(90);
        let mut w = work("task-lamp", old);
        w.record("run_finished", "", old);
        // A daily reminder is not somebody touching the task.
        w.updated_at = now;
        assert!(!held_by_work(&w, "task-lamp", now));
        let holds = |change: &dyn Fn(&mut Workflow)| {
            let mut w = w.clone();
            change(&mut w);
            assert!(held_by_work(&w, "task-lamp", now));
            assert!(!held_by_work(&w, "task-crate", now), "another task's work");
            w.closed_at = Some(now);
            assert!(!held_by_work(&w, "task-lamp", now), "closed work");
        };
        holds(&|w| w.runner_pid = Some(7));
        holds(&|w| {
            w.observed.insert("question:q".into(), "open".into());
        });
        holds(&|w| w.record("run_finished", "", now - Duration::days(59)));
    }
}
