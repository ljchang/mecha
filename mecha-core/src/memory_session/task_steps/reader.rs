//! Read only the generation named by the workflow. The create receipt,
//! authorized under the derived key, identifies the Task behind the link.
use super::{
    authority, parse_writer_turn, steps_key, steps_target, store_busy, writer::steps_link,
};
use crate::{
    memory::{plan::PlanView, Memory},
    memory_home,
    memory_session::SessionMemoryRequest,
    session::{Session, StepTaint},
    tool::todo::{memory::stored_plan, TodoItem},
    workflow::StepsLink,
    workflow::WorkflowStore,
};
use std::{collections::BTreeSet, path::Path};

#[derive(Debug)]
pub struct StoredSteps {
    pub generation: u64,
    pub revision: String,
    /// The Task link stays fixed across writes to the same list.
    pub plan_revision: String,
    pub items: Vec<TodoItem>,
    pub taint: StepTaint,
    pub writers: BTreeSet<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, thiserror::Error)]
pub enum StepReadError {
    #[error("the store is unavailable")]
    Unavailable,
    #[error("the store is busy")]
    StoreBusy,
    #[error("planning is not enabled in the store")]
    Disabled,
    #[error("the task has no link to saved steps")]
    NoLink,
    #[error("the link does not match the saved list")]
    MismatchedLink,
    #[error("the task has no saved list")]
    NoHead,
    #[error("the latest steps have not been verified")]
    Unaudited,
    #[error("the session could not record where the steps came from")]
    Checkpoint,
    #[error("the saved steps are invalid")]
    Invalid,
}

impl From<anyhow::Error> for StepReadError {
    fn from(error: anyhow::Error) -> Self {
        if store_busy(&error) {
            Self::StoreBusy
        } else {
            Self::Unavailable
        }
    }
}

pub fn read_task_steps(home: &Path, id: &str) -> Result<StoredSteps, StepReadError> {
    use StepReadError::*;
    let request = memory_home::request(home)?;
    let db = authority::open_read_only_now(&request)?;
    if db.session_schema_version()? < 10 {
        return Err(Disabled);
    }
    let workflow = WorkflowStore::at(home.join("workflows"))
        .get(id)
        .map_err(|e| match e.downcast_ref::<std::io::Error>() {
            Some(err) if err.kind() == std::io::ErrorKind::NotFound => NoLink,
            _ => Unavailable,
        })?;
    let link = workflow.memory_steps.ok_or(NoLink)?;
    let (head, turns, _) = audited_head(&request, &db, id, &link)?;
    drop(db);
    let items = stored_plan(&head.value.request.snapshot)
        .map_err(|_| Invalid)?
        .items;
    let dir = if crate::work::mecha_home().is_ok_and(|current| current == home) {
        Session::default_dir()?
    } else {
        home.join("sessions")
    };
    let (writers, taint) = writer_taint(&dir, &turns);
    Ok(StoredSteps {
        generation: link.generation,
        revision: link.revision,
        plan_revision: head.reference.revision,
        items,
        taint,
        writers,
    })
}

pub(super) fn audited_head(
    request: &SessionMemoryRequest,
    db: &Memory,
    id: &str,
    link: &StepsLink,
) -> Result<(PlanView, Vec<String>, crate::memory::TaskSession), StepReadError> {
    use StepReadError::*;
    let key = steps_key(id, link.generation).map_err(|_| MismatchedLink)?;
    let (session, operation) = steps_target(request, db, &key)?;
    let task = db
        .created_task(&session, &operation)?
        .ok_or(MismatchedLink)?;
    if steps_link(&task, link.generation) != *link {
        return Err(MismatchedLink);
    }
    // The plan points back to this exact Task revision. Read and validate
    // both in one snapshot, then release SQLite before walking transcripts.
    let (head, turns) = db.plan_with_writers(&session, &task)?;
    let head = head.ok_or(NoHead)?;
    if !head.audited {
        return Err(Unaudited);
    }
    Ok((head, turns, session))
}

pub(super) fn writer_taint(dir: &Path, turns: &[String]) -> (BTreeSet<String>, StepTaint) {
    let mut writers = BTreeSet::new();
    let mut taint = StepTaint::Clean;
    for turn in turns {
        let Some((id, _)) = parse_writer_turn(turn) else {
            taint = StepTaint::Outside;
            continue;
        };
        if writers.insert(id.to_owned()) {
            // A prefix match here could certify a missing writer as clean.
            taint = taint.join(StepTaint::of_session(&dir.join(format!("{id}.jsonl"))));
        }
    }
    if writers.is_empty() {
        taint = StepTaint::Outside;
    }
    (writers, taint)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unidentified_writers_count_as_outside() {
        let dir = crate::testdir::TestDir::new("steps-writers");
        assert_eq!(writer_taint(&dir, &[]).1, StepTaint::Outside);
        let (writers, taint) = writer_taint(&dir, &["lamps:run".into(), "crates".into()]);
        assert_eq!(taint, StepTaint::Outside);
        assert_eq!(writers, BTreeSet::from(["lamps".into()]));
    }
}
