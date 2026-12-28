//! The board belongs to the graph. The ask projection lives in core.
use crate::GlobalOpts;
use anyhow::{Context, Result};
use chrono::{DateTime, Duration, Utc};
use mecha_core::{
    asks::{self, Board, Listing, Source},
    feature,
    trigger::RunRecord,
    week::{self, Runs, Summary},
};
use serde_json::Value;

#[derive(clap::Args, Debug)]
pub struct Args {
    /// Print the ordered records and any gaps.
    #[arg(long)]
    pub json: bool,
}

const READ_LIMIT: std::time::Duration = std::time::Duration::from_secs(15);

async fn board() -> Result<Option<Value>> {
    if mecha_core::config::Config::load_global()
        .is_ok_and(|cfg| !feature::switched_on(&cfg, feature::Feature::Tasks))
    {
        return Ok(None);
    }
    let read = async {
        let opts = GlobalOpts {
            // Never the caller's directory: the scheduler's is the owner's
            // home, which setup refuses as a workspace.
            workspace: Some(mecha_core::work::ensure("web")?),
            global_config_only: true,
            ..Default::default()
        };
        tokio::time::timeout(READ_LIMIT, super::tasks::read_board(&opts))
            .await
            .context("no answer in time")?
    };
    // The list and the summary say only that the board was not read.
    read.await
        .map(Some)
        .inspect_err(|e| eprintln!("mecha: could not read the task board: {e:#}"))
}

fn view(board: &Result<Option<Value>>) -> Board<'_> {
    match board {
        Ok(Some(b)) => Board::Read(b),
        Ok(None) => Board::Off,
        Err(_) => Board::Unread,
    }
}

async fn summary(board: Board<'_>, runs: &Runs, now: DateTime<Utc>) -> Option<Summary> {
    let log = if matches!(board, Board::Off) {
        None
    } else {
        // A stalled graph must not hold the briefing or the trigger lock.
        let mut cmd = tokio::process::Command::new(super::review::graph_bin());
        cmd.args(["task-log", "--json"]).kill_on_drop(true);
        let read = async {
            let out = tokio::time::timeout(READ_LIMIT, cmd.output())
                .await
                .context("no answer in time")??;
            anyhow::ensure!(out.status.success(), "exited with {}", out.status);
            anyhow::Ok(serde_json::from_slice(&out.stdout)?)
        };
        // The summary says only that the log was not read.
        read.await
            .inspect_err(|e| {
                let bin = super::review::graph_bin();
                eprintln!("mecha: could not read the task log with `{bin}`: {e:#}. MECHA_GRAPH_BIN names another.");
            })
            .ok()
    };
    week::summary(board, log.as_ref(), runs, now - Duration::days(7), now)
}

pub(super) async fn week() -> Result<Option<String>> {
    let now = Utc::now();
    let runs = tokio::task::spawn_blocking(move || Runs::read(now, None)).await?;
    Ok(
        summary(view(&board().await), &runs.unwrap_or_default(), now)
            .await
            .map(|s| s.text),
    )
}

/// The list and the week use the same board snapshot, including closed rows.
pub(super) async fn read(
    current: Option<(&RunRecord, &str)>,
    now: DateTime<Utc>,
) -> Result<(Listing, Option<Summary>)> {
    let current = current.map(|(row, key)| (row.clone(), key.to_owned()));
    let (list, runs) = tokio::task::spawn_blocking(move || {
        let list = Listing::read(asks::outbox_root(), current.as_ref().map(|(row, _)| row));
        let runs = current.and_then(|(row, week)| Runs::read(now, Some((&row.trigger, &week))));
        (list, runs)
    })
    .await?;
    if !list.needs_board() && runs.is_none() {
        return Ok((list.ordered(Board::Unread), None));
    }
    let board = board().await;
    let text = match runs {
        Some(runs) => summary(view(&board), &runs, now).await,
        None => None,
    };
    Ok((list.ordered(view(&board)), text))
}

