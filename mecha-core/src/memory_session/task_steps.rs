//! Stable board identity for the Task, actual run identity for each plan write.
use super::{authority, SessionMemory};
use crate::memory::{Memory, RevisionRef, TaskDraft, TaskOperationId, TaskRef, TaskSession};
use crate::workflow::StepsLink;
use anyhow::{ensure, Result};

pub(super) mod audit;
mod reader;
pub use reader::{read_task_steps, StepReadError, StoredSteps};
#[cfg(test)]
mod run_tests;
pub(super) mod writer;
pub(crate) use writer::{board_request, StepRoutes, StepSink};
pub use writer::{StepFailure, StepReport, StepRestart, TaskSteps};

const PREFIX: &str = "board-task-";
const LIMIT: usize = 128;

// WorkflowStore::path and task::native_id share this alphabet. Neither a
// native session nor a workflow run can consume the turn separator.
fn valid_part(id: &str) -> bool {
    !id.is_empty()
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

// A numeric second component cannot be confused with generation one's
// literal "task", even if the board id itself ends in a generation number.
pub(crate) fn steps_key(task_id: &str, generation: u64) -> Result<String> {
    ensure!(
        task_id.len() <= LIMIT - PREFIX.len() && valid_part(task_id),
        "invalid board task id"
    );
    let key = match generation {
        0 => anyhow::bail!("invalid steps generation"),
        1 => format!("{PREFIX}{task_id}"),
        n => format!("board-{n}-{task_id}"),
    };
    ensure!(key.len() <= LIMIT, "steps key too long");
    Ok(key)
}

pub(crate) fn parse_steps_key(key: &str) -> Option<&str> {
    let (part, id) = key.strip_prefix("board-")?.split_once('-')?;
    let generation = if part == "task" {
        1
    } else {
        part.parse().ok()?
    };
    (steps_key(id, generation).ok()? == key).then_some(id)
}

pub(crate) fn writer_turn(session_id: &str, run_id: &str) -> Result<String> {
    ensure!(
        session_id.len() + run_id.len() < LIMIT && valid_part(session_id) && valid_part(run_id),
        "invalid board plan writer"
    );
    Ok(format!("{session_id}:{run_id}"))
}

pub(crate) fn parse_writer_turn(turn: &str) -> Option<(&str, &str)> {
    let (session, run) = turn.split_once(':')?;
    (turn.len() <= LIMIT && valid_part(session) && valid_part(run)).then_some((session, run))
}

pub(crate) fn attachment_digest(task_id: &str, session_id: &str) -> String {
    authority::digest(format!("board-task-steps-v1\0{task_id}\0{session_id}").as_bytes())
}

// A board digest is only a format marker. Authenticate the original
// receipt before allowing the board's richer check feedback on restore.
pub(super) fn board_receipt(
    db: &Memory,
    session: &TaskSession,
    task: &TaskRef,
    id: &str,
    head: &crate::memory::plan::PlanView,
) -> Result<bool> {
    let turn = &head.value.request.occurrence.turn_id;
    let Some((native, _)) = parse_writer_turn(turn) else {
        return Ok(false);
    };
    let entries = db.plan_turn_entries(session, task, &attachment_digest(id, native), turn)?;
    Ok(entries.contains(head))
}

#[derive(Debug, thiserror::Error)]
#[error("the linked task was forgotten")]
struct ForgottenLink;

fn store_busy(error: &anyhow::Error) -> bool {
    error
        .downcast_ref::<rusqlite::Error>()
        .is_some_and(crate::memory::sqlite_contention)
}

fn steps_target(
    request: &super::SessionMemoryRequest,
    db: &Memory,
    key: &str,
) -> Result<(TaskSession, TaskOperationId)> {
    let session = db.task_session(&request.account, key, request.access())?;
    Ok((session, TaskOperationId::new(key)?))
}

/// The exact draft and operation id are part of the retry contract. A task
/// rename or a different run must reproduce the original create receipt.
fn steps_task(
    memory: &SessionMemory,
    db: &mut Memory,
    key: &str,
    link: Option<&StepsLink>,
) -> Result<(TaskSession, TaskRef)> {
    ensure!(
        db.session_schema_version()? >= 10,
        "planning is not enabled in the store"
    );
    let task_id = parse_steps_key(key).ok_or(StepFailure::Generation)?;
    let (session, operation) = steps_target(&memory.request, db, key)?;
    // Authorize a cached reference under the derived key before attempting
    // creation. A stale or edited link must never allocate a different Task.
    let expected = link.map(|l| TaskRef {
        reference: RevisionRef {
            object: l.object.clone(),
            revision: l.revision.clone(),
        },
    });
    if let Some(expected) = &expected {
        if let Err(error) = db.task_read(&session, expected) {
            if store_busy(&error) {
                return Err(error);
            }
            if db.task_operation_forgotten(&session, &operation)? {
                anyhow::bail!(ForgottenLink);
            }
            anyhow::bail!(StepFailure::Generation);
        }
    }
    let receipt = db.task_create(
        &session,
        &operation,
        TaskDraft {
            title: task_id.into(),
            intent: "Keep the steps for this board task.".into(),
        },
    )?;
    ensure!(
        expected.is_none_or(|r| r == receipt.task),
        StepFailure::Generation
    );
    Ok((session, receipt.task))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::plan::{
        PlanCommitRequest, PlanOccurrence, PlanSnapshot, PlanTurnPermit, StoredPlanFeedback,
        VerifiedPlanAudit,
    };
    use crate::testdir::TestDir;

    #[test]
    fn board_ids_round_trip_without_aliases() -> Result<()> {
        let task = "a".repeat(117);
        let key = steps_key(&task, 1)?;
        assert_eq!(key.len(), 128);
        assert_eq!(parse_steps_key(&key), Some(task.as_str()));
        assert_eq!(steps_key("task-Lamps_1", 1)?, "board-task-task-Lamps_1");
        assert_eq!(steps_key("task-Lamps_1", 2)?, "board-2-task-Lamps_1");
        assert_eq!(parse_steps_key(&steps_key(&task, 2)?), Some(task.as_str()));
        assert_eq!(steps_key(&task, 9999)?.len(), LIMIT);
        assert!(steps_key(&task, 10000).is_err());
        assert_eq!(
            parse_steps_key(&steps_key("lamps", u64::MAX)?),
            Some("lamps")
        );
        for bad in [
            "task-lamps",
            "board-0-id",
            "board-1-id",
            "board-02-id",
            "board-+2-id",
            "board-2-",
            "board-2-a:b",
            "board-18446744073709551616-id",
        ] {
            assert_eq!(parse_steps_key(bad), None);
        }
        for bad in ["", "a:b", "a/b", "a b", "灯", &"a".repeat(118)] {
            assert!(steps_key(bad, 1).is_err());
            assert_eq!(parse_steps_key(&format!("board-task-{bad}")), None);
        }
        let run = uuid::Uuid::new_v4().to_string();
        for session in [crate::session::Session::new_id(), "T".repeat(91)] {
            let turn = writer_turn(&session, &run)?;
            assert_eq!(turn, format!("{session}:{run}"));
            assert_eq!(
                parse_writer_turn(&turn),
                Some((session.as_str(), run.as_str()))
            );
        }
        assert!(writer_turn(&"a".repeat(92), &run).is_err());
        assert_eq!(
            parse_writer_turn(&format!("{}:{run}", "a".repeat(92))),
            None
        );
        for bad in ["", "a:b", "a/b", "a b", "灯"] {
            assert!(writer_turn(bad, "a").is_err());
            assert!(writer_turn("a", bad).is_err());
            assert_eq!(parse_writer_turn(&format!("{bad}:a")), None);
            assert_eq!(parse_writer_turn(&format!("a:{bad}")), None);
        }
        assert_eq!(parse_writer_turn("lamps"), None);
        assert_eq!(
            attachment_digest("task-lamps", "session_a"),
            "9c31ae0ba469dadc5c457be0f31bfcc7cb99c3fbc80e33c5b5be610903484cd7"
        );
        assert_ne!(attachment_digest("ab", "c"), attachment_digest("a", "bc"));
        Ok(())
    }

    pub(super) fn fixture() -> Result<(TestDir, SessionMemory)> {
        let home = TestDir::new("board-steps");
        let request = crate::memory_home::initialize(&home.canonicalize()?)?;
        let workspace = home.join("lamps");
        crate::create_private_dir(&workspace)?;
        Ok((home, SessionMemory::open(&request, &workspace)?))
    }

    #[test]
    fn old_stores_refuse_steps_before_creating_any_task() -> Result<()> {
        let (_home, memory) = fixture()?;
        let account = &memory.request.account;
        let mut db = memory.memory()?;
        let before = db.snapshot()?.sequence;
        for version in [8, 9] {
            if version == 9 {
                db.enable_session_tasks()?;
            }
            assert_eq!(
                steps_task(&memory, &mut db, &steps_key("task-lamps", 1)?, None)
                    .err()
                    .unwrap()
                    .to_string(),
                "planning is not enabled in the store"
            );
            assert_eq!(db.session_schema_version()?, version);
            assert_eq!(db.snapshot()?.sequence, before);
        }
        let session = db.task_session(account, "lamps", memory.access())?;
        let task = db
            .task_create(
                &session,
                &TaskOperationId::new("lamps")?,
                TaskDraft {
                    title: "Lamps".into(),
                    intent: "Count the lamps.".into(),
                },
            )?
            .task;
        assert_eq!(
            db.plan_writers(&session, &task).unwrap_err().to_string(),
            "planning is not enabled in the store"
        );
        Ok(())
    }

    #[test]
    fn two_native_sessions_share_only_their_board_tasks_steps() -> Result<()> {
        let (_home, memory) = fixture()?;
        memory.enable_planning()?;
        let account = &memory.request.account;
        let id = "task-lamps";
        let mut db = memory.memory()?;
        let key = steps_key(id, 1)?;
        let (session, task) = steps_task(&memory, &mut db, &key, None)?;
        let value = db.task_read(&session, &task)?.value;
        assert_eq!(value.title, id);
        assert_eq!(value.intent, "Keep the steps for this board task.");
        assert!(db.plan_writers(&session, &task)?.is_empty());
        let mut writers = Vec::new();
        let mut head = None;
        // Reverse lexical order. Two occurrences per turn must yield one writer.
        for native in ["session_z", "session_a"] {
            let foreign = db.task_session(account, native, memory.access())?;
            assert!(db.task_read(&foreign, &task).is_err());
            let turn = writer_turn(native, &uuid::Uuid::new_v4().to_string())?;
            let digest = attachment_digest(id, native);
            let permit = PlanTurnPermit::from_host(&session, &task, &digest, &turn)?;
            let mut entries = Vec::new();
            for ordinal in 0..2 {
                let (_, derived) = steps_task(&memory, &mut db, &key, None)?;
                assert_eq!(derived, task);
                let request = PlanCommitRequest {
                    occurrence: PlanOccurrence {
                        turn_id: turn.clone(),
                        ordinal,
                    },
                    snapshot: PlanSnapshot {
                        items: vec![],
                        serves: None,
                        declarations: Default::default(),
                    },
                    goal_decision_digest: "a".repeat(64),
                    goal_version_digest: "b".repeat(64),
                    goal_version: 1,
                    provider_call_id: format!("lamps-{ordinal}"),
                    input_json: "{}".into(),
                    result_text: String::new(),
                    feedback: StoredPlanFeedback::from_host_text("{}".into())?,
                };
                let entry = db
                    .plan_commit(&session, &permit, &derived, head.as_ref(), request)?
                    .view;
                head = Some(entry.reference.clone());
                entries.push(entry);
            }
            writers.push(turn.clone());
            assert_eq!(db.plan_writers(&session, &task)?, writers);
            assert!(db.plan_writers(&foreign, &task).is_err());
            let proof =
                VerifiedPlanAudit::from_host_verified(&session, &task, &digest, &turn, entries)?;
            db.plan_reconcile_audit(&session, &task, &proof)?;
        }
        let (crates, other) = steps_task(&memory, &mut db, &steps_key("task-crates", 1)?, None)?;
        assert_ne!(task.reference.object, other.reference.object);
        assert!(db.task_read(&crates, &task).is_err());
        assert!(db.plan_writers(&crates, &task).is_err());
        assert!(db.plan_writers(&crates, &other)?.is_empty());
        assert_eq!(db.plan_writers(&session, &task)?, writers);
        Ok(())
    }
}
