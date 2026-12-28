//! Questions a run could not answer for itself, kept until someone does.
//!
//! **The inbound twin of the outbox, and it exists for the same reason that
//! does.** A staged send is a run's *outbound* act surviving the run's end —
//! written by one process, released by another, hours later. Nothing let a
//! run's *question* do the same: `ask_user` parks the run itself, for ten
//! minutes, and then declines. That is the right shape for a present human, a
//! page open in a hand. It is the wrong one for a delegated task, where the
//! honest case is that nobody answers until morning.
//!
//! So a delegated run that needs an answer **ends**. The partial work is kept,
//! the question is stored here, and the task's `waiting_on` moves from the
//! agent to the owner. Answering resumes the session with the answer as the
//! next user turn, and the ball moves back.
//!
//! Three things fall out of that arrangement rather than being added to it:
//!
//! - **The ball-passing is already modelled.** `waiting_on` alternating between
//!   owner and agent is the GTD semantics the board has natively, so the
//!   Waiting view becomes the queue of blocked delegations with no new noun.
//! - **No slot is held.** A parked run occupies one of four llama-server slots
//!   and a cached prefix for ten minutes doing nothing. Ending releases both,
//!   and leaves the prefix in the prompt cache for the resume to find.
//! - **It is a queue, so it is counted.** An unanswered question is exactly the
//!   sort of store that reaches 6,434 items without anybody deciding to let it,
//!   which is the incident `/queues` exists because of.
//!
//! Approving a plan answers a question. It never releases an outbox draft.
//! It is a question store, and the only thing a person does to an item is
//! answer it or close it without an answer.
//!
//! Store conventions are the outbox's, for the same reasons: one pretty JSON
//! per item so `$EDITOR` and `git diff` work on it, temp-sibling-and-rename so
//! a reader never sees half a record, an advisory flock for writers, and
//! **nothing is ever deleted** — an answered question is the record of how the
//! run got unstuck.

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

use crate::agent::Taint;
use crate::session::Session;
pub use crate::tool::plan::ProposedPlan;
use crate::tool::plan::APPROVE;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum QuestionKind {
    Wait,
    Plan,
    #[default]
    #[serde(other)]
    Ask,
}

type LinkDecision<'a> = &'a dyn Fn(&QuestionStore, &Question) -> Result<()>;

// Only the store constructs the public sentence and option for a plan.
enum Prompt<'a> {
    Ask(
        &'a str,
        Vec<String>,
        Option<&'a crate::goal::GoalHypothesis>,
    ),
    Plan(&'a ProposedPlan),
    Decision(&'a str, Vec<String>, LinkDecision<'a>),
}

/// How an answered question goes back into its conversation
/// (`ASSISTANT-FOLLOW-THROUGH-DESIGN.md` §Unattended runs ask, A2).
///
/// **A closed set written to an append-only store is a wire format**, and
/// the two directions an unknown value could degrade in are not equally
/// safe. `Background` resumes the run in a detached child with nobody
/// there; `Chat` resumes it as the owner's own turn in the web app, behind
/// the page's approver. A value this build does not know is a newer build
/// saying "not the old detached path", so it reads as `Chat`: the worst
/// that does is ask the owner to answer in the web app, where the
/// conversation is one tap away — never a run started in the background,
/// with nobody there, that the newer build meant to put in front of a
/// person. *Absent* is the old wire and reads as `Background`, so every
/// question parked before the field existed reads as it always did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Resume {
    /// A delegated task run's: `mecha questions answer --unattended` in a
    /// detached child (D13), as before this field existed.
    #[default]
    Background,
    /// A trigger's or a woken follow-up's: `mecha serve` resumes the
    /// conversation into its session map and the answer is the owner's own
    /// turn there (A2). Also every value this build cannot name — see the
    /// type's comment for why that is the safe direction.
    #[serde(other)]
    Chat,
}

impl Resume {
    pub fn as_str(self) -> &'static str {
        match self {
            Resume::Background => "background",
            Resume::Chat => "chat",
        }
    }
}

/// One question, and everything needed to put its answer back where it came
/// from.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Question {
    pub id: String,
    /// Only OPEN can be answered. Keep this a string so newer words
    /// load as closed on older readers too.
    pub status: String,
    #[serde(default)]
    pub kind: QuestionKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<ProposedPlan>,
    /// The model's question, or only harness words for a plan.
    pub question: String,
    /// Concrete choices, when the model was confident the answer is one of
    /// them. Never exhaustive — the tool's own description says so, and an
    /// answer outside the list is ordinary.
    #[serde(default)]
    pub options: Vec<String>,
    /// The conversation this came out of.
    ///
    /// **Required, unlike the outbox's**, and the difference is the whole
    /// design: a staged send is executable on its own, so its session is
    /// provenance. An answer is only meaningful as the next turn of the
    /// conversation that asked, so a question with no session is one nobody
    /// can answer — it would be a note, not a question.
    pub session_id: String,
    /// The board item the run was working, when it was working one.
    #[serde(default)]
    pub task_id: Option<String>,
    /// The jail the asking run was held to, so the resume runs where the
    /// question was asked. The outbox's recorded-jail rule, for the same
    /// reason: a deferred continuation resolved against a different root is a
    /// different run.
    #[serde(default)]
    pub workspace: Option<PathBuf>,
    /// The conversation's taint when the question was asked.
    ///
    /// **A question is an inbound request for information, composed by a model
    /// that may have been reading third-party text.** "What is the API key for
    /// the deploy?" is a perfectly well-formed question and an injection's
    /// dream, so an armed snapshot has to reach the person the same way it
    /// does on a staged draft — the outbox warns before a send, and this
    /// warns before an answer.
    #[serde(
        default = "crate::agent::unknown_taint",
        deserialize_with = "crate::agent::StoredTaint::deserialize"
    )]
    pub taint: Taint,
    pub asked_at: String,
    #[serde(default)]
    pub answered_at: Option<String>,
    /// A write-once owner decision. No answer or resume accompanies it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dismissed_at: Option<String>,
    /// What the owner said. Only answered questions have an answer.
    /// A dismissal or abandonment must never become a transcript turn.
    #[serde(default)]
    pub answer: Option<String>,
    /// The goal the run put beside its question, when it put one
    /// (`docs/GOAL-SYSTEM-DESIGN.md` §17.3, §17.7 item 3).
    ///
    /// **This and `answer` together are the goal record.** The hypothesis is
    /// the model's and is typed here so no reader has to find it in the
    /// question's prose; the answer is the owner's own words, which is the
    /// only confirmation the design admits. `question` still carries the
    /// rendered line above the model's sentence — that is what the owner was
    /// shown and what the resume reads back, so the two never disagree about
    /// what was asked. Absent on every question parked before the field
    /// existed, and on one that confirmed nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goal: Option<crate::goal::GoalHypothesis>,
    /// How the answer goes back in ([`Resume`]). Absent on the wire is
    /// `background`, the only way a question resumed before this existed.
    #[serde(default)]
    pub resume: Resume,
    /// The trigger whose run parked this, when one did. That run writes its
    /// transcript's taint checkpoint and ledger row *after* the park, and a
    /// trigger session has no live-writer marker, so a chat answer waits for
    /// the trigger's own running marker to clear (review of #904). Absent on
    /// every other question and on records older than the field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trigger: Option<String>,
}

/// The states a question can be in. Named so a reader elsewhere
/// (`appraisal::of_session`) cannot spell one wrong — `frontdoor`'s own
/// constants exist for the same reason.
pub const OPEN: &str = "open";
pub const ANSWERED: &str = "answered";
pub const ABANDONED: &str = "abandoned";
pub const DISMISSED: &str = "dismissed";
/// The event arrived or the wait ended. This records no owner verdict.
pub const WITHDRAWN: &str = "withdrawn";

impl Question {
    /// Answer in the next user turn, beside the parked tool result. The exact owner's answer has its own block. Approval has a separate
    /// audit record, so its visible block can include the plan decisions.
    #[cfg(feature = "memory-prototype")]
    pub fn resume_text(&self, answer: &str) -> Vec<String> {
        self.resume_blocks(answer)
    }

