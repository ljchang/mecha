//! W28. Only the owner delivery and the terminal read this projection.
use crate::{
    asks::{briefing_name, Board},
    closure::{is_closed_status, is_known_status},
    conclusion::{Conclusion, Turn},
    notification::StartedBy,
    session::Session,
    trigger::TriggerStore,
    workflow::{
        Workflow, WorkflowStore, FOLLOW_UP_ANSWERED, FOLLOW_UP_ASKED, FOLLOW_UP_FAILED,
        FOLLOW_UP_WOKEN,
    },
};
use chrono::{DateTime, Duration, NaiveDate, Utc};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    path::Path,
};

type Time = DateTime<Utc>;

struct Run {
    task: Option<String>,
    by: StartedBy,
    at: Time,
    end: Conclusion,
}

#[derive(Default)]
pub struct Runs {
    rows: Vec<Run>,
    /// By task, the session and end of a finished run from before the
    /// window. Its transcript is opened only if the task is still open.
    old: HashMap<String, (String, Time)>,
    /// This week's section already went out once without the board or its
    /// log. The next one is the last, whatever it can read.
    again: bool,
    gaps: BTreeSet<&'static str>,
}

/// How the turn between these two events ended, if its record says.
fn ended(id: &str, start: Time, end: Time) -> Option<Conclusion> {
    let dir = Session::default_dir().ok()?;
    Path::new(id).file_name().filter(|n| *n == id)?;
    let turn = Turn::read(&dir.join(format!("{id}.jsonl")), Some((start, end))).ok()?;
    turn.stats.as_ref()?;
    Some(turn.ending(false, false).conclusion)
}

/// The mark a delivery leaves in `RunRecord::week_of`. One sent without the
/// board or its log is tried once more, and only once: a graph that never
/// answers would otherwise repeat the section in every briefing.
pub fn receipt(week: &str, whole: bool) -> String {
    if whole {
        week.to_owned()
    } else {
        format!("{week} partial")
    }
}

impl Runs {
    /// Scan once for both the receipt and the week's runs. The bell omits
    /// most manager attempts, including failures.
    pub fn read(now: Time, receipt: Option<(&str, &str)>) -> Option<Self> {
        let mut runs = Self::default();
        let mut sent = false;
        let since = now - Duration::days(7);
        let scan = TriggerStore::default_root().and_then(|root| {
            if !root.try_exists()? {
                return Ok(0);
            }
            let store = TriggerStore::existing_at(&root)
                .ok_or_else(|| anyhow::anyhow!("missing schedule store"))?;
            store.scan_runs_rev(|r| {
                if let Some((name, week)) = receipt {
                    if r.trigger == name && r.notify_error.is_none() {
                        if r.week_of.as_deref() == Some(week) {
                            sent = true;
                            return false;
                        }
                        runs.again |= r.week_of == Some(self::receipt(week, false));
                    }
                }
                if !r.manual && r.slot.is_some() && r.status.ran() && r.started_at >= since {
                    runs.rows.push(Run {
                        task: None,
                        at: r.started_at,
                        by: StartedBy::Schedule,
                        end: r.conclusion(),
                    });
                }
                true
            })
        });
        if sent {
            return None;
        }
        if !matches!(scan, Ok(0)) {
            runs.gaps.insert("schedule log");
        }
        let (work, unread) = WorkflowStore::default_store()
            .and_then(|s| s.readable())
            .unwrap_or_else(|e| (vec![], vec![e]));
        if !unread.is_empty() {
            runs.gaps.insert("work log");
        }
        for w in work {
            runs.workflow(&w, since);
        }
        Some(runs)
    }

