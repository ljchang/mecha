//! Evidence kept before the board move, so a retry can finish the same job.
use super::*;
use crate::document::sha256_hex as digest;
use crate::{
    agent::StopCause,
    questions::{ParkingAsker, Question, QuestionKind, QuestionStore, Resume, ANSWERED},
    tool::{effect::Effect, Tool, ToolCtx, ToolOutput},
    workspace_files::open_at,
};
use serde_json::{json, Value};
use std::{
    fs::OpenOptions,
    io::{ErrorKind, Read},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
    sync::Arc,
};

pub const REPORT_FILE: &str = "report.md";
const LIMIT: u64 = 1024 * 1024;

pub struct Evidence {
    run: Run,
    kind: DoneKind,
    id: String,
}

impl Item {
    pub(super) fn record_evidence(&mut self, fact: Evidence) -> Result<()> {
        ensure!(
            self.status == Status::Started
                && !self.ended()
                && !self.stopped
                && self.runs.last() == Some(&fact.run)
                && self
                    .approved
                    .as_ref()
                    .is_some_and(|b| b.done_when.kind == fact.kind),
            "This run has ended."
        );
        match fact.kind {
            DoneKind::ReportSaved => self.report_sha256 = Some(fact.id),
            DoneKind::DecisionRecorded => self.decision_question = Some(fact.id),
            _ => bail!("Expected a report or decision."),
        }
        Ok(())
    }

    fn decision(&self, questions: &QuestionStore) -> Result<Option<Question>> {
        let Some(id) = &self.decision_question else {
            return Ok(None);
        };
        match questions.get(id) {
            Ok(q) => {
                ensure!(self.asks_decision(&q), "Wrong decision question.");
                Ok(Some(q))
            }
            // The park may have failed after the id was reserved.
            Err(e) if missing(&e) => Ok(None),
            Err(e) => Err(e),
        }
    }

    pub fn asks_decision(&self, q: &Question) -> bool {
        self.status == Status::Started
            && !self.ended()
            && self
                .approved
                .as_ref()
                .is_some_and(|b| b.deliverable == Deliverable::Decision)
            && self.decision_question.as_ref() == Some(&q.id)
            && q.kind == QuestionKind::Ask
            && q.resume == Resume::Background
            && q.task_id.is_some()
            && q.task_id == self.task_id
            && self.runs.iter().any(|r| r.session_id == q.session_id)
    }
}

impl Store {
    fn home(&self) -> Result<&Path> {
        self.root.parent().context("Missing work home.")
    }

    fn report_path(&self, task: &str) -> Result<std::path::PathBuf> {
        crate::work::valid_producer(task)?;
        Ok(self.home()?.join("work").join(task))
    }

    fn read_report(&self, task: &str) -> Result<Vec<u8>> {
        let path = self.report_path(task)?;
        let work = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
            .open(path.parent().context("Missing work folder.")?)?;
        let folder = open_at(&work, task.as_ref(), libc::O_RDONLY | libc::O_DIRECTORY)?;
        let file = open_at(
            &folder,
            REPORT_FILE.as_ref(),
            libc::O_RDONLY | libc::O_NONBLOCK,
        )?;
        let meta = file.metadata()?;
        ensure!(
            meta.is_file() && meta.nlink() == 1,
            "Expected a regular report file."
        );
        let mut bytes = vec![];
        file.take(LIMIT + 1).read_to_end(&mut bytes)?;
        Ok(bytes)
    }

    pub fn report(&self, item: &Item) -> Result<Vec<u8>> {
        let bytes = self.read_report(item.task_id.as_deref().context("Missing task.")?)?;
        ensure!(
            item.report_sha256.as_deref() == Some(&digest(&bytes)),
            "The report changed."
        );
        Ok(bytes)
    }

    pub fn local_delivery<'a>(&self, item: &'a Item) -> Result<Option<&'a str>> {
        if item.ended() || item.status != Status::Started {
            return Ok(None);
        }
        if let Some(hash) = &item.report_sha256 {
            return Ok(self.report(item).is_ok().then_some(hash));
        }
        let questions = QuestionStore::at(QuestionStore::root_in(self.home()?));
        if let Some(q) = item.decision(&questions)? {
            if q.status == ANSWERED && q.answer.is_some_and(|s| !s.trim().is_empty()) {
                return Ok(item.decision_question.as_deref());
            }
        }
        Ok(None)
    }

    pub fn bind_delivery(&self, item: &Item, id: &str) -> Result<Item> {
        self.checked_record(
            &item.thread,
            Act::Deliverable(id.into()),
            Some(&item.version()),
        )
    }
}