    /// Keep the second block exactly the owner's answer when the task
    /// brings an updated brief or notes back with the question.
    pub fn resume_with_context(&self, answer: &str, context: &str) -> Vec<String> {
        let mut blocks = self.resume_blocks(answer);
        if let Some(first) = blocks.first_mut() {
            first.insert_str(0, context);
        }
        blocks
    }

    pub fn resume_blocks(&self, answer: &str) -> Vec<String> {
        match self.kind {
            QuestionKind::Plan => match &self.plan {
                Some(plan) => plan.response_blocks(answer),
                None if answer == APPROVE => {
                    vec!["The plan is unavailable. Stop and ask the owner.".into()]
                }
                // A change stands on its own words, plan or no plan.
                None => crate::tool::plan::ProposedPlan::change_blocks(answer),
            },
            QuestionKind::Wait => vec![],
            QuestionKind::Ask => vec![
                format!("You asked: {}\n\nThe owner answers: ", self.question.trim()),
                answer.into(),
            ],
        }
    }

    /// Positions refer to the immutable questions of this proposal. A bare
    /// approval leaves every question to mecha, including on older clients.
    pub fn check_plan_answers(&self, answer: &str, answers: Option<&[String]>) -> Result<()> {
        if self.kind != QuestionKind::Plan || answer != APPROVE {
            anyhow::ensure!(
                answers.is_none(),
                "Only a plan approval takes plan answers."
            );
            return Ok(());
        }
        let plan = self.plan.as_ref().context("The plan is missing.")?;
        if let Some(values) = answers {
            anyhow::ensure!(values.len() == plan.questions.len(), "Give one answer per plan question, in order. Use an empty string to let mecha decide.");
            anyhow::ensure!(
                values.iter().all(|v| v.chars().count() <= 1000),
                "Each plan answer can have up to 1000 characters."
            );
        }
        Ok(())
    }

    pub fn is_open(&self) -> bool {
        self.status == OPEN
    }

    /// The owner closed it without answering, by either word: the older
    /// `abandoned` or `dismissed`. Readers of the owner's act ask this, so
    /// the newer word cannot go unread by one of them.
    pub fn closed_unanswered(&self) -> bool {
        self.is_dismissed() || self.status == ABANDONED
    }

    pub fn is_dismissed(&self) -> bool {
        self.status == DISMISSED
    }

    /// Shared by both front ends and the final check under the writer lock.
    pub fn ensure_answerable(&self) -> Result<()> {
        anyhow::ensure!(
            !self.is_dismissed(),
            "This question was dismissed and cannot be answered."
        );
        anyhow::ensure!(self.is_open(), "This question is already {}.", self.status);
        Ok(())
    }

    /// Task transcripts can span several delegations. In a newest-first
    /// listing, only the latest ask for this task and session can describe
    /// its last parked turn. Respect the workflow's run boundary when known.
    pub fn dismissed_for_run<'a>(
        items: &'a [Self],
        task: &str,
        session: &str,
        since: Option<chrono::DateTime<chrono::Utc>>,
    ) -> Option<&'a Self> {
        items
            .iter()
            .find(|q| q.task_id.as_deref() == Some(task) && q.session_id == session)
            .filter(|q| {
                q.is_dismissed()
                    && since.is_none_or(|start| {
                        q.asked_at
                            .parse::<chrono::DateTime<chrono::Utc>>()
                            .is_ok_and(|at| at >= start)
                    })
            })
    }

    /// The question itself, without the goal line rendered above it.
    ///
    /// `question` is what the owner was shown — the goal hypothesis above the
    /// model's own sentence, as one text — and the resume reads that back
    /// whole. A *listing* wants the other thing: what is being asked, which
    /// is what tells two questions from one delegated run apart, and what
    /// `mecha doctor` names when one goes stale. The rendered goal line is
    /// stripped by matching the typed record's own rendering, so no reader
    /// parses prose to find the seam (found on review: the summary was the
    /// first 72 characters, which for a goal-carrying question was all goal
    /// and no question).
    pub fn asked(&self) -> &str {
        let q = self.question.trim();
        match &self.goal {
            Some(goal) => q
                .strip_prefix(goal.render().as_str())
                .map(str::trim_start)
                .filter(|rest| !rest.is_empty())
                .unwrap_or(q),
            None => q,
        }
    }

    /// One line for a listing.
    pub fn summary(&self) -> String {
        let q = self.asked().replace('\n', " ");
        let q: String = q.chars().take(72).collect();
        match &self.task_id {
            Some(t) => format!("{q}  ({t})"),
            None => q,
        }
    }
}

#[derive(Debug)]
pub struct QuestionStore {
    root: PathBuf,
}

/// Holds the store's writer lock for as long as it lives.
pub struct QuestionLock {
    _file: std::fs::File,
}

impl QuestionStore {
    pub fn default_root() -> Result<PathBuf> {
        Ok(Self::root_in(&crate::work::mecha_home()?))
    }

    pub(crate) fn root_in(home: &Path) -> PathBuf {
        std::env::var("MECHA_QUESTIONS_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|_| home.join("questions"))
    }

    pub fn open(root: impl Into<PathBuf>) -> Result<Self> {
        let root = root.into();
        crate::create_private_dir(&root).with_context(|| format!("creating {}", root.display()))?;
        Ok(QuestionStore { root })
    }

    /// Open at the default location only if it already exists — for read paths
    /// that must not create state as a side effect. Doctor's rule: an
    /// examination that creates what it was about to report is measuring
    /// itself.
    pub fn open_existing_default() -> Option<Self> {
        let root = Self::default_root().ok()?;
        root.is_dir().then_some(QuestionStore { root })
    }

    /// A reader that creates nothing and lets the listing distinguish
    /// an absent directory from one it could not open.
    pub fn at(root: PathBuf) -> Self {
        Self { root }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn path(&self, id: &str) -> Result<PathBuf> {
        anyhow::ensure!(
            Path::new(id).file_name() == Some(std::ffi::OsStr::new(id)),
            "Invalid question id."
        );
        Ok(self.root.join(format!("{id}.json")))
    }

    /// Take the writer lock. Held across a read-modify-write, never across an
    /// `$EDITOR` or a run.
    pub fn lock(&self) -> Result<QuestionLock> {
        use std::os::unix::io::AsRawFd;
        let file = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(self.root.join(".lock"))?;
        // SAFETY: flock on an fd we own, held open by the returned guard.
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) } != 0 {
            return Err(std::io::Error::last_os_error()).context("locking the question store");
        }
        Ok(QuestionLock { _file: file })
    }

    /// Every question, newest first. An unreadable record is skipped rather
    /// than failing the listing — one corrupt file must not hide the queue.
    pub fn items(&self) -> Result<Vec<Question>> {
        self.items_counting().map(|(items, _)| items)
    }

    /// [`items`](Self::items), and how many `.json` files it skipped — for
    /// a reader whose "the store was read" claim must mean every row, not
    /// only that the directory opened (`OutboxStore::items_counting`'s
    /// shape; found on review of the appraisal's `questions_read` field).
    pub fn items_counting(&self) -> Result<(Vec<Question>, usize)> {
        let mut out = Vec::new();
        let mut skipped = 0usize;
        let dir = match std::fs::read_dir(&self.root) {
            Ok(d) => d,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok((out, 0)),
            Err(e) => return Err(e).context("reading the question store"),
        };
        for entry in dir {
            // An erroring directory entry is a row this read did not see,
            // and it counts as skipped rather than vanishing: `flatten()`
            // dropped it silently, so `questions_read: true` could stand
            // over a store that was not fully read — the one claim this
            // function exists to make (found on review). The two sibling
            // counting readers — `Frontdoor::records_counting`,
            // `OutboxStore::items_impl` — chose the opposite and fail the
            // whole read on the same error; both are safe, and this one
            // keeps the listing's skip-and-count shape because a corrupt
            // entry must not hide the queue.
            let path = match entry {
                Ok(entry) => entry.path(),
                Err(e) => {
                    skipped += 1;
                    tracing::warn!("skipping an unreadable question-store entry: {e}");
                    continue;
                }
            };
            if path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            match std::fs::read_to_string(&path)
                .ok()
                .and_then(|t| serde_json::from_str::<Question>(&t).ok())
            {
                Some(q) => out.push(q),
                None => {
                    skipped += 1;
                    tracing::warn!(path = %path.display(), "skipping unreadable question")
                }
            }
        }
        out.sort_by(|a, b| b.asked_at.cmp(&a.asked_at));
        Ok((out, skipped))
    }