    // Only the latest task start has a known starter. Bound the outcome by
    // its own events, as Activity does. Later chat turns belong to the owner.
    fn workflow(&mut self, w: &Workflow, since: Time) {
        let Some(i) = w
            .events
            .iter()
            .rposition(|e| matches!(e.kind.as_str(), "started" | FOLLOW_UP_WOKEN))
        else {
            return;
        };
        let start = &w.events[i];
        let wake = start.kind == FOLLOW_UP_WOKEN;
        let by = if wake {
            StartedBy::FollowUp
        } else {
            w.started_by
        };
        if !matches!(by, StartedBy::Manager | StartedBy::FollowUp) || (wake && start.at < since) {
            return;
        }
        let Some(end) = w.events[i + 1..].iter().find(|e| {
            if wake {
                matches!(
                    e.kind.as_str(),
                    FOLLOW_UP_ASKED | FOLLOW_UP_ANSWERED | FOLLOW_UP_FAILED
                )
            } else {
                matches!(e.kind.as_str(), "failed" | "run_finished")
            }
        }) else {
            return;
        };
        let conclusion = match end.kind.as_str() {
            "failed" | FOLLOW_UP_FAILED => Conclusion::Failed,
            FOLLOW_UP_ASKED => Conclusion::NeedsYou,
            _ => {
                let id = if start.detail.is_empty() {
                    w.session_id.as_deref().unwrap_or_default()
                } else {
                    &start.detail
                };
                // Runs before `detail` named no session. Not recorded is
                // what the count says, and there is no file to miss.
                if id.is_empty() {
                    Conclusion::Unknown
                } else if start.at < since {
                    if let Some(task) = &w.task_id {
                        self.old.insert(task.clone(), (id.to_owned(), end.at));
                    }
                    Conclusion::Unknown
                } else {
                    ended(id, start.at, end.at).unwrap_or_else(|| {
                        self.gaps.insert("run record");
                        Conclusion::Unknown
                    })
                }
            }
        };
        self.rows.push(Run {
            task: w.task_id.clone(),
            by,
            at: start.at,
            end: conclusion,
        });
    }
}

impl Runs {
    fn failed(&self, task: &str, run: &Run) -> bool {
        run.end == Conclusion::Failed
            || self
                .old
                .get(task)
                .is_some_and(|(id, end)| ended(id, run.at, *end) == Some(Conclusion::Failed))
    }
}

/// Graph timestamps are UTC. Older board rows can also carry RFC 3339.
pub fn graph_time(at: &str) -> Option<Time> {
    at.parse().ok().or_else(|| {
        chrono::NaiveDateTime::parse_from_str(at, "%Y-%m-%d %H:%M:%S%.f")
            .ok()
            .map(|dt| dt.and_utc())
    })
}

pub fn applied(e: &Value) -> bool {
    e["actor"] == "harness" && e["to"] == "applied"
}

pub fn corrected(e: &Value, previous: Option<&Value>) -> bool {
    e["actor"] == "owner"
        && matches!(e["to"].as_str(), Some("changed" | "cleared"))
        && previous.is_some_and(applied)
}

#[derive(Default)]
struct Activity<'a> {
    status: HashMap<&'a str, (&'a str, &'a str, Time)>,
    parked: BTreeSet<&'a str>,
    labels: usize,
    corrections: usize,
}

/// The whole log is oldest first. A correction can replace a label from
/// before this window. A damaged line could change who applied a label
/// or when a wait began, so do not infer either across a gap.
fn activity(log: &Value, since: Time, now: Time) -> Option<Activity<'_>> {
    let mut a = Activity::default();
    let mut projects = HashMap::new();
    for e in log.as_array()? {
        let id = e["task_id"].as_str()?;
        let to = e["to"].as_str()?;
        let at = graph_time(e["at"].as_str()?)?;
        if at > now {
            continue;
        }
        match e["kind"].as_str()? {
            kind @ ("status" | "created") => {
                a.status.insert(id, (kind, to, at));
            }
            "someday" if to == "parked" && e["actor"] == "harness" && at >= since => {
                a.parked.insert(id);
            }
            "project" => {
                let previous = projects.insert(id, e);
                if at >= since {
                    a.labels += usize::from(applied(e));
                    a.corrections += usize::from(corrected(e, previous));
                }
            }
            _ => {}
        }
    }
    Some(a)
}