pub async fn run(args: Args) -> Result<()> {
    let (list, _) = read(None, Utc::now()).await?;
    if args.json {
        println!("{}", serde_json::to_string_pretty(&list)?);
        return Ok(());
    }
    for gap in &list.gaps {
        println!("Could not read {gap} in full.");
    }
    if list.items.is_empty() && list.gaps.is_empty() {
        println!("Nothing waits for you.");
    }
    for a in list.items {
        let command = match a.source {
            Source::Question => "questions",
            Source::Draft => "outbox",
            Source::Job => "proposed-jobs",
            Source::FollowUp => "followups",
            Source::Browse => "browses",
        };
        let since = a.since.map_or_else(|| "unknown".into(), |t| t.to_rfc3339());
        let warning = if a.tainted {
            " · may quote outside content"
        } else {
            ""
        };
        println!(
            "{} · {} · since {since}{warning} · mecha {command} show {}",
            a.kind.word(),
            a.waiting
                .as_deref()
                .or(a.handle.as_deref())
                .unwrap_or(a.label())
                .escape_debug(),
            a.id.escape_debug()
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testenv::HomeGuard;
    use mecha_core::asks::{Action, Kind};
    use serde_json::json;
    use std::fs;

    #[test]
    fn unreadable_siblings_leave_the_other_stores_and_rows_visible() {
        let home = HomeGuard::new("asks-gaps");
        let list = || Listing::read(Ok(home.dir.join("outbox")), None).ordered(Board::Unread);
        assert!(list().items.is_empty() && list().gaps.is_empty());
        assert!(!home.dir.join("outbox").exists());
        fs::write(home.dir.join("outbox"), "not a directory").unwrap();
        let q = home.dir.join("questions");
        fs::create_dir(&q).unwrap();
        fs::write(q.join("torn.json"), "{").unwrap();
        fs::write(
            q.join("sky.json"),
            json!({"id":"sky","session_id":"fog","status":"open",
            "question":"Private question","asked_at":"2032-04-01T00:00:00Z"})
            .to_string(),
        )
        .unwrap();
        let result = list();
        assert!(result.gaps.contains("questions") && result.gaps.contains("drafts"));
        assert_eq!(result.items.len(), 1);
        assert!(result.items[0].tainted);
        assert_eq!(result.items[0].kind, Kind::Tell);
    }

    #[test]
    fn drafts_are_joined_to_the_run_even_before_it_is_written() {
        use mecha_core::{
            closure::Actor,
            outbox::{OutboxKind, OutboxStore, Provenance},
            trigger::TriggerStore,
        };
        let home = HomeGuard::new("ask-outbox");
        let outbox = OutboxStore::open(home.dir.join("outbox")).unwrap();
        let mut run = RunRecord::started("lamps", None, false);
        run.session_id = Some("fog".into());
        let stage = |id: &str| {
            outbox
                .stage(
                    "post",
                    OutboxKind::Message,
                    json!({"body":"Private message"}),
                    Default::default(),
                    Provenance {
                        session_id: Some(id.into()),
                        ..Default::default()
                    },
                )
                .unwrap()
        };
        let staged = stage("fog");
        stage("sky");
        outbox.stage_by_owner("post", json!({})).unwrap();
        let list = |current: Option<&RunRecord>| {
            Listing::read(Ok(outbox.root().to_owned()), current).ordered(Board::Unread)
        };
        assert!(list(None).items.is_empty());
        let open = list(Some(&run));
        assert!(open.gaps.is_empty());
        assert_eq!(open.items.len(), 1);
        assert_eq!(open.items[0].id, staged.id);
        assert_eq!(open.items[0].label(), "lamps");
        run.finished_at = Some(chrono::Utc::now());
        TriggerStore::open(TriggerStore::default_root().unwrap())
            .unwrap()
            .append_run(&run)
            .unwrap();
        assert_eq!(list(None).items.len(), 1);
        outbox
            .resolve(&staged.id, "rejected", None, Actor::Owner)
            .unwrap();
        assert!(list(None).items.is_empty());
    }

    #[test]
    fn only_closed_questions_with_two_times_enter_the_count() {
        use mecha_core::questions::QuestionStore;
        let home = HomeGuard::new("ask-intervals");
        let store = QuestionStore::open(home.dir.join("questions")).unwrap();
        for status in ["dismissed", "answered", "withdrawn", "open"] {
            let mut row = json!({"id":status, "session_id":"sky", "status":status,
                "question":"Private question", "asked_at":"2032-03-01T00:00:00Z"});
            if matches!(status, "answered" | "dismissed") {
                row[format!("{status}_at")] = json!("2032-03-05T00:00:00Z");
            }
            store.put(&serde_json::from_value(row).unwrap()).unwrap();
        }
        let count = asks::closed_over_three_days();
        assert_eq!(count.over_three_days, 2);
        assert!(count.gaps.contains("decision times"));
    }

    #[test]
    fn pending_proposals_only_and_closed_durations_use_the_actual_decision() {
        let home = HomeGuard::new("asks-history");
        for (dir, extra) in [
            (
                "browse-proposals",
                json!({"task":"Proposed words","call_id":"b"}),
            ),
            (
                "followups",
                json!({"what":"Proposed words","due_at":"2032-04-02T00:00:00Z"}),
            ),
            (
                "job-proposals",
                json!({"name":"fog","description":"Proposed words","prompt":"Private instructions","schedule":"0 7 * * *","timezone":"UTC"}),
            ),
        ] {
            let root = home.dir.join(dir);
            fs::create_dir(&root).unwrap();
            for (id, end) in [
                ("pending", None),
                ("exact", Some("2032-04-04T00:00:00Z")),
                ("long", Some("2032-04-04T00:00:01Z")),
            ] {
                let mut row = json!({"id":id,"session_id":"mist","proposed_at":"2032-04-01T00:00:00Z",
                    "status": if end.is_none() { "proposed" } else { "rejected" }, "decided_at":end});
                row.as_object_mut()
                    .unwrap()
                    .extend(extra.as_object().unwrap().clone());
                fs::write(root.join(format!("{id}.json")), row.to_string()).unwrap();
            }
        }
        let list = Listing::read(asks::outbox_root(), None).ordered(Board::Read(
            &json!({"items":[{"id":"crates","name":"Stack boxes","session":"mist"}]}),
        ));
        assert!(list.gaps.is_empty(), "{:?}", list.gaps);
        assert_eq!(list.items.len(), 3);
        for a in &list.items {
            assert_eq!((a.kind, a.action), (Kind::Approve, Action::ReviewProposal));
            assert!(a.tainted && a.task.as_deref() == Some("crates"));
        }
        let text = serde_json::to_string(&list).unwrap();
        assert!(!text.contains("Proposed words") && !text.contains("Private instructions"));
        let count = asks::closed_over_three_days();
        assert!(count.gaps.is_empty());
        assert_eq!(count.over_three_days, 3);
    }
}