    pub fn open_items(&self) -> Result<Vec<Question>> {
        Ok(self
            .items()?
            .into_iter()
            .filter(Question::is_open)
            .collect())
    }

    pub(crate) fn exists(&self, id: &str) -> Result<bool> {
        Ok(self.path(id)?.try_exists()?)
    }

    pub fn get(&self, id: &str) -> Result<Question> {
        let text = std::fs::read_to_string(self.path(id)?)
            .with_context(|| format!("no such question: {id}"))?;
        serde_json::from_str(&text).with_context(|| format!("unreadable question: {id}"))
    }

    /// The distinguishing tail of an id, for display.
    ///
    /// **Not a prefix**, and that is the whole point. `Session::new_id` is
    /// `YYYYMMDDTHHMMSS-xxxxxxxx`, so the leading characters are a timestamp:
    /// abbreviating to the first eight gives every question asked *on the same
    /// day* the identical handle. Printed one, it looked like an id and was a
    /// date. `serve::resume_key` reached the same conclusion about the same
    /// ids and takes the tail too.
    pub fn short(id: &str) -> &str {
        id.rsplit_once('-').map(|(_, tail)| tail).unwrap_or(id)
    }

    /// Resolve an abbreviated id — head or tail — and refuse an ambiguous one
    /// rather than guessing, the way the outbox and sessions do.
    pub fn find(&self, needle: &str) -> Result<Question> {
        // An empty prefix would match the only question in a store.
        anyhow::ensure!(!needle.trim().is_empty(), "Which question?");
        if let Ok(q) = self.get(needle) {
            return Ok(q);
        }
        // Both ends, because the useful abbreviation is the tail and the
        // habitual one is the head. Accepting only what this store prints
        // would refuse a perfectly unambiguous id somebody copied whole from
        // a session line.
        let matches: Vec<Question> = self
            .items()?
            .into_iter()
            .filter(|q| q.id.starts_with(needle) || q.id.ends_with(needle))
            .collect();
        match matches.len() {
            0 => anyhow::bail!("no such question: {needle}"),
            1 => Ok(matches.into_iter().next().expect("just checked")),
            n => anyhow::bail!("{needle} matches {n} questions — use more of the id"),
        }
    }