fn missing(e: &anyhow::Error) -> bool {
    e.downcast_ref::<std::io::Error>()
        .is_some_and(|e| e.kind() == ErrorKind::NotFound)
}

pub struct Report {
    store: Store,
    key: Thread,
    task: String,
    run: Run,
    before: Option<String>,
}

impl Report {
    pub(super) fn begin(store: &Store, item: &Item, run: &Run, workspace: &Path) -> Result<Self> {
        let task = item.task_id.as_deref().context("Missing task.")?;
        ensure!(
            store.report_path(task)?.canonicalize()? == workspace.canonicalize()?,
            "Save the report in the task folder."
        );
        let before = match store.read_report(task) {
            Ok(bytes) => Some(digest(&bytes)),
            Err(e) if missing(&e) => None,
            Err(e) => return Err(e),
        };
        Ok(Self {
            store: store.clone(),
            key: item.thread.clone(),
            task: task.into(),
            run: run.clone(),
            before,
        })
    }

    pub fn finish(self, cause: StopCause) -> Result<Option<Item>> {
        if cause != StopCause::Completed {
            return Ok(None);
        }
        let Ok(bytes) = self.store.read_report(&self.task) else {
            return Ok(None);
        };
        let id = digest(&bytes);
        if bytes.len() as u64 > LIMIT
            || self.before.as_ref() == Some(&id)
            || !std::str::from_utf8(&bytes).is_ok_and(|s| {
                !s.trim().is_empty() && !s.contains("{{") && !s.contains("}}") && !s.contains('\0')
            })
        {
            return Ok(None);
        }
        self.store
            .record(
                &self.key,
                Act::Evidence(Evidence {
                    run: self.run,
                    kind: DoneKind::ReportSaved,
                    id,
                }),
            )
            .map(Some)
    }
}

pub(super) struct AskDecision {
    pub store: Store,
    pub key: Thread,
    pub run: Run,
    pub asker: Arc<ParkingAsker>,
}

#[async_trait::async_trait]
impl Tool for AskDecision {
    fn name(&self) -> &str {
        "ask_decision"
    }
    fn description(&self) -> &str {
        "Lay out the final choices for this job. The owner's answer ends the job. Use ask_user for other questions."
    }
    fn input_schema(&self) -> Value {
        json!({"type":"object","properties":{"question":{"type":"string"},"options":{"type":"array","items":{"type":"string"},"minItems":2,"maxItems":4}},"required":["question","options"],"additionalProperties":false})
    }
    fn read_only(&self) -> bool {
        true
    }
    fn effect(&self) -> Option<Effect> {
        Some(Effect::StoreWrite)
    }
    async fn call(&self, input: Value, ctx: &ToolCtx) -> Result<ToolOutput> {
        Ok(match self.ask(input, ctx) {
            Ok(()) => ToolOutput::ok("The owner has the choices. Stop here."),
            Err(e) => ToolOutput::err(e.to_string()),
        })
    }
}

impl AskDecision {
    fn ask(&self, input: Value, ctx: &ToolCtx) -> Result<()> {
        let question = input["question"].as_str().context("Give the question.")?;
        shown("question", question, 1000)?;
        let options: Vec<String> = serde_json::from_value(input["options"].clone())?;
        ensure!(
            (2..=4).contains(&options.len()),
            "Give two to four choices."
        );
        for option in &options {
            shown("option", option, 400)?;
        }
        let text = format!("Your answer ends this job. {question}");
        self.asker
            .park_decision(ctx, &text, options, &|questions, q| {
                let item = self.store.get(&self.key)?.context("Missing brief.")?;
                ensure!(
                    q.task_id == item.task_id && q.session_id == self.run.session_id,
                    "Wrong task question."
                );
                ensure!(
                    item.decision(questions)?
                        .is_none_or(|old| old.closed_unanswered()),
                    "This job already has a decision question."
                );
                self.store.record(
                    &self.key,
                    Act::Evidence(Evidence {
                        run: self.run.clone(),
                        kind: DoneKind::DecisionRecorded,
                        id: q.id.clone(),
                    }),
                )?;
                Ok(())
            })
    }
}