pub struct Summary {
    pub text: String,
    /// The board and its log both answered, or this is the second try.
    /// Otherwise it is worth sending and the week is still owed. An answer cut short or partly unreadable
    /// still spends the week: it would be the same tomorrow, every day.
    pub whole: bool,
}

/// What finished in the window, what is stuck now and what mecha did.
pub fn summary(
    board: Board,
    log: Option<&Value>,
    runs: &Runs,
    since: Time,
    now: Time,
) -> Option<Summary> {
    let whole = match board {
        Board::Off => true,
        Board::Unread => false,
        Board::Read(_) => log.is_some(),
    } || runs.again;
    let mut gaps = runs.gaps.clone();
    let window = since..=now;
    let Activity {
        status,
        parked,
        labels,
        corrections,
    } = match board {
        Board::Off => Activity::default(),
        _ => log
            .and_then(|l| activity(l, since, now))
            .unwrap_or_else(|| {
                gaps.insert("task log");
                Activity::default()
            }),
    };

    let mut outcomes = BTreeMap::new();
    let mut latest = HashMap::new();
    for run in &runs.rows {
        if !matches!(
            run.by,
            StartedBy::Manager | StartedBy::Schedule | StartedBy::FollowUp
        ) || run.at > now
        {
            continue;
        }
        if let Some(task) = &run.task {
            let last = latest.entry(task.as_str()).or_insert(run);
            if run.at > last.at {
                *last = run;
            }
        }
        if window.contains(&run.at) {
            *outcomes.entry(run.end.as_str()).or_insert(0usize) += 1;
        }
    }

    let mut finished = Vec::new();
    let mut stuck = Vec::new();
    let board = match board {
        Board::Off => None,
        Board::Unread => {
            gaps.insert("task board");
            None
        }
        Board::Read(b) => {
            if !b["items"].is_array() {
                gaps.insert("task board");
            } else if b["truncated"] == true {
                gaps.insert("whole task board");
            }
            Some(b)
        }
    };
    let today = board.and_then(|b| b["today"].as_str()?.parse::<NaiveDate>().ok());
    for t in board
        .and_then(|b| b["items"].as_array())
        .into_iter()
        .flatten()
    {
        let (Some(id), Some(name), Some(state)) = (
            t["id"].as_str(),
            t["name"].as_str(),
            t["status"].as_str().filter(|s| is_known_status(s)),
        ) else {
            gaps.insert("task board");
            continue;
        };
        let last = status.get(id).copied();
        if is_closed_status(state) {
            if state == "done"
                && matches!(last, Some(("status", "done", at)) if window.contains(&at))
            {
                finished.push(name);
            }
            continue;
        }
        let due = t["due_at"]
            .as_str()
            .and_then(|s| s.parse::<NaiveDate>().ok());
        let reason = if t["overdue"] == true || due.zip(today).is_some_and(|(d, t)| d < t) {
            "overdue"
        } else if latest.get(id).is_some_and(|r| runs.failed(id, r)) {
            "last run failed"
        } else if state == "waiting"
            && matches!(last, Some((_, "waiting", at)) if now - at > Duration::days(7))
            // An answer can change who holds the task without changing
            // its status. A newer board edit makes the old wait uncertain.
            && (t["last_activity_at"].is_null() || t["last_activity_at"].as_str()
                .and_then(graph_time).is_some_and(|at| now - at > Duration::days(7)))
        {
            "waiting over a week"
        } else {
            continue;
        };
        stuck.push((name, reason));
    }

    let mut lines = Vec::new();
    if !stuck.is_empty() {
        lines.push(format!("Stuck ({})", stuck.len()));
        for (name, reason) in stuck.iter().take(5) {
            lines.push(format!("{} · {reason}", briefing_name(name)));
        }
        if stuck.len() > 5 {
            lines.push(format!("and {} more", stuck.len() - 5));
        }
    }
    let mut acts = Vec::new();
    if !outcomes.is_empty() {
        let n = outcomes.values().sum::<usize>();
        let ends = outcomes
            .iter()
            .map(|(word, n)| match *word {
                "unknown" => format!("{n} not recorded"),
                word => format!("{n} {word}"),
            })
            .collect::<Vec<_>>()
            .join(", ");
        lines.push(format!(
            "mecha did · {n} run{} ({ends})",
            if n == 1 { "" } else { "s" }
        ));
    }
    if !parked.is_empty() {
        acts.push(format!("{} moved to Someday", parked.len()));
    }
    if labels > 0 {
        acts.push(format!(
            "{labels} label{} applied",
            if labels == 1 { "" } else { "s" }
        ));
    }
    if corrections > 0 {
        acts.push(format!(
            "{corrections} label{} corrected by you",
            if corrections == 1 { "" } else { "s" }
        ));
    }
    if !acts.is_empty() {
        let heading = if outcomes.is_empty() {
            "mecha did · "
        } else {
            ""
        };
        lines.push(format!("{heading}{}", acts.join(" · ")));
    }
    for gap in gaps {
        lines.push(format!(
            "The {gap} could not be read, so this may be incomplete."
        ));
    }
    if !finished.is_empty() {
        let limit = 9usize.saturating_sub(lines.len()).clamp(1, 5);
        let more = finished.len().saturating_sub(limit);
        lines.splice(
            0..0,
            std::iter::once(format!("Finished ({})", finished.len()))
                .chain(finished.iter().take(limit).map(|n| briefing_name(n)))
                .chain((more > 0).then(|| format!("and {more} more"))),
        );
    }
    if lines.is_empty() {
        return None;
    }
    Some(Summary {
        text: format!("Past 7 days\n{}", lines.join("\n")),
        whole,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn at(day: i64) -> Time {
        "2032-03-01T12:00:00Z".parse::<Time>().unwrap() + Duration::days(day)
    }

    fn show(items: Value, log: Value, runs: Runs) -> Option<String> {
        summary(
            Board::Read(&json!({"items":items})),
            Some(&log),
            &runs,
            at(1),
            at(8),
        )
        .map(|s| s.text)
    }

    #[test]
    fn empty_is_silent_but_an_unreadable_log_is_said() {
        assert_eq!(show(json!([]), json!([]), Runs::default()), None);
        for bad in [Value::Null, json!([{"kind":"status"}])] {
            assert_eq!(
                show(json!([]), bad, Runs::default()).unwrap(),
                "Past 7 days\nThe task log could not be read, so this may be incomplete."
            );
        }
    }

    #[test]
    fn a_board_or_log_left_unread_leaves_the_week_owed() {
        let runs = || Runs {
            rows: vec![Run {
                task: None,
                by: StartedBy::Schedule,
                at: at(2),
                end: Conclusion::Done,
            }],
            gaps: BTreeSet::from(["run record"]),
            ..Default::default()
        };
        let (board, log) = (json!({"items":[]}), json!([]));
        let cut = json!({"items":[{"id":"a"}],"truncated":true});
        let torn = json!([{"kind":"status"}]);
        for (board, log, whole) in [
            (Board::Read(&board), Some(&log), true),
            (Board::Read(&board), None, false),
            (Board::Unread, Some(&log), false),
            (Board::Off, None, true),
            // These read the same tomorrow.
            (Board::Read(&cut), Some(&log), true),
            (Board::Read(&board), Some(&torn), true),
        ] {
            assert_eq!(
                summary(board, log, &runs(), at(1), at(8)).unwrap().whole,
                whole
            );
        }
    }

    #[test]
    fn only_moved_to_done_and_still_done_counts_once() {
        let text = show(
            json!([
                {"id":"a","name":"Blue\ncrate\u{202e}","status":"done"},
                {"id":"b","name":"Back","status":"next"},
                {"id":"c","name":"Gone","status":"dropped"},
                {"id":"d","name":"Old","status":"done"},
                {"id":"e","name":"Reopened since the log read","status":"inbox"}
            ]),
            json!([
                {"task_id":"a","kind":"status","at":at(1),"to":"done"},
                {"task_id":"a","kind":"status","at":at(2),"to":"next"},
                {"task_id":"a","kind":"status","at":"2032-03-04 12:00:00","to":"done"},
                {"task_id":"b","kind":"status","at":at(3),"to":"done"},
                {"task_id":"b","kind":"status","at":at(4),"to":"next"},
                {"task_id":"c","kind":"status","at":at(3),"to":"dropped"},
                {"task_id":"d","kind":"status","at":at(0),"to":"done"},
                {"task_id":"e","kind":"status","at":at(3),"to":"done"}
            ]),
            Runs::default(),
        )
        .unwrap();
        assert_eq!(text, "Past 7 days\nFinished (1)\nBlue crate");
    }

    #[test]
    fn a_later_success_or_fresh_hand_back_clears_the_old_trouble() {
        let run = |at, end| Run {
            task: Some("a".into()),
            by: StartedBy::Manager,
            at,
            end,
        };
        let runs = Runs {
            rows: vec![
                run(at(0), Conclusion::Done),
                run(at(-1), Conclusion::Failed),
            ],
            ..Default::default()
        };
        assert_eq!(
            show(
                json!([{"id":"a","name":"Boards","status":"waiting","last_activity_at":at(7)}]),
                json!([{"task_id":"a","kind":"status","to":"waiting","at":at(-1)}]),
                runs,
            ),
            None
        );
    }

    /// Through the real stores: a finished run says how it ended only in
    /// its transcript, between the workflow's own two events.
    #[test]
    fn a_finished_run_is_read_from_its_transcript_and_an_old_one_only_for_an_open_task() {
        use crate::{agent::StopCause, session::RunStats};
        let home = crate::work::tests::HomeGuard::new();
        let work = WorkflowStore::default_store().unwrap();
        let sessions = Session::default_dir().unwrap();
        std::fs::create_dir_all(&sessions).unwrap();
        let ran = |task: &str, day: i64, stop: Option<StopCause>| {
            let run = work
                .start_task(task, "Kites", task, home.dir(), StartedBy::Manager, at(day))
                .unwrap();
            let end = at(day) + Duration::hours(1);
            work.finish_task(task, run.run_id(), false, vec![], vec![], end)
                .unwrap();
            // The owner's own turn afterwards is not how the run ended.
            let mut log = Vec::new();
            for (stop_cause, when) in [
                (stop, at(day) + Duration::minutes(30)),
                (Some(StopCause::MaxTurns), end + Duration::hours(1)),
            ] {
                let row = crate::session::Record::Outcome(RunStats {
                    stop_cause,
                    ended_at: Some(when),
                    ..RunStats::default()
                });
                log.extend(crate::session::encode_record_line(&row).unwrap());
            }
            if stop.is_some() {
                std::fs::write(sessions.join(format!("{task}.jsonl")), log).unwrap();
            }
        };
        ran("recent", 6, Some(StopCause::Completed));
        ran("empty", -9, Some(StopCause::NoOutput));
        ran("fine", -9, Some(StopCause::Completed));
        ran("pruned", -9, None);
        let runs = Runs::read(at(8), None).unwrap();
        let open = |id: &str| json!({"id":id,"name":id,"status":"next"});
        assert_eq!(
            show(
                json!([open("recent"), open("empty"), open("fine"), open("pruned")]),
                json!([]),
                runs,
            )
            .unwrap(),
            "Past 7 days\nStuck (1)\nempty · last run failed\nmecha did · 1 run (1 done)"
        );

        // A recent run whose transcript is gone is said, not guessed at.
        std::fs::remove_file(sessions.join("recent.jsonl")).unwrap();
        let runs = Runs::read(at(8), None).unwrap();
        assert_eq!(
            show(json!([]), json!([]), runs).unwrap(),
            "Past 7 days\nmecha did · 1 run (1 not recorded)\n\
            The run record could not be read, so this may be incomplete."
        );
    }

    #[test]
    fn six_stuck_use_five_short_lines_and_a_remainder() {
        let mut items = vec![
            json!({"id":"a","name":"Old wait","status":"waiting"}),
            json!({"id":"b","name":"Just a week","status":"waiting"}),
            json!({"id":"c","name":"Failed","status":"next"}),
        ];
        items.extend((0..4).map(|i| json!({"id":format!("d{i}"),"name":format!("Box {i}{}", "x".repeat(100)),"status":"next","overdue":true})));
        let runs = Runs {
            rows: vec![Run {
                task: Some("c".into()),
                by: StartedBy::Manager,
                at: at(0),
                end: Conclusion::Failed,
            }],
            ..Default::default()
        };
        let text = show(
            json!(items),
            json!([
                {"task_id":"a","kind":"created","to":"waiting","at":at(0)},
                {"task_id":"b","kind":"status","to":"waiting","at":at(1)}
            ]),
            runs,
        )
        .unwrap();
        assert!(
            text.contains("Stuck (6)\nOld wait · waiting over a week\nFailed · last run failed")
        );
        assert!(text.ends_with("and 1 more"));
        assert_eq!(text.matches("overdue").count(), 3);
        assert!(!text.contains("Box 3") && !text.contains(&"x".repeat(73)));
        assert_eq!(text.lines().count(), 8);
    }

    #[test]
    fn finished_names_left_out_are_counted_and_an_unrecorded_end_is_said() {
        let names: Vec<_> = (0..7).map(|i| format!("Kite {i}")).collect();
        let items: Vec<_> = names
            .iter()
            .map(|n| json!({"id":n,"name":n,"status":"done"}))
            .collect();
        let log: Vec<_> = names
            .iter()
            .map(|n| json!({"task_id":n,"kind":"status","at":at(2),"to":"done"}))
            .collect();
        let ended = |end| Run {
            task: None,
            by: StartedBy::FollowUp,
            at: at(2),
            end,
        };
        let runs = Runs {
            rows: vec![ended(Conclusion::Unknown), ended(Conclusion::NeedsYou)],
            ..Default::default()
        };
        let text = show(json!(items), json!(log), runs).unwrap();
        assert!(text.starts_with("Past 7 days\nFinished (7)\nKite 0\n"));
        assert!(text.contains("Kite 4\nand 2 more\n") && !text.contains("Kite 5"));
        assert!(text.ends_with("mecha did · 2 runs (1 needs you, 1 not recorded)"));
    }

    #[test]
    fn the_owner_is_only_credited_for_corrections() {
        let rows = [StartedBy::Manager, StartedBy::Owner, StartedBy::Unknown]
            .into_iter()
            .map(|by| Run {
                task: None,
                by,
                at: at(2),
                end: Conclusion::Done,
            })
            .collect();
        let text = show(
            json!([]),
            json!([
                {"task_id":"a","kind":"project","at":at(0),"actor":"harness","to":"applied"},
                {"task_id":"a","kind":"project","at":at(2),"actor":"owner","to":"changed"},
                {"task_id":"a","kind":"project","at":at(3),"actor":"owner","to":"cleared"},
                {"task_id":"b","kind":"project","at":at(2),"actor":"owner","to":"applied"},
                {"task_id":"c","kind":"project","at":at(2),"actor":"harness","to":"applied"},
                {"task_id":"c","kind":"someday","at":at(3),"actor":"owner","to":"parked"},
                {"task_id":"d","kind":"someday","at":at(3),"actor":"harness","to":"parked"}
            ]),
            Runs {
                rows,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(
            text,
            "Past 7 days\nmecha did · 1 run (1 done)\n\
            1 moved to Someday · 1 label applied · 1 label corrected by you"
        );
    }
}