    pub fn put(&self, q: &Question) -> Result<()> {
        let path = self.path(&q.id)?;
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_string_pretty(q)?)?;
        std::fs::rename(&tmp, &path)?;
        Ok(())
    }

    /// Record a question and hand back what was stored. It resumes in the
    /// background, a delegated run's way; [`park_as`](Self::park_as) names
    /// another.
    #[allow(clippy::too_many_arguments)]
    pub fn park(
        &self,
        question: &str,
        options: Vec<String>,
        session_id: &str,
        task_id: Option<String>,
        workspace: Option<PathBuf>,
        taint: Taint,
        goal: Option<crate::goal::GoalHypothesis>,
    ) -> Result<Question> {
        self.park_as(
            Resume::Background,
            question,
            options,
            session_id,
            task_id,
            workspace,
            taint,
            goal,
            None,
        )
    }

    /// [`park`](Self::park), saying how the answer will resume.
    #[allow(clippy::too_many_arguments)]
    pub fn park_as(
        &self,
        resume: Resume,
        question: &str,
        options: Vec<String>,
        session_id: &str,
        task_id: Option<String>,
        workspace: Option<PathBuf>,
        taint: Taint,
        goal: Option<crate::goal::GoalHypothesis>,
        trigger: Option<String>,
    ) -> Result<Question> {
        self.park_prompt(
            resume,
            Prompt::Ask(question, options, goal.as_ref()),
            session_id,
            task_id,
            workspace,
            taint,
            trigger,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn park_prompt(
        &self,
        resume: Resume,
        prompt: Prompt<'_>,
        session_id: &str,
        task_id: Option<String>,
        workspace: Option<PathBuf>,
        taint: Taint,
        trigger: Option<String>,
    ) -> Result<Question> {
        let mut link = None;
        let (kind, question, options, goal, plan) = match prompt {
            Prompt::Decision(text, options, bind) => {
                link = Some(bind);
                (QuestionKind::Ask, text.to_owned(), options, None, None)
            }
            Prompt::Ask(text, options, goal) => (
                QuestionKind::Ask,
                text.to_owned(),
                options,
                goal.cloned(),
                None,
            ),
            Prompt::Plan(plan) => (
                QuestionKind::Plan,
                plan.summary(),
                vec![APPROVE.into()],
                None,
                Some(plan.clone()),
            ),
        };
        let q = Question {
            kind,
            plan,
            id: Session::new_id(),
            status: OPEN.into(),
            question,
            options,
            session_id: session_id.to_string(),
            task_id,
            workspace,
            taint,
            asked_at: chrono::Utc::now().to_rfc3339(),
            dismissed_at: None,
            answered_at: None,
            answer: None,
            goal,
            resume,
            trigger,
        };
        let _lock = self.lock()?;
        // Bind the id before the question is visible to an answerer.
        if let Some(link) = link {
            link(self, &q)?;
        }
        self.put(&q)?;
        Ok(q)
    }

    /// Record the owner's answer. Returns the question as it now stands.
    ///
    /// Answering does not itself resume anything — the caller does that, and
    /// the split is deliberate: a store that started agent runs would be a
    /// store that can spend the model, and this one is meant to be safe for a
    /// listing to touch.
    pub fn answer(&self, id: &str, answer: &str) -> Result<Question> {
        self.answer_with(id, answer, |_| Ok(()))
    }

    /// [`answer`](Self::answer), with `first` run under the writer lock,
    /// between the check that the question is still open and the write that
    /// closes it.
    ///
    /// For a caller whose resume must begin *before* the question is
    /// consumed and must not begin for one somebody answered meanwhile —
    /// `mecha serve` answering a `chat` question, where the owner's turn
    /// starts in-process (A2). Two answers racing for one question meet
    /// here: the second finds it closed and never calls `first`. A `first`
    /// that fails leaves the question open, so a resume that could not
    /// begin never costs the owner their question. `first` must not wait on
    /// a person or a run: the store is locked while it runs.
    pub fn answer_with(
        &self,
        id: &str,
        answer: &str,
        first: impl FnOnce(&Question) -> Result<()>,
    ) -> Result<Question> {
        self.answer_with_plan(id, answer, None, first)
    }

    pub fn answer_with_plan(
        &self,
        id: &str,
        answer: &str,
        answers: Option<Vec<String>>,
        first: impl FnOnce(&Question) -> Result<()>,
    ) -> Result<Question> {
        let _lock = self.lock()?;
        let mut q = self.find(id)?;
        q.ensure_answerable()?;
        q.check_plan_answers(answer, answers.as_deref())?;
        if let Some(plan) = &mut q.plan {
            plan.owner_answers = answers;
        }
        first(&q)?;
        q.status = ANSWERED.into();
        q.answered_at = Some(chrono::Utc::now().to_rfc3339());
        q.answer = Some(answer.to_string());
        self.put(&q)?;
        Ok(q)
    }

    /// Append the decision to the question under the same lock as an
    /// answer. Publish the closed status and its time in a single rename.
    pub fn dismiss(&self, id: &str) -> Result<Question> {
        let _lock = self.lock()?;
        let mut q = self.find(id)?;
        anyhow::ensure!(q.is_open(), "This question is already {}.", q.status);
        q.status = DISMISSED.into();
        q.dismissed_at = Some(chrono::Utc::now().to_rfc3339());
        self.put(&q)?;
        Ok(q)
    }

    /// Give up on a question without answering it.
    ///
    /// The answer stays `None` on purpose. Abandoning is a decision about the
    /// question, not a reply to it, and writing "abandoned" into the answer
    /// would put words in the owner's mouth in the transcript a later resume
    /// reads back.
    pub fn abandon(&self, id: &str) -> Result<Question> {
        let _lock = self.lock()?;
        let mut q = self.find(id)?;
        anyhow::ensure!(q.is_open(), "question {} is already {}", q.id, q.status);
        q.status = ABANDONED.into();
        q.answered_at = Some(chrono::Utc::now().to_rfc3339());
        self.put(&q)?;
        Ok(q)
    }
}

/// The run's tool context, seeded with the goal an answered question
/// confirmed — `GOAL-SYSTEM-DESIGN.md` §17.7 item 4's primary producer of
/// an anchor, the delegated-run path.
///
/// `None` when the question carried no pointer, so the caller keeps the
/// context it had; otherwise a clone of `tools` holding a fresh
/// [`GoalTrack`] with the anchor and no counts. The loop re-mints the
/// track per run *carrying the anchor forward*, so seeding the run's own
/// context (never the agent's shared one) is what reaches that run and no
/// other. The answer's prose is not read; a correction in it is the
/// owner's to restate on the next question.
///
/// [`GoalTrack`]: crate::tool::GoalTrack
pub fn seed_anchor(
    tools: &crate::tool::ToolCtx,
    answered: &Question,
) -> Option<crate::tool::ToolCtx> {
    let serves = answered.goal.as_ref()?.serves.clone()?;
    let mut seeded = tools.clone();
    seeded.goal_track = Some(std::sync::Arc::new(crate::tool::GoalTrack::carrying(Some(
        serves,
    ))));
    Some(seeded)
}

/// An [`Asker`] that stores the question and stops the run, instead of
/// blocking on an answer that is not coming.
///
/// [`Asker`]: crate::tool::ask::Asker
///
/// **The run ends; it does not wait.** `ask_user`'s contract is that it never
/// blocks forever, and the web's implementation honours that with a ten-minute
/// timeout and then the tool's measured decline. For a delegated task neither
/// half is right: ten minutes is far too short for "answer at breakfast", and
/// a decline tells the model nobody was willing to answer when in truth nobody
/// was *asked yet*.
///
/// Stopping is done through `ToolCtx::cancel`, which is the mechanism the
/// harness already has for exactly this shape — it stops at the next safe
/// point and **keeps the partial turn**, so the work done before the question
/// survives into the transcript the resume reads back. It is not an abort.
#[derive(Debug)]
pub struct ParkingAsker {
    clock: std::sync::Arc<dyn crate::clock::Clock>,
    zone: chrono_tz::Tz,
    store: std::sync::Arc<QuestionStore>,
    session_id: String,
    task_id: Option<String>,
    resume: Resume,
    trigger: Option<String>,
    waiting: std::sync::Mutex<bool>,
    parked: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
}

impl ParkingAsker {
    pub fn new(
        store: std::sync::Arc<QuestionStore>,
        session_id: impl Into<String>,
        task_id: Option<String>,
    ) -> Self {
        ParkingAsker {
            clock: std::sync::Arc::new(crate::clock::SystemClock),
            zone: chrono_tz::UTC,
            store,
            session_id: session_id.into(),
            task_id,
            resume: Resume::Background,
            trigger: None,
            waiting: Default::default(),
            parked: Default::default(),
        }
    }

    /// Read the task's clock when it asks to wait, even after a long run.
    pub fn with_clock(
        mut self,
        clock: std::sync::Arc<dyn crate::clock::Clock>,
        zone: Option<chrono_tz::Tz>,
    ) -> Self {
        self.clock = clock;
        self.zone = zone.unwrap_or(chrono_tz::UTC);
        self
    }

    /// Store every question this asker parks to resume as `resume`: a
    /// trigger's run and a woken follow-up's turn park `Chat` (A2).
    pub fn resuming(mut self, resume: Resume) -> Self {
        self.resume = resume;
        self
    }

    /// Record every question this asker parks as asked by trigger `name`'s
    /// run, so an answer can wait for that run to finish writing.
    pub fn from_trigger(mut self, name: impl Into<String>) -> Self {
        self.trigger = Some(name.into());
        self
    }

    /// Ids parked during this run, in the order they were asked.
    pub fn parked(&self) -> Vec<String> {
        self.parked.lock().map(|p| p.clone()).unwrap_or_default()
    }

    /// Merge the conversation's post-run taint into everything this run
    /// parked — a refinement of what `ToolCtx` already knew, never a
    /// replacement for it.
    ///
    /// **Merges rather than overwrites, and that is load-bearing.** The park
    /// seeds fail-closed when the context carries no taint, so an overwrite
    /// here would let a clean post-run snapshot *downgrade* a question that
    /// was recorded as unknown-and-therefore-untrusted. Taint only ever grows;
    /// so does this.
    ///
    /// Best-effort by design: a question is already correct at park time, and
    /// this only sharpens it. That matters because both callers reach this
    /// line through `?` operators on session writes — an I/O failure must not
    /// be able to leave a question recorded as cleaner than it was.
    pub fn stamp_taint(&self, taint: Taint) {
        for id in self.parked() {
            // The lock before the read: `put` rewrites the whole record, so a
            // copy read outside it and written inside would put back an
            // answer's `open` — the owner's words lost after their turn began
            // (review of #904; the follow-up waker stamps in the same process
            // `answer_in_chat` answers in).
            // A lock that cannot be taken skips the stamp rather than
            // racing: the park-time taint already fails closed, so skipping
            // only loses a refinement (review of #904).
            let Ok(_lock) = self.store.lock() else {
                tracing::warn!(id, "could not lock the question store to record taint");
                continue;
            };
            let updated = self.store.get(&id).map(|mut q| {
                q.taint.merge(taint);
                q
            });
            if let Ok(q) = updated {
                if let Err(e) = self.store.put(&q) {
                    tracing::warn!(error = %e, id, "could not record taint on a parked question");
                }
            }
        }
    }

    pub fn waiting(&self) -> bool {
        *self.waiting.lock().unwrap_or_else(|e| e.into_inner())
    }

    // Questions and waits can be called in one parallel batch. Serialize
    // both decisions so the task never parks in two different ways.
    pub(crate) async fn wait_for(
        &self,
        store: &crate::workflow::WorkflowStore,
        input: serde_json::Value,
        ctx: &crate::tool::ToolCtx,
        checker: Option<&crate::tool::code::Checker>,
        mail: Option<&crate::wait::MailRoute>,
    ) -> Result<()> {
        let task = self
            .task_id
            .as_deref()
            .context("Only a board task can wait.")?;
        let mut wait = crate::wait::Wait::parse(
            input,
            task,
            &self.session_id,
            ctx.taint.unwrap_or_else(crate::agent::unknown_taint),
            self.clock.now().with_timezone(&self.zone),
        )?;
        wait.bind_reply(task, mail)?;
        // Before a sample is paid for, and again below under the lock: no
        // store or parking lock is held across the interpreter or its gate.
        anyhow::ensure!(
            !self.waiting() && self.parked().is_empty(),
            "This run has already parked."
        );
        if let Some(source) = &wait.program {
            let checker = checker.context("This run does not offer code mode.")?;
            let reading = checker.stable_reading(source, ctx).await?;
            wait.since = self.clock.now();
            anyhow::ensure!(wait.deadline > wait.since, "The deadline has passed.");
            wait.reach = crate::wait::CheckReach::capture(ctx, checker, &reading);
            wait.set_baseline(reading);
        }
        let mut waiting = self.waiting.lock().unwrap_or_else(|e| e.into_inner());
        anyhow::ensure!(
            !*waiting && self.parked().is_empty(),
            "This run has already parked."
        );
        let _lock = self.store.lock()?;
        store.update(task, |w| {
            if let Some(old) = w.wait.as_mut().filter(|a| !a.open()) {
                crate::wait::withdraw(&self.store, old)?;
            }
            w.set_wait(wait)
        })?;
        *waiting = true;
        ctx.cancel_run(crate::agent::CancelReason::Waiting);
        Ok(())
    }

    fn record(
        &self,
        prompt: Prompt<'_>,
        workspace: Option<PathBuf>,
        taint: Option<Taint>,
    ) -> Result<String> {
        // **Unknown taint is untrusted, at the moment of writing.** The stamp
        // that follows the run is a refinement, and everything between park
        // and stamp — two `?` on session writes, a kill, a full disk — would
        // otherwise leave a question asked out of a conversation full of
        // third-party text recorded as clean, with no warning on `show` and a
        // zero in `/queues`. Every other unknown in this codebase reads as
        // untrusted (`distill::corrections_for`, `Session::taint_timeline`);
        // so does this one.
        let waiting = self.waiting.lock().unwrap_or_else(|e| e.into_inner());
        anyhow::ensure!(!*waiting, "This task is already waiting for an event.");
        let q = self.store.park_prompt(
            self.resume,
            prompt,
            &self.session_id,
            self.task_id.clone(),
            workspace,
            taint.unwrap_or_else(crate::agent::unknown_taint),
            self.trigger.clone(),
        )?;
        if let Ok(mut p) = self.parked.lock() {
            p.push(q.id.clone());
        }
        Ok(format!(
            "Put to the owner as question {}. This run is ending here — it resumes with \
             their answer as the next turn, so there is nothing further to do now. Use \
             your last words to say where you got to.",
            q.id
        ))
    }

    // Ordinary questions can leave the run alive to report a failed park.
    // A plan needs an explicit error, never advice to proceed without approval.
    fn unstored(e: anyhow::Error) -> String {
        format!(
            "The question could not be stored ({e:#}), so nobody will see it. Do not wait \
                 on an answer — carry on if you can, and say what you needed if you cannot."
        )
    }

    pub(crate) fn park_decision(
        &self,
        ctx: &crate::tool::ToolCtx,
        text: &str,
        options: Vec<String>,
        link: LinkDecision<'_>,
    ) -> Result<()> {
        self.park_in(ctx, Prompt::Decision(text, options, link))?;
        Ok(())
    }

    fn park_in(&self, ctx: &crate::tool::ToolCtx, prompt: Prompt<'_>) -> Result<String> {
        let note = self.record(prompt, Some(ctx.workspace.clone()), ctx.taint)?;
        ctx.cancel_run(crate::agent::CancelReason::Parked);
        Ok(note)
    }
}

#[async_trait::async_trait]
impl crate::tool::ask::Asker for ParkingAsker {
    /// The context-free path: no jail to record and no token to cancel with,
    /// so the question is stored and the run carries on. Reachable only from a
    /// caller that never routes through `ask_in`, which no front-end here does.
    async fn ask(&self, question: &str, options: &[String]) -> Option<String> {
        Some(
            self.record(Prompt::Ask(question, options.to_vec(), None), None, None)
                .unwrap_or_else(Self::unstored),
        )
    }

    async fn ask_in(
        &self,
        ctx: &crate::tool::ToolCtx,
        question: &str,
        options: &[String],
    ) -> Option<String> {
        Some(
            self.park_in(ctx, Prompt::Ask(question, options.to_vec(), None))
                .unwrap_or_else(Self::unstored),
        )
    }

    /// The one asker that keeps the goal: a parked question is the record
    /// the owner's answer completes, so the typed hypothesis is stored
    /// beside the question rather than left in its prose. The reply says
    /// it is a park, so the tool anchors nothing on the note.
    async fn ask_about(
        &self,
        ctx: &crate::tool::ToolCtx,
        question: &str,
        options: &[String],
        goal: Option<&crate::goal::GoalHypothesis>,
    ) -> Option<crate::tool::ask::Reply> {
        Some(crate::tool::ask::Reply::Parked(
            self.park_in(ctx, Prompt::Ask(question, options.to_vec(), goal))
                .unwrap_or_else(Self::unstored),
        ))
    }

    async fn ask_plan(
        &self,
        ctx: &crate::tool::ToolCtx,
        plan: &ProposedPlan,
    ) -> Result<Option<crate::tool::ask::Reply>> {
        let note = self.park_in(ctx, Prompt::Plan(plan))?;
        Ok(Some(crate::tool::ask::Reply::Parked(note)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tool::ask::Asker;
    use crate::tool::ToolCtx;

    fn store(name: &str) -> (crate::testdir::TestDir, std::sync::Arc<QuestionStore>) {
        let dir = crate::testdir::TestDir::new(&format!("questions-test-{name}"));
        let store = QuestionStore::open(dir.as_path()).unwrap();
        (dir, std::sync::Arc::new(store))
    }

    #[test]
    fn a_stored_question_arms_only_the_missing_taint_axes() {
        use serde_json::json;
        for (taint, private, untrusted) in [
            (json!({"private": true}), true, true),
            (json!({"private": false}), false, true),
            (json!({"untrusted": false}), true, false),
            (json!({}), true, true),
            (json!({"private": false, "untrusted": false}), false, false),
        ] {
            let q: Question = serde_json::from_value(json!({
                "id":"q-lamps", "status":"open", "session_id":"crates",
                "question":"Which lamps?", "asked_at":"2026-12-24", "taint":taint
            }))
            .unwrap();
            assert_eq!(q.taint, Taint { private, untrusted }, "{taint}");
        }
    }

    #[test]
    fn parking_reuses_the_owned_options() {
        let (_dir, s) = store("options");
        let options = vec!["Lamps".into(), "Crates".into()];
        let allocation = options.as_ptr();
        let q = s
            .park(
                "Which items?",
                options,
                "lamps",
                None,
                None,
                Taint::default(),
                None,
            )
            .unwrap();
        assert_eq!(q.options.as_ptr(), allocation);
    }

    #[test]
    fn a_parked_question_is_open_and_carries_its_session() {
        let (_dir, s) = store("park");
        let q = s
            .park(
                "Which address should the letter go to?",
                vec!["work".into(), "home".into()],
                "sess-1",
                Some("task-9".into()),
                Some(PathBuf::from("/w/a")),
                Taint::default(),
                None,
            )
            .unwrap();

        assert!(q.is_open());
        assert_eq!(q.session_id, "sess-1");
        assert_eq!(q.task_id.as_deref(), Some("task-9"));
        assert_eq!(s.open_items().unwrap().len(), 1);
        assert_eq!(s.get(&q.id).unwrap().options.len(), 2);
    }

    #[test]
    fn plan_answers_are_checked_before_claim_and_saved_with_exact_approval() {
        let (_dir, store) = store("plan-answers");
        let mut q = store
            .park(
                "Check lamps?",
                vec![],
                "lamps",
                None,
                None,
                Taint::default(),
                None,
            )
            .unwrap();
        let answers = vec!["Amber".to_string(), "  ".to_string()];
        assert!(q.check_plan_answers(APPROVE, Some(&answers)).is_err());
        q.kind = QuestionKind::Plan;
        q.plan = Some(serde_json::from_str(r#"{"steps":[{"text":"Sort lamps","by":"mecha"}],"questions":["Which colour?","Which size?"]}"#).unwrap());
        store.put(&q).unwrap();
        for (word, bad) in [
            ("Approve ", answers.clone()),
            (APPROVE, vec![]),
            (APPROVE, vec!["x".repeat(1001), String::new()]),
        ] {
            assert!(store
                .answer_with_plan(&q.id, word, Some(bad), |_| panic!("claimed"))
                .is_err());
            assert!(store.get(&q.id).unwrap().is_open());
        }
        let mut frozen = vec![];
        store
            .answer_with_plan(&q.id, APPROVE, Some(answers), |locked| {
                frozen = locked.resume_blocks(APPROVE);
                Ok(())
            })
            .unwrap();
        let saved = store.get(&q.id).unwrap();
        assert_eq!(saved.answer.as_deref(), Some(APPROVE));
        assert_eq!(saved.resume_blocks(APPROVE), frozen);
        assert_eq!(frozen.len(), 1);
        let text = &frozen[0];
        assert!(text.contains("approved the plan") && text.contains("without proposing another"));
        assert!(text.contains("Which colour?") && text.contains("Amber"));
        assert!(text.contains("Which size?") && text.contains("Decide it yourself"));
    }

    #[test]
    fn a_change_reaches_the_run_even_when_the_stored_plan_is_missing() {
        let (_dir, store) = store("missing-plan");
        let mut q = store
            .park(
                "Approve the plan?",
                vec![],
                "lamps",
                None,
                None,
                Taint::default(),
                None,
            )
            .unwrap();
        q.kind = QuestionKind::Plan;
        assert_eq!(
            q.resume_blocks("Use the gasket list")[1],
            "Use the gasket list"
        );
        assert_eq!(q.resume_blocks(APPROVE).len(), 1);
    }

    #[test]
    fn a_larger_stored_plan_can_be_approved_with_or_without_answers() {
        use serde_json::json;
        let (_dir, store) = store("large-plan");
        for answers in [None, Some(vec!["Blue".to_string(); 7])] {
            let mut q = store
                .park(
                    "Approve the plan?",
                    vec![],
                    "lamps",
                    None,
                    None,
                    Taint::default(),
                    None,
                )
                .unwrap();
            q.kind = QuestionKind::Plan;
            q.plan = Some(
                serde_json::from_value(json!({
                    "steps": vec![json!({"text":"Sort lamps. ".repeat(40),"by":"mecha"});16],
                    "questions": vec!["Which lamp? ".repeat(40);7]
                }))
                .unwrap(),
            );
            store.put(&q).unwrap();
            store
                .answer_with_plan(&q.id, APPROVE, answers.clone(), |_| Ok(()))
                .unwrap();
            let saved = store.get(&q.id).unwrap();
            assert_eq!(saved.answer.as_deref(), Some(APPROVE));
            assert_eq!(saved.plan.unwrap().owner_answers, answers);
        }
    }

    #[test]
    fn a_plan_from_a_newer_writer_still_lists_and_resumes() {
        let (_dir, store) = store("future-plan");
        std::fs::write(
            store.path("q-crates").unwrap(),
            r#"{"id":"q-crates","status":"open","kind":"plan","session_id":"lamps",
            "question":"A plan with 1 step waits for your approval.","options":["Approve"],
            "asked_at":"2026-12-01T00:00:00Z","plan":{"extra":true,
            "steps":[{"text":"Count crates","by":"packer","extra":1}]}}"#,
        )
        .unwrap();
        let q = store.get("q-crates").unwrap();
        assert_eq!(store.items().unwrap()[0].id, q.id);
        let plan = q.plan.unwrap();
        assert!(plan.questions.is_empty());
        assert!(plan.display().contains("1. unassigned · Count crates"));
        store.answer(&q.id, APPROVE).unwrap();
        let saved = store.get(&q.id).unwrap();
        assert_eq!(saved.session_id, "lamps");
        assert_eq!(
            saved.resume_blocks(saved.answer.as_deref().unwrap()),
            ["The owner approved the plan. Do your steps now."]
        );
    }

    #[test]
    fn dismissing_a_legacy_question_preserves_the_ask_and_never_begins_a_turn() {
        let (_dir, store) = store("dismiss");
        std::fs::write(
            store.path("q-old").unwrap(),
            r#"{"id":"q-old","status":"open","question":"Which file?",
            "session_id":"s","task_id":"task","asked_at":"2025-01-01T00:00:00Z"}"#,
        )
        .unwrap();
        // An id is one file name in the store, never a path out of it.
        for id in ["../x", "/etc/passwd", "a/b"] {
            assert!(store.path(id).is_err(), "{id}");
        }
        let old = store.open_items().unwrap().pop().unwrap();
        assert_eq!(old.resume, Resume::Background);
        assert_eq!(old.kind, QuestionKind::Ask);
        assert!(old.plan.is_none());
        assert!(old.taint.untrusted);
        assert_eq!(
            old.resume_blocks("lamps"),
            ["You asked: Which file?\n\nThe owner answers: ", "lamps"]
        );
        assert!(old.dismissed_at.is_none());
        assert!(store.dismiss("").is_err());
        let dismissed = store.dismiss("old").unwrap();
        assert!(store.open_items().unwrap().is_empty());
        assert!(store.dismiss("q-old").is_err());
        assert!(store.abandon("q-old").is_err());
        let err = store
            .answer_with("q-old", "small", |_| panic!("must never resume"))
            .unwrap_err();
        assert!(err.to_string().contains("dismissed"));
        let (items, skipped) = store.items_counting().unwrap();
        assert_eq!((items.len(), skipped), (1, 0));
        let kept = &items[0];
        assert!(kept.is_dismissed());
        assert_eq!(kept.dismissed_at, dismissed.dismissed_at);
        chrono::DateTime::parse_from_rfc3339(kept.dismissed_at.as_deref().unwrap()).unwrap();
        assert!(kept.answer.is_none() && kept.answered_at.is_none());
        assert_eq!(kept.question, old.question);
        assert_eq!(kept.asked_at, old.asked_at);
        assert_eq!(kept.task_id, old.task_id);
        assert_eq!(kept.session_id, old.session_id);
    }

    #[test]
    fn answering_records_the_words_and_closes_it_once() {
        let (_dir, s) = store("answer");
        let q = s
            .park(
                "Which one?",
                vec![],
                "sess-1",
                None,
                None,
                Taint::default(),
                None,
            )
            .unwrap();

        let answered = s.answer(&q.id, "the work address").unwrap();
        assert_eq!(answered.status, "answered");
        assert_eq!(answered.answer.as_deref(), Some("the work address"));
        assert!(answered.answered_at.is_some());
        assert!(s.open_items().unwrap().is_empty());

        // A second answer would resume a conversation that already moved on.
        assert!(s.answer(&q.id, "no, home").is_err());
    }

    /// Giving up is a decision about the question, not a reply to it. Writing
    /// a word into `answer` would put it in the owner's mouth in the
    /// transcript a resume reads back.
    #[test]
    fn abandoning_leaves_the_answer_empty() {
        let (_dir, s) = store("abandon");
        let q = s
            .park(
                "Which one?",
                vec![],
                "sess-1",
                None,
                None,
                Taint::default(),
                None,
            )
            .unwrap();
        let done = s.abandon(&q.id).unwrap();
        assert_eq!(done.status, "abandoned");
        assert!(done.answer.is_none());
        assert!(s.open_items().unwrap().is_empty());
    }

    /// The bug a live run printed: `&id[..8]` of a `Session::new_id` is the
    /// date, so two questions asked on one day abbreviate identically. Fails
    /// on the old `short`, which is why it is written against two ids from the
    /// same day rather than two arbitrary ones.
    #[test]
    fn the_short_form_is_the_tail_because_the_head_is_a_date() {
        let a = "20260826T101804-476080dd";
        let b = "20260826T134102-91ac33fe";
        assert_eq!(&a[..8], &b[..8], "the premise: same day, same prefix");
        assert_eq!(QuestionStore::short(a), "476080dd");
        assert_ne!(QuestionStore::short(a), QuestionStore::short(b));
    }

    #[test]
    fn a_question_is_found_by_its_printed_tail() {
        let (_dir, s) = store("tail");
        let q = s
            .park("a?", vec![], "sess", None, None, Taint::default(), None)
            .unwrap();
        let tail = QuestionStore::short(&q.id).to_string();
        assert_eq!(s.find(&tail).unwrap().id, q.id, "what is printed must work");
    }

    #[test]
    fn an_ambiguous_prefix_is_an_error_rather_than_a_guess() {
        let (_dir, s) = store("find");
        let a = s
            .park("a?", vec![], "sess", None, None, Taint::default(), None)
            .unwrap();
        assert!(s.find(&a.id).is_ok());
        assert!(s.find(&a.id[..8]).is_ok());
        assert!(s.find("nope").is_err());

        // Two records sharing a prefix must not resolve to whichever was read
        // first — the outbox and sessions both refuse here.
        let mut twin = a.clone();
        twin.id = format!("{}zz", a.id);
        s.put(&twin).unwrap();
        assert!(s.find(&a.id[..8]).is_err(), "ambiguous prefix must refuse");
    }

    /// The load-bearing behaviour: asking stops the run instead of waiting in
    /// it. Fails on the old shape — an `Asker` that blocks leaves the token
    /// uncancelled and the slot held.
    #[tokio::test]
    async fn asking_parks_the_question_and_stops_the_run() {
        let (_dir, s) = store("asker");
        let asker = ParkingAsker::new(std::sync::Arc::clone(&s), "sess-7", Some("task-3".into()));

        let cancel = tokio_util::sync::CancellationToken::new();
        let reason = std::sync::Arc::new(std::sync::Mutex::new(None));
        let ctx = ToolCtx {
            workspace: PathBuf::from("/w/a"),
            cancel: Some(cancel.clone()),
            cancel_reason: Some(std::sync::Arc::clone(&reason)),
            ..Default::default()
        };

        assert!(!cancel.is_cancelled());
        let answer = asker.ask_in(&ctx, "Which address?", &[]).await.unwrap();

        assert!(cancel.is_cancelled(), "the run must end, not wait");
        // And say why: the outcome records `Parked`, not the unknown-which
        // `Interrupted` a bare token cancel would leave (§3.3).
        assert_eq!(
            *reason.lock().unwrap(),
            Some(crate::agent::CancelReason::Parked),
            "a park names itself"
        );
        assert_eq!(asker.parked().len(), 1);
        let q = s.get(&asker.parked()[0]).unwrap();
        assert_eq!(q.question, "Which address?");
        assert_eq!(q.session_id, "sess-7");
        assert_eq!(q.workspace.as_deref(), Some(Path::new("/w/a")));
        // The model is told what happened, not handed a decline.
        assert!(answer.contains(&q.id));
        assert!(!answer.to_lowercase().contains("declined"));
    }

    /// §17.3: the answer mints the goal record. The typed hypothesis is kept
    /// beside the question the owner was shown, and the owner's words land
    /// next to it — a pair no reader has to recover from prose.
    #[tokio::test]
    async fn a_parked_question_keeps_the_goal_beside_the_answer() {
        let (_dir, s) = store("goal");
        let asker = ParkingAsker::new(std::sync::Arc::clone(&s), "sess-8", Some("task-4".into()));
        let ctx = ToolCtx {
            workspace: PathBuf::from("/w/a"),
            cancel: Some(tokio_util::sync::CancellationToken::new()),
            ..Default::default()
        };
        let goal = crate::goal::GoalHypothesis {
            sentence: "get Dirk's approval".into(),
            serves: Some(crate::goal::GoalRef::Task("task-4".into())),
        };
        asker
            .ask_about(
                &ctx,
                "I take the goal to be: …\n\nWhich account?",
                &[],
                Some(&goal),
            )
            .await
            .unwrap();
        let q = s.get(&asker.parked()[0]).unwrap();
        assert_eq!(q.goal.as_ref(), Some(&goal));
        assert!(
            q.question.starts_with("I take the goal to be"),
            "the owner saw one question"
        );

        let answered = s.answer(&q.id, "yes — and cc Vibha").unwrap();
        assert_eq!(
            answered.goal.as_ref(),
            Some(&goal),
            "the record survives the answer"
        );
        assert_eq!(answered.answer.as_deref(), Some("yes — and cc Vibha"));

        // The listing leads with the question, not the goal above it — two
        // questions from one run share a goal sentence and differ in what
        // they ask (found on review).
        let shown = format!("{}\n\nWhich account?", goal.render());
        asker
            .ask_about(&ctx, &shown, &[], Some(&goal))
            .await
            .unwrap();
        let q = s.get(&asker.parked()[1]).unwrap();
        assert_eq!(q.asked(), "Which account?");
        assert_eq!(q.summary(), "Which account?  (task-4)");
        assert!(
            q.question.starts_with("I take the goal"),
            "the whole text is kept"
        );
        // A goal whose rendering the question does not carry strips nothing.
        let mut odd = q.clone();
        odd.question = "Which account?".into();
        assert_eq!(odd.asked(), "Which account?");
        // And a question that *is* only the goal line is not blanked.
        odd.question = goal.render();
        assert_eq!(odd.asked(), goal.render());

        // The plain path stores no goal, and a question parked before the
        // field existed reads back with none.
        asker.ask_in(&ctx, "Which one?", &[]).await.unwrap();
        assert_eq!(s.get(&asker.parked()[2]).unwrap().goal, None);
        let raw =
            std::fs::read_to_string(s.root().join(format!("{}.json", asker.parked()[2]))).unwrap();
        assert!(
            !raw.contains("\"goal\""),
            "absent on the wire, not null: {raw}"
        );
    }

    /// §17.7 item 4's primary producer: the resume's context is seeded
    /// with the answered question's pointer and nothing else, on a clone
    /// — the caller's context is untouched — and a question with no
    /// pointer seeds nothing.
    #[test]
    fn a_resume_is_seeded_with_the_answered_questions_pointer() {
        let (_dir, s) = store("seed");
        let q = s
            .park(
                "I take the goal to be: x (serves task:t4)\n\nWhich?",
                vec![],
                "sess-9",
                Some("task-4".into()),
                None,
                Taint::default(),
                Some(crate::goal::GoalHypothesis {
                    sentence: "x".into(),
                    serves: Some(crate::goal::GoalRef::Task("t4".into())),
                }),
            )
            .unwrap();
        let answered = s.answer(&q.id, "yes").unwrap();
        let tools = ToolCtx::default();
        let seeded = seed_anchor(&tools, &answered).expect("a pointer seeds");
        assert_eq!(
            seeded.goal_track.as_ref().unwrap().snapshot(),
            (Some(crate::goal::GoalRef::Task("t4".into())), 0, 0, 0)
        );
        assert!(
            tools.goal_track.is_none(),
            "the caller's context is untouched"
        );

        let plain = s
            .park(
                "Which?",
                vec![],
                "sess-9",
                None,
                None,
                Taint::default(),
                None,
            )
            .unwrap();
        assert!(seed_anchor(&tools, &plain).is_none());
        let bare = s
            .park(
                "Which?",
                vec![],
                "sess-9",
                None,
                None,
                Taint::default(),
                Some(crate::goal::GoalHypothesis {
                    sentence: "x".into(),
                    serves: None,
                }),
            )
            .unwrap();
        assert!(
            seed_anchor(&tools, &bare).is_none(),
            "a sentence with no pointer anchors nothing"
        );
    }

    /// A question that could not be stored must not also cost the run. Nobody
    /// will see it, so ending as well would discard the work with no record of
    /// why — the opposite of the outbox's fail-closed rule, for the opposite
    /// reason.
    #[tokio::test]
    async fn a_store_that_cannot_write_leaves_the_run_alive() {
        let (dir, s) = store("broken");
        std::fs::remove_dir_all(&dir).unwrap();

        let asker = ParkingAsker::new(s, "sess-7", None);
        let cancel = tokio_util::sync::CancellationToken::new();
        let ctx = ToolCtx {
            cancel: Some(cancel.clone()),
            ..Default::default()
        };

        let answer = asker.ask_in(&ctx, "Which address?", &[]).await.unwrap();
        assert!(
            !cancel.is_cancelled(),
            "a lost question must not end the run"
        );
        assert!(asker.parked().is_empty());
        assert!(answer.contains("could not be stored"));
    }

    /// Taint is recorded **at park time** from the context, so nothing that
    /// happens between the question and the end of the run can leave it
    /// looking clean. The later stamp only sharpens it.
    #[tokio::test]
    async fn taint_is_recorded_when_the_question_is_parked() {
        let (_dir, s) = store("taint");
        let asker = ParkingAsker::new(std::sync::Arc::clone(&s), "sess-7", None);
        let ctx = ToolCtx {
            taint: Some(Taint {
                private: true,
                untrusted: true,
            }),
            ..Default::default()
        };
        asker.ask_in(&ctx, "Which address?", &[]).await.unwrap();

        let q = s.get(&asker.parked()[0]).unwrap();
        assert!(
            q.taint.private && q.taint.untrusted,
            "the warning must not depend on a stamp that may never run"
        );
    }

    /// **Unknown taint is untrusted.** A context with no snapshot is not
    /// evidence of a clean conversation, and every other unknown in this
    /// codebase reads the same way. Fails on the old behaviour, which
    /// defaulted the field and left the question recorded as clean until a
    /// post-run stamp that two `?` operators could skip.
    #[tokio::test]
    async fn a_context_with_no_taint_parks_as_untrusted() {
        let (_dir, s) = store("taint-unknown");
        let asker = ParkingAsker::new(std::sync::Arc::clone(&s), "sess-7", None);
        asker
            .ask_in(&ToolCtx::default(), "Which address?", &[])
            .await
            .unwrap();

        let q = s.get(&asker.parked()[0]).unwrap();
        assert!(q.taint.untrusted, "unknown must not read as clean");
    }

    /// The stamp merges and never replaces. Overwriting would let a clean
    /// post-run snapshot downgrade a question parked as unknown — taint only
    /// grows, and so must this.
    #[tokio::test]
    async fn the_stamp_can_only_add_taint_never_remove_it() {
        let (_dir, s) = store("taint-merge");
        let asker = ParkingAsker::new(std::sync::Arc::clone(&s), "sess-7", None);
        asker
            .ask_in(&ToolCtx::default(), "Which address?", &[])
            .await
            .unwrap();
        let id = asker.parked()[0].clone();

        asker.stamp_taint(Taint::default());
        assert!(
            s.get(&id).unwrap().taint.untrusted,
            "a clean stamp must not launder an unknown park"
        );

        // And it does still sharpen a known-clean one upward.
        let (_dir2, s2) = store("taint-merge-2");
        let a2 = ParkingAsker::new(std::sync::Arc::clone(&s2), "sess-8", None);
        let clean = ToolCtx {
            taint: Some(Taint::default()),
            ..Default::default()
        };
        a2.ask_in(&clean, "Which?", &[]).await.unwrap();
        let id2 = a2.parked()[0].clone();
        assert!(!s2.get(&id2).unwrap().taint.untrusted);
        a2.stamp_taint(Taint {
            private: false,
            untrusted: true,
        });
        assert!(s2.get(&id2).unwrap().taint.untrusted, "growth still lands");
    }

    /// The wire: a question parked before `resume` existed reads as the
    /// background resume it always was, and a value this build cannot name
    /// reads as `chat` — never a detached run with nobody there.
    #[test]
    fn a_question_without_resume_reads_as_background_and_an_unknown_one_as_chat() {
        let old = r#"{"id":"20260826T101804-476080dd","status":"open","question":"Which?",
            "session_id":"sess-1","asked_at":"2026-08-26T10:18:04Z"}"#;
        let q: Question = serde_json::from_str(old).unwrap();
        assert_eq!(q.resume, Resume::Background, "absent is the old wire");
        assert!(q.is_open());

        let with = |v: &str| -> Question {
            let mut raw: serde_json::Value = serde_json::from_str(old).unwrap();
            raw["resume"] = serde_json::json!(v);
            serde_json::from_value(raw).unwrap()
        };
        assert_eq!(with("background").resume, Resume::Background);
        assert_eq!(with("chat").resume, Resume::Chat);
        assert_eq!(
            with("in-a-meeting-room").resume,
            Resume::Chat,
            "an unknown resume must not run in the background"
        );
        // And it is written, so a reader never has to infer it.
        let raw = serde_json::to_string(&with("chat")).unwrap();
        assert!(raw.contains(r#""resume":"chat""#), "{raw}");
    }

    /// A trigger's and a woken follow-up's asker parks `chat`; the default
    /// asker, a delegation's, still parks `background`.
    #[tokio::test]
    async fn an_asker_built_to_resume_as_a_chat_parks_chat_questions() {
        let (_dir, s) = store("resume-chat");
        let chat =
            ParkingAsker::new(std::sync::Arc::clone(&s), "sess-c", None).resuming(Resume::Chat);
        let ctx = ToolCtx {
            cancel: Some(tokio_util::sync::CancellationToken::new()),
            ..Default::default()
        };
        chat.ask_in(&ctx, "Which room?", &[]).await.unwrap();
        assert_eq!(s.get(&chat.parked()[0]).unwrap().resume, Resume::Chat);

        let task = ParkingAsker::new(std::sync::Arc::clone(&s), "sess-t", Some("t".into()));
        task.ask_in(&ctx, "Which room?", &[]).await.unwrap();
        assert_eq!(s.get(&task.parked()[0]).unwrap().resume, Resume::Background);
    }

    /// A taint stamp racing an answer never writes the question back to
    /// open. Made deterministic with the store's own lock: the answer holds
    /// it while the stamp starts, so a stamp that reads before locking has
    /// read the open copy by the time the answer lands.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_taint_stamp_never_reopens_an_answered_question() {
        let (_dir, s) = store("stamp-race");
        let asker =
            ParkingAsker::new(std::sync::Arc::clone(&s), "sess-r", None).resuming(Resume::Chat);
        let ctx = ToolCtx {
            cancel: Some(tokio_util::sync::CancellationToken::new()),
            ..Default::default()
        };
        asker.ask_in(&ctx, "Which room?", &[]).await.unwrap();
        let id = asker.parked()[0].clone();

        let held = s.lock().unwrap();
        let stamper = std::thread::spawn(move || {
            asker.stamp_taint(Taint {
                private: true,
                untrusted: true,
            })
        });
        std::thread::sleep(std::time::Duration::from_millis(300));
        let mut answered = s.get(&id).unwrap();
        answered.status = ANSWERED.into();
        answered.answer = Some("the small one".into());
        s.put(&answered).unwrap();
        drop(held);
        stamper.join().unwrap();

        let q = s.get(&id).unwrap();
        assert_eq!(q.status, ANSWERED, "the stamp put back the open copy");
        assert_eq!(q.answer.as_deref(), Some("the small one"));
        assert!(q.taint.untrusted, "and the stamp still landed");
    }

    /// `answer_with` begins the resume only for an open question, and a
    /// resume that could not begin leaves it open: the second of two racing
    /// answers never starts a turn, and a failed start never costs the
    /// owner their question.
    #[test]
    fn answer_with_runs_first_only_while_open_and_a_failure_keeps_it_open() {
        let (_dir, s) = store("answer-with");
        let q = s
            .park("Which?", vec![], "sess", None, None, Taint::default(), None)
            .unwrap();
        let err = s
            .answer_with(&q.id, "the blue one", |_| anyhow::bail!("could not begin"))
            .unwrap_err();
        assert!(format!("{err:#}").contains("could not begin"));
        assert!(
            s.get(&q.id).unwrap().is_open(),
            "a failed start consumed it"
        );
        assert!(s.get(&q.id).unwrap().answer.is_none());

        let mut began = 0;
        let done = s
            .answer_with(&q.id, "the blue one", |_| {
                began += 1;
                Ok(())
            })
            .unwrap();
        assert_eq!(done.answer.as_deref(), Some("the blue one"));
        assert!(s
            .answer_with(&q.id, "no, the red one", |_| {
                began += 1;
                Ok(())
            })
            .is_err());
        assert_eq!(began, 1, "a second answer began a second resume");
    }

    #[test]
    fn items_counting_says_how_many_files_it_skipped() {
        let dir = std::env::temp_dir().join(format!("questions-count-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("20260901T000000-bad.json"), "{not json").unwrap();
        let store = QuestionStore::open(&dir).unwrap();
        let (items, skipped) = store.items_counting().unwrap();
        assert!(items.is_empty());
        assert_eq!(skipped, 1);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
