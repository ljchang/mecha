//! Durable follow-through, by reference to the stores that own the work.
//!
//! No model tool mutates this store — a model's proposed follow-up lands in
//! `crate::followup` and becomes a workflow only on the owner's accept.
//! Owner commands establish commitments and
//! completion checks; task runners record their lifecycle. Refresh observes
//! questions and deliveries without resuming a conversation or granting authority.
use crate::notification::StartedBy;
use anyhow::{ensure, Context, Result};
use chrono::{DateTime, Timelike, Utc};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
};

/// The events the web host records when it wakes a follow-up's conversation
/// (`crate::followup`), and that the tick turns into the owner's notice.
pub const FOLLOW_UP_WOKEN: &str = "follow_up_woken";
pub const FOLLOW_UP_NOT_WOKEN: &str = "follow_up_not_woken";
/// Not woken yet, for a reason the owner can change; retried each minute.
pub const FOLLOW_UP_WAITING: &str = "follow_up_waiting";
pub const FOLLOW_UP_ANSWERED: &str = "follow_up_answered";
pub const FOLLOW_UP_FAILED: &str = "follow_up_failed";
/// The woken turn parked a question to the owner and ended there; the
/// detail is the question's id (`ASSISTANT-FOLLOW-THROUGH-DESIGN.md`
/// §Unattended runs ask). Answering it in Tasks → Review resumes the
/// conversation as the owner's own turn.
pub const FOLLOW_UP_ASKED: &str = "follow_up_asked";
const QUESTION_NOTICE: &str = "Follow-up has a question for you — answer it in Tasks → Review";

/// The workflow's in-app notice was dismissed — `mecha workflow ack`, which
/// the web's "Dismiss reminder" drives. **The owner's act, recorded**: the
/// verb is the owner's, on the owner's store, and the detail is who ran it
/// as `closure::acting_actor` read it (`owner`, or the word for a run's
/// shell or an unattributable caller), so a reader counts only an `owner`
/// dismissal as the owner's. Bookkeeping, not a material event
/// ([`Workflow::acknowledge`]): it neither re-keys the notice nor clears a
/// verification. Read by the acted-on measure (`followup::measure`).
pub const NOTICE_ACKED: &str = "notice_acked";

/// Recent recovery context; transcripts retain the full conversation history.
const EVENT_HISTORY_LIMIT: usize = 128;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Check {
    /// Required bytes in an artifact, read within the recorded workspace.
    ArtifactContains { path: String, text: String },
    /// A recorded successful delivery, not merely a staged draft.
    Delivered { outbox_id: String },
    #[serde(other)]
    Unknown,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CheckResult {
    pub check: Check,
    pub passed: bool,
    pub evidence: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Event {
    pub at: DateTime<Utc>,
    pub kind: String,
    pub detail: String,
}
/// A recorded commitment: who it is owed to, where it came from, and by
/// when. **The one commitment record** (`docs/APPRAISAL-WIRING-DESIGN.md`
/// S7, ruling R12, 1f): it carries what `anticipation::Commitment` held
/// beside a draft's prediction — what the party expects and what failing it
/// costs them — so an owner stating a commitment states it here whole. Only
/// the owner's own acts write one — `mecha workflow commit`, or appraisal
/// evidence the owner authored (`anticipation::Evidence::into_record`) —
/// the module doc's rule, and §7.4's: an expectation is a recorded
/// commitment, never a claimed one.
///
/// Both absorbed fields are optional on the wire, so a row written before
/// them loads unchanged. Ruled 2026-09-25 (new writes only, no migration;
/// built as 1f-2): a new prediction's commitment is this record
/// (`anticipation::RecordedCommitment::Record`), `anticipation::Commitment`
/// stays as the legacy shape — accepted as owner input and read wherever
/// it is already on disk — and nothing is rewritten.
///
/// **The dates are optional, and an absent one means "no deadline stated"**
/// (ruling (b), 2026-09-25): a commitment an owner states through appraisal
/// evidence carries only the dates the owner wrote — none in the legacy
/// shape — and nothing machine-derived may state a "by when" for it. An
/// undated commitment is
/// never overdue ([`Commitment::overdue`]) and never due for follow-up
/// ([`Commitment::follow_up_due`]), and no reader treats the absence as a
/// time — a dash is never zero. Rows written with dates serialise
/// byte-identically: the fields keep their order and skip only when absent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Commitment {
    pub party: String,
    /// A pointer to the owner's instruction, mail thread, or other originating record.
    pub source: String,
    /// When it is owed. `None`: no deadline stated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub due_at: Option<DateTime<Utc>>,
    /// When to follow up. `None`: no follow-up scheduled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub follow_up_at: Option<DateTime<Utc>>,
    /// What the party expects, in the owner's words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expectation: Option<String>,
    /// The adverse consequence to the party of failing it, as the owner
    /// judges it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub consequence: Option<String>,
}

impl Commitment {
    /// Past its deadline at `now`. An undated commitment has no deadline to
    /// be past, so it is never overdue — the one place this is decided, so
    /// no reader can compare a missing date as if it were a time.
    pub fn overdue(&self, now: DateTime<Utc>) -> bool {
        self.due_at.is_some_and(|due| due <= now)
    }

    /// Due for its follow-up at `now`. An undated commitment has no
    /// follow-up scheduled, so it is never due for one.
    pub fn follow_up_due(&self, now: DateTime<Utc>) -> bool {
        self.follow_up_at.is_some_and(|at| at <= now)
    }
}

/// Cache of the steps Task's revision reference. A build without memory
/// preserves the link, and a reader must still authorize the reference.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StepsLink {
    pub object: String,
    pub revision: String,
    pub generation: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Workflow {
    /// Never re-arm a request, even after an intervening wait.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) reply_drafts: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wait: Option<crate::wait::Wait>,
    pub id: String,
    pub title: String,
    pub task_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory_steps: Option<StepsLink>,
    pub session_id: Option<String>,
    pub workspace: PathBuf,
    #[serde(default)]
    pub outbox_root: Option<PathBuf>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    /// Lifecycle only; successful completion is established by checks separately.
    pub state: String,
    pub runner_pid: Option<u32>,
    #[serde(default)]
    pub run_id: Option<String>,
    /// Starter of the latest task run, replaced with its run id on resume.
    #[serde(default)]
    pub started_by: StartedBy,
    #[serde(default)]
    pub depends_on: Vec<String>,
    #[serde(default)]
    pub questions: Vec<String>,
    #[serde(default)]
    pub outbox: Vec<String>,
    #[serde(default)]
    pub observed: BTreeMap<String, String>,
    #[serde(default)]
    pub checks: Vec<Check>,
    #[serde(default)]
    pub verification: Vec<CheckResult>,
    #[serde(default)]
    pub verified_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub commitment: Option<Commitment>,
    #[serde(default)]
    pub snoozed_until: Option<DateTime<Utc>>,
    #[serde(default)]
    pub events: Vec<Event>,
    /// Persists beyond the bounded event list so pruning cannot reuse notice keys.
    #[serde(default)]
    pub event_sequence: u64,
    #[serde(default)]
    pub last_notice_key: Option<String>,
    #[serde(default)]
    pub notice: Option<Notice>,
    #[serde(default)]
    pub closed_at: Option<DateTime<Utc>>,
    /// Every owner verification, oldest first — which session's work was
    /// checked and which checks failed. `verification` above is only the
    /// latest, and any material event clears it (`record`), so a failed
    /// verify used to vanish the moment the task was resumed; the appraisal
    /// reads a failure as the owner's verdict on the session that left the
    /// artifact (`APPRAISAL-WIRING-DESIGN.md` R16e). Written by
    /// [`WorkflowStore::verify`] only — the owner's `workflow verify` and
    /// `workflow close` — never by the display-time re-check `today` runs
    /// on an unsaved copy. Bounded; absent on a record from before it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub verify_history: Vec<VerifyRecord>,
    /// When the web host woke this workflow's conversation for its
    /// follow-up (`crate::followup`, design §Step 2), or decided it would
    /// not. Written before the turn starts, so a crash mid-turn never wakes
    /// it twice. Absent on every workflow that is not a follow-up's, and on
    /// one not yet due.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub woken_at: Option<DateTime<Utc>>,
    /// Who accepted the follow-up this workflow came from
    /// (`crate::followup::Acceptance`): the owner's own hand, or the
    /// owner's standing auto rule (design F7). Kept here as well as on the
    /// proposal, so the acted-on measure and the workflow card read it from
    /// the record they already hold. Absent on every workflow that is not a
    /// follow-up's, and on one accepted before the field — when the owner's
    /// own accept was the only way — which a reader leaves unrecorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accepted_by: Option<crate::followup::Acceptance>,
}
/// One owner verification, as [`Workflow::verify_history`] keeps it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct VerifyRecord {
    pub at: DateTime<Utc>,
    /// The session the workflow tracked when the check ran — whose work was
    /// checked. `None` for a workflow no run ever worked.
    #[serde(default)]
    pub session: Option<String>,
    /// How many checks ran.
    pub checks: usize,
    /// The checks that did not pass, as declared.
    #[serde(default)]
    pub failed: Vec<Check>,
}
/// How many verifications a workflow keeps.
const VERIFY_HISTORY_LIMIT: usize = 64;
/// Which way the owner disposed of a workflow.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Disposition {
    /// `workflow close`, after a passing verification: the work accepted.
    Closed,
    /// `workflow cancel`: the work abandoned.
    Cancelled,
}
/// One owner close or cancel, as [`Workflow::owner_dispositions`] reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnerDisposition {
    pub kind: Disposition,
    /// The session whose work it disposed of; `None` where the retained
    /// history cannot say.
    pub session: Option<String>,
    pub at: DateTime<Utc>,
    /// When a `workflow reopen` took it back.
    pub reopened_at: Option<DateTime<Utc>>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Notice {
    pub at: DateTime<Utc>,
    pub reason: String,
    pub urgent: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AttentionPolicy {
    #[serde(with = "timezone_serde")]
    pub timezone: chrono_tz::Tz,
    /// Local hours [start,end); equal hours disable quiet time.
    pub quiet_start: u32,
    pub quiet_end: u32,
    pub digest_hour: u32,
}
impl Default for AttentionPolicy {
    fn default() -> Self {
        Self {
            timezone: chrono_tz::UTC,
            quiet_start: 22,
            quiet_end: 8,
            digest_hour: 8,
        }
    }
}
impl AttentionPolicy {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.quiet_start < 24 && self.quiet_end < 24 && self.digest_hour < 24,
            "attention hours must be 0..23"
        );
        Ok(())
    }
    pub fn quiet(&self, now: DateTime<Utc>) -> bool {
        let h = now.with_timezone(&self.timezone).hour();
        if self.quiet_start <= self.quiet_end {
            h >= self.quiet_start && h < self.quiet_end
        } else {
            h >= self.quiet_start || h < self.quiet_end
        }
    }
}
// Source reads are shared only within one refresh. Errors are cached too; a
// subsequent refresh and every explicit completion check read the stores again.
type ReadResult<T> = std::result::Result<T, String>;
#[derive(Default)]
pub struct ObservationCache {
    outboxes: BTreeMap<PathBuf, ReadResult<Vec<crate::outbox::OutboxItem>>>,
    questions: BTreeMap<PathBuf, ReadResult<(Vec<crate::questions::Question>, usize)>>,
    deliveries: BTreeMap<(PathBuf, String), ReadResult<crate::outbox::OutboxItem>>,
    answers: BTreeMap<(PathBuf, String), ReadResult<crate::questions::Question>>,
}
impl ObservationCache {
    pub fn outbox_items(
        &mut self,
        store: &crate::outbox::OutboxStore,
    ) -> Result<&[crate::outbox::OutboxItem]> {
        let result = self
            .outboxes
            .entry(store.root().to_path_buf())
            .or_insert_with(|| store.items_strict().map_err(|e| format!("{e:#}")));
        result
            .as_ref()
            .map(Vec::as_slice)
            .map_err(|e| anyhow::anyhow!(e.clone()))
    }
    pub fn question_items(
        &mut self,
        store: &crate::questions::QuestionStore,
    ) -> Result<(&[crate::questions::Question], usize)> {
        let result = self
            .questions
            .entry(store.root().to_path_buf())
            .or_insert_with(|| store.items_counting().map_err(|e| format!("{e:#}")));
        result
            .as_ref()
            .map(|(items, skipped)| (items.as_slice(), *skipped))
            .map_err(|e| anyhow::anyhow!(e.clone()))
    }
    fn delivery(
        &mut self,
        store: &crate::outbox::OutboxStore,
        id: &str,
    ) -> Option<&crate::outbox::OutboxItem> {
        // Preserve exact lookup semantics: an unrelated corrupt draft must not
        // turn a known linked delivery into an unknown one.
        self.deliveries
            .entry((store.root().to_path_buf(), id.into()))
            .or_insert_with(|| delivery_item(store, id).map_err(|e| format!("{e:#}")))
            .as_ref()
            .ok()
    }
    fn answer(
        &mut self,
        store: &crate::questions::QuestionStore,
        id: &str,
    ) -> Option<&crate::questions::Question> {
        if id.is_empty()
            || !id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            return None;
        }
        self.answers
            .entry((store.root().to_path_buf(), id.into()))
            .or_insert_with(|| store.get(id).map_err(|e| format!("{e:#}")))
            .as_ref()
            .ok()
    }
}
impl Workflow {
    pub fn new(id: String, title: String, workspace: PathBuf, now: DateTime<Utc>) -> Self {
        Self {
            id,
            title,
            workspace,
            outbox_root: None,
            task_id: None,
            wait: None,
            reply_drafts: vec![],
            memory_steps: None,
            session_id: None,
            created_at: now,
            updated_at: now,
            state: "idle".into(),
            runner_pid: None,
            run_id: None,
            started_by: StartedBy::Unknown,
            depends_on: vec![],
            questions: vec![],
            outbox: vec![],
            observed: BTreeMap::new(),
            checks: vec![],
            verification: vec![],
            verified_at: None,
            commitment: None,
            snoozed_until: None,
            events: vec![],
            event_sequence: 0,
            last_notice_key: None,
            notice: None,
            closed_at: None,
            verify_history: vec![],
            woken_at: None,
            accepted_by: None,
        }
    }
    fn append_event(&mut self, kind: &str, detail: impl Into<String>, now: DateTime<Utc>) {
        self.updated_at = now;
        // Legacy records lack a sequence; seed it from their retained history.
        self.event_sequence = self
            .event_sequence
            .max(self.events.len() as u64)
            .saturating_add(1);
        self.events.push(Event {
            at: now,
            kind: kind.into(),
            detail: detail.into(),
        });
        if self.events.len() > EVENT_HISTORY_LIMIT {
            self.events.drain(..self.events.len() - EVENT_HISTORY_LIMIT);
        }
    }
    pub fn record(&mut self, kind: &str, detail: impl Into<String>, now: DateTime<Utc>) {
        self.append_event(kind, detail, now);
        // Every material event invalidates old verification; refresh never manufactures success.
        self.verified_at = None;
        self.verification.clear();
    }
    /// Dismiss the current notice, recording [`NOTICE_ACKED`] with who did
    /// it. `false`, and nothing recorded, when there was no notice to
    /// dismiss. Not [`Self::record`]: a dismissal changes nothing the work
    /// depends on, so verification stands, and it does not advance
    /// `event_sequence` — the notice key is built from it, and a key moved
    /// by the dismissal would raise the dismissed notice again on the next
    /// tick ([`Self::tick`] skips these events for the same reason).
    pub fn acknowledge(&mut self, by: crate::closure::Actor, now: DateTime<Utc>) -> bool {
        if self.notice.take().is_none() {
            return false;
        }
        self.updated_at = now;
        self.events.push(Event {
            at: now,
            kind: NOTICE_ACKED.into(),
            detail: by.as_str().into(),
        });
        if self.events.len() > EVENT_HISTORY_LIMIT {
            self.events.drain(..self.events.len() - EVENT_HISTORY_LIMIT);
        }
        true
    }
    pub fn question_dismissed(&self, id: &str) -> bool {
        self.observed
            .get(&format!("question:{id}"))
            .is_some_and(|s| s == crate::questions::DISMISSED)
    }

    /// Owner dispositions resolve decisions; delivery requirements are separate checks.
    pub fn actions_resolved(&self) -> bool {
        self.observed.iter().all(|(key, s)| {
            matches!(
                s.as_str(),
                "sent" | "answered" | "closed" | "rejected" | "abandoned"
            ) || (key.starts_with("question:")
                && matches!(
                    s.as_str(),
                    crate::questions::DISMISSED | crate::questions::WITHDRAWN
                ))
        })
    }
    pub fn verified(&self) -> bool {
        self.verified_at.is_some()
            && self.actions_resolved()
            && !self.checks.is_empty()
            && self.verification.len() == self.checks.len()
            && self.verification.iter().all(|c| c.passed)
    }
    /// Closed and cancelled work requires an explicit owner reopening.
    pub fn ensure_open(&self) -> Result<()> {
        ensure!(
            self.closed_at.is_none(),
            "workflow is {}; reopen with `mecha workflow reopen {}` before continuing",
            self.state,
            self.id
        );
        Ok(())
    }
    /// Owner closure retains the evidence it just checked, while sharing the
    /// bounded history and sequence bookkeeping of every other event.
    pub fn close(&mut self, now: DateTime<Utc>) -> Result<()> {
        ensure!(
            self.state != "running" && self.verified(),
            "workflow changed since verification; verify it again"
        );
        self.closed_at = Some(now);
        self.cancel_wait();
        self.state = "closed".into();
        self.notice = None;
        self.append_event(
            "owner_closed",
            "Owner closed after verification; graph task unchanged",
            now,
        );
        Ok(())
    }
    /// The owner's closes and cancels in the retained history, oldest
    /// first, each with the session whose work it disposed of and the
    /// reopen that took it back, if one did — what the appraisal signs per
    /// R16b–d. Read off the event kinds `close`, `workflow cancel` and
    /// `workflow reopen` already write; nothing new is recorded for them.
    ///
    /// The session is the one the workflow tracked at that event: the
    /// detail of the latest `started` before it (`start_task` writes the
    /// session there), or — where the retained history holds no `started`
    /// at all — `session_id`, which nothing has changed since. Where the
    /// history holds a later `started` but none before the event (the
    /// earlier ones pruned), the session is unknown and `None`, never a
    /// guess. A reopen takes back the latest disposition, and only while
    /// that one stands: `workflow reopen` does not require a closed
    /// workflow, so a second reopen — or one with nothing before it in the
    /// retained history — takes back nothing rather than reaching past the
    /// latest to an older one.
    pub fn owner_dispositions(&self) -> Vec<OwnerDisposition> {
        let any_started = self.events.iter().any(|e| e.kind == "started");
        let mut session: Option<String> = if any_started {
            None
        } else {
            self.session_id.clone()
        };
        let mut out: Vec<OwnerDisposition> = Vec::new();
        for e in &self.events {
            match e.kind.as_str() {
                // A `started` whose session was forgotten (`forget` blanks the
                // detail rather than drop the event, which would re-credit the
                // run before it) resolves to unknown, never to "".
                "started" => session = (!e.detail.is_empty()).then(|| e.detail.clone()),
                "owner_closed" | "cancelled" => out.push(OwnerDisposition {
                    kind: if e.kind == "owner_closed" {
                        Disposition::Closed
                    } else {
                        Disposition::Cancelled
                    },
                    session: session.clone(),
                    at: e.at,
                    reopened_at: None,
                }),
                "reopened" => {
                    if let Some(d) = out.last_mut().filter(|d| d.reopened_at.is_none()) {
                        d.reopened_at = Some(e.at);
                    }
                }
                _ => {}
            }
        }
        out
    }

    /// Whether this workflow ran `session`: the session it was added with,
    /// one a `started` event names, or one an owner disposition is about.
    /// Such a session left the owner a workflow to close or cancel —
    /// [`Self::owner_dispositions`] credits a disposition made while it was
    /// the `started` one to it — whatever the workflow was handed on to
    /// since, which `session_id` alone forgets (`start_task` overwrites it).
    /// History past `EVENT_HISTORY_LIMIT` is pruned, and a `started` it held
    /// is forgotten with it.
    pub fn names_session(&self, session: &str) -> bool {
        self.session_id.as_deref() == Some(session)
            || self
                .events
                .iter()
                .any(|e| e.kind == "started" && e.detail == session)
            || self
                .owner_dispositions()
                .iter()
                .any(|d| d.session.as_deref() == Some(session))
    }
    pub fn section(&self, now: DateTime<Utc>) -> &'static str {
        if self.closed_at.is_some() {
            return "closed";
        }
        if self
            .observed
            .values()
            .any(|s| s == "delivery_unknown" || s == "unreadable")
            || self.state == "interrupted"
            || self.state == "failed"
            || !matches!(
                self.state.as_str(),
                "idle" | "running" | "waiting" | "awaiting_owner" | "failed" | "interrupted"
            )
            || self.commitment.as_ref().is_some_and(|c| c.overdue(now))
        {
            return "urgent";
        }
        if self
            .observed
            .values()
            .any(|s| s == "open" || s == "pending")
        {
            return "decisions";
        }
        if self.verified() {
            "ready"
        } else {
            "waiting"
        }
    }
    /// Read a fresh snapshot, including drafts/questions left by a crashed runner.
    pub fn observe(
        &mut self,
        outbox: Option<&crate::outbox::OutboxStore>,
        questions: Option<&crate::questions::QuestionStore>,
        now: DateTime<Utc>,
    ) {
        self.observe_cached(&mut ObservationCache::default(), outbox, questions, now);
    }
    /// Share source reads across workflows in one refresh, never across requests.
    pub fn observe_cached(
        &mut self,
        cache: &mut ObservationCache,
        outbox: Option<&crate::outbox::OutboxStore>,
        questions: Option<&crate::questions::QuestionStore>,
        now: DateTime<Utc>,
    ) {
        let mut scan_errors = BTreeMap::new();
        if let Some(session) = &self.session_id {
            if let Some(store) = outbox {
                match cache.outbox_items(store) {
                    Ok(items) => {
                        for d in items
                            .iter()
                            .filter(|d| d.session_id.as_deref() == Some(session))
                        {
                            if !self.outbox.contains(&d.id) {
                                self.outbox.push(d.id.clone());
                            }
                        }
                    }
                    Err(_) => {
                        scan_errors.insert("outbox_scan".into(), "unreadable".into());
                    }
                }
            }
            if let Some(store) = questions {
                match cache.question_items(store) {
                    Ok((items, skipped)) => {
                        for q in items.iter().filter(|q| &q.session_id == session) {
                            if !self.questions.contains(&q.id) {
                                self.questions.push(q.id.clone());
                            }
                        }
                        if skipped > 0 {
                            scan_errors.insert("question_scan".into(), "unreadable".into());
                        }
                    }
                    Err(_) => {
                        scan_errors.insert("question_scan".into(), "unreadable".into());
                    }
                }
            }
        }
        if self.state == "running" && !self.runner_pid.is_some_and(crate::process_alive) {
            self.state = "interrupted".into();
            self.runner_pid = None;
            self.record(
                "interrupted",
                "Runner ended without a final record; inspect partial work before resuming",
                now,
            );
        }
        let mut observed = scan_errors;
        observed.extend(
            self.observed
                .iter()
                .filter(|(k, _)| k.starts_with("dependency:"))
                .map(|(k, v)| (k.clone(), v.clone())),
        );
        for id in &self.outbox {
            let state = outbox
                .and_then(|s| cache.delivery(s, id))
                .map(|d| {
                    if d.delivery_uncertain() {
                        "delivery_unknown".into()
                    } else {
                        d.status.clone()
                    }
                })
                .unwrap_or("unreadable".into());
            observed.insert(format!("outbox:{id}"), state);
        }
        for id in &self.questions {
            let state = questions
                .and_then(|s| cache.answer(s, id))
                .map(|q| q.status.clone())
                .unwrap_or("unreadable".into());
            observed.insert(format!("question:{id}"), state);
        }
        if observed != self.observed {
            self.observed = observed;
            if self
                .notice
                .as_ref()
                .is_some_and(|n| n.reason == QUESTION_NOTICE)
                && self
                    .events
                    .iter()
                    .rev()
                    .find(|e| e.kind == FOLLOW_UP_ASKED)
                    .is_some_and(|e| self.question_dismissed(&e.detail))
            {
                self.notice = None;
            }
            self.record(
                "source_changed",
                "Linked question or delivery state changed",
                now,
            );
        }
    }
    /// Re-read evidence at display or closure time; cached success cannot prove current state.
    pub fn check_evidence(
        &mut self,
        outbox: Option<&crate::outbox::OutboxStore>,
        now: DateTime<Utc>,
    ) -> Result<()> {
        ensure!(
            self.state != "running",
            "cannot verify while a runner may change the artifacts"
        );
        let ctx = crate::tool::ToolCtx {
            workspace: self.workspace.clone(),
            ..Default::default()
        };
        self.verification = self
            .checks
            .iter()
            .map(|check| {
                let result: Result<String> = (|| match check {
                    Check::ArtifactContains { path, text } => {
                        ensure!(
                            !text.is_empty(),
                            "empty artifact checks do not establish completion"
                        );
                        let resolved = ctx.resolve(path)?;
                        use std::os::unix::fs::OpenOptionsExt;
                        let file = OpenOptions::new()
                            .read(true)
                            .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
                            .open(&resolved)?;
                        ensure!(file.metadata()?.is_file(), "artifact is not a regular file");
                        let mut bytes = Vec::new();
                        file.take(4 * 1024 * 1024 + 1).read_to_end(&mut bytes)?;
                        ensure!(
                            bytes.len() <= 4 * 1024 * 1024,
                            "artifact exceeds verification limit"
                        );
                        ensure!(
                            String::from_utf8(bytes)?.contains(text),
                            "required content missing"
                        );
                        Ok(format!("Required content observed in {path}"))
                    }
                    Check::Delivered { outbox_id } => {
                        let d = delivery_item(outbox.context("outbox unavailable")?, outbox_id)?;
                        ensure!(
                            d.status == "sent" && !d.delivery_uncertain(),
                            "delivery not confirmed"
                        );
                        Ok(format!(
                            "Outbox {outbox_id} recorded sent at {}",
                            d.resolved_at.unwrap_or_default()
                        ))
                    }
                    Check::Unknown => anyhow::bail!("unknown completion check"),
                })();
                CheckResult {
                    check: check.clone(),
                    passed: result.is_ok(),
                    evidence: result.unwrap_or_else(|e| format!("{e:#}")),
                }
            })
            .collect();
        self.verified_at = Some(now);
        self.updated_at = now;
        Ok(())
    }
    /// Coalesced, durable in-app reminders. Never dispatches a send or wakes a model.
    pub fn tick(&mut self, policy: &AttentionPolicy, now: DateTime<Utc>) -> bool {
        if self.closed_at.is_some()
            || policy.quiet(now)
            || self.snoozed_until.is_some_and(|t| t > now)
        {
            return false;
        }
        let urgent = self.section(now) == "urgent";
        let due = self
            .commitment
            .as_ref()
            .is_some_and(|c| c.follow_up_due(now));
        // A dismissal is bookkeeping, never news: the last event and the
        // count the key falls back to are read past it (`acknowledge`).
        let material = || self.events.iter().filter(|e| e.kind != NOTICE_ACKED);
        let last = material().next_back().map(|e| e.kind.as_str());
        let changed = matches!(
            last,
            Some(
                "source_changed"
                    | "interrupted"
                    | FOLLOW_UP_ANSWERED
                    | FOLLOW_UP_FAILED
                    | FOLLOW_UP_ASKED
            )
        );
        if !due && !changed && !urgent {
            return false;
        }
        if !urgent && now.with_timezone(&policy.timezone).hour() < policy.digest_hour {
            return false;
        }
        // A changed observation can notify once more, while a static commitment gets one digest/day.
        let key = format!(
            "{}:{}:{}:{:?}",
            now.with_timezone(&policy.timezone).date_naive(),
            self.event_sequence.max(material().count() as u64),
            urgent,
            self.snoozed_until
        );
        if self.last_notice_key.as_deref() == Some(&key) {
            return false;
        }
        // The latest follow-up outcome, not the last event: the woken run's
        // staged draft is linked by `observe` as a `source_changed` after
        // the answer, and the answer is still the news (review of #897).
        let outcome = self
            .events
            .iter()
            .rev()
            // Bounded to the last day: notices come at most daily, so an
            // outcome older than that has been said, and a later change is
            // its own news (review of #897).
            .take_while(|e| e.at > now - chrono::Duration::days(1))
            .find_map(|e| match e.kind.as_str() {
                FOLLOW_UP_ASKED if self.question_dismissed(&e.detail) => {
                    Some(crate::questions::DISMISSED)
                }
                FOLLOW_UP_ANSWERED | FOLLOW_UP_FAILED | FOLLOW_UP_ASKED => Some(e.kind.as_str()),
                _ => None,
            });
        let reason = if urgent {
            "Needs attention: overdue, interrupted, or delivery uncertain"
        } else if outcome == Some(crate::questions::DISMISSED) && !due && self.actions_resolved() {
            // The owner dealt with the ask. Other open decisions still get
            // their own reminder, as do urgent and due commitments.
            return false;
        } else if outcome == Some(FOLLOW_UP_ASKED) {
            QUESTION_NOTICE
        } else if outcome == Some(FOLLOW_UP_ANSWERED) {
            "Follow-up answered — open the chat"
        } else if outcome == Some(FOLLOW_UP_FAILED) {
            "Follow-up could not run — open the workflow"
        } else if due {
            "Follow-up due"
        } else {
            "A linked question or draft changed"
        };
        self.last_notice_key = Some(key);
        self.notice = Some(Notice {
            at: now,
            reason: reason.into(),
            urgent,
        });
        true
    }
}

/// Stored links normally hold full IDs. Legacy owner-entered prefixes retain
/// their lookup behavior; a corrupt exact record fails closed without a rescan.
fn delivery_item(
    store: &crate::outbox::OutboxStore,
    id: &str,
) -> Result<crate::outbox::OutboxItem> {
    match store.item_exact(id)? {
        Some(item) => Ok(item),
        None => store.item(id),
    }
}

/// All mutations take one process-wide file lock and atomically replace a record.
/// A reader never creates a store. Corruption is an error, never an empty queue.
#[derive(Clone)]
pub struct WorkflowStore {
    pub(crate) root: PathBuf,
}
/// Cleans up early returns and unwinding while the host process stays alive.
pub struct WorkflowRun {
    root: PathBuf,
    id: String,
    run_id: String,
    started_by: StartedBy,
}
impl WorkflowRun {
    pub fn started_by(&self) -> StartedBy {
        self.started_by
    }
    pub fn run_id(&self) -> &str {
        &self.run_id
    }
}
impl Drop for WorkflowRun {
    fn drop(&mut self) {
        let store = WorkflowStore::at(self.root.clone());
        if let Err(e) = store.update(&self.id, |w| {
            if w.state == "running" && w.run_id.as_deref() == Some(&self.run_id) {
                w.state = "interrupted".into();
                w.runner_pid = None;
                w.record(
                    "interrupted",
                    "Run exited before recording its outcome; inspect partial work",
                    Utc::now(),
                );
            }
            Ok(())
        }) {
            tracing::error!("could not clear workflow runner: {e:#}");
        }
    }
}
impl WorkflowStore {
    pub fn at(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }
    pub(crate) fn forget_brief(
        &self,
        task: &str,
        item: &crate::work_brief::Item,
        home: &Path,
    ) -> Result<()> {
        if !self.path(task)?.try_exists()? {
            return Ok(());
        }
        let questions = crate::questions::QuestionStore::open(home.join("questions"))?;
        let _lock = questions.lock()?;
        self.update(task, |w| {
            if let Some(wait) = w
                .wait
                .as_mut()
                .filter(|a| item.runs.iter().any(|r| r.session_id == a.session))
            {
                wait.forget_questions(&questions)?;
                w.wait = None;
                if w.state == "waiting" {
                    w.state = "awaiting_owner".into();
                }
            }
            Ok(())
        })?;
        Ok(())
    }

    pub fn default_store() -> Result<Self> {
        Ok(Self::at(crate::work::mecha_home()?.join("workflows")))
    }
    fn path(&self, id: &str) -> Result<PathBuf> {
        ensure!(
            !id.is_empty()
                && id.len() <= 128
                && id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'),
            "invalid workflow id"
        );
        Ok(self.root.join(format!("{id}.json")))
    }
    /// A task's interpreter child holds this across setup and execution.
    /// Even a restarted serve cannot overlap a surviving child. The child takes
    /// it for itself: dropping it unlocks, whoever else has a copy.
    pub fn lock_check(&self, id: &str) -> Result<Option<crate::flock::Held>> {
        use std::os::unix::fs::OpenOptionsExt;
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .mode(0o600)
            .open(self.path(id)?.with_extension("check-lock"))?;
        match lock.try_lock() {
            Ok(()) => Ok(Some(crate::flock::Held::new(lock))),
            Err(std::fs::TryLockError::WouldBlock) => Ok(None),
            Err(std::fs::TryLockError::Error(e)) => Err(e.into()),
        }
    }

    fn lock(&self) -> Result<File> {
        use std::os::unix::{fs::OpenOptionsExt, io::AsRawFd};
        crate::create_private_dir(&self.root)?;
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .mode(0o600)
            .open(self.root.join(".lock"))?;
        // SAFETY: the owned descriptor lives as long as this writer guard.
        ensure!(
            unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) } == 0,
            "locking workflow store: {}",
            std::io::Error::last_os_error()
        );
        Ok(file)
    }
    fn write(&self, w: &Workflow) -> Result<()> {
        use std::os::unix::fs::OpenOptionsExt;
        let path = self.path(&w.id)?;
        let tmp = path.with_extension("tmp");
        let mut f = OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .mode(0o600)
            .open(&tmp)?;
        f.write_all(&serde_json::to_vec_pretty(w)?)?;
        f.sync_all()?;
        fs::rename(tmp, path)?;
        File::open(&self.root)?.sync_all()?;
        Ok(())
    }
    pub fn get(&self, id: &str) -> Result<Workflow> {
        let w: Workflow =
            serde_json::from_slice(&fs::read(self.path(id)?)?).context("reading workflow")?;
        ensure!(w.id == id, "workflow id does not match filename");
        Ok(w)
    }
    /// Every workflow, or an error naming the first that cannot be read.
    pub fn list(&self) -> Result<Vec<Workflow>> {
        let (rows, unread) = self.readable()?;
        match unread.into_iter().next() {
            Some(e) => Err(e),
            None => Ok(rows),
        }
    }
    /// The workflows that can be read, and why each other one cannot. For a
    /// pass over all of them on a timer: one bad file must not hold up the
    /// rest, and it must be said rather than skipped.
    pub fn readable(&self) -> Result<(Vec<Workflow>, Vec<anyhow::Error>)> {
        let dir = match fs::read_dir(&self.root) {
            Ok(d) => d,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok((vec![], vec![])),
            Err(e) => return Err(e.into()),
        };
        let (mut rows, mut unread) = (vec![], vec![]);
        for entry in dir {
            let path = entry?.path();
            if path.extension().and_then(|s| s.to_str()) != Some("json") {
                continue;
            }
            let read = path
                .file_stem()
                .and_then(|s| s.to_str())
                .context("invalid workflow filename")
                .and_then(|id| self.get(id));
            match read {
                Ok(w) => rows.push(w),
                Err(e) => unread.push(e.context(format!("workflow file {}", path.display()))),
            }
        }
        rows.sort_by(|a, b| a.id.cmp(&b.id));
        unread.sort_by_key(|e| e.to_string());
        Ok((rows, unread))
    }
    pub fn create(&self, w: Workflow) -> Result<Workflow> {
        let _lock = self.lock()?;
        ensure!(!self.path(&w.id)?.try_exists()?, "workflow already exists");
        self.write(&w)?;
        Ok(w)
    }
    pub fn update(
        &self,
        id: &str,
        f: impl FnOnce(&mut Workflow) -> Result<()>,
    ) -> Result<Workflow> {
        let _lock = self.lock()?;
        let mut w = self.get(id)?;
        f(&mut w)?;
        ensure!(w.id == id, "cannot rename workflow");
        self.write(&w)?;
        Ok(w)
    }
    pub fn start_task(
        &self,
        task: &str,
        title: &str,
        session: &str,
        workspace: &Path,
        started_by: StartedBy,
        now: DateTime<Utc>,
    ) -> Result<WorkflowRun> {
        self.start_task_with(task, title, session, workspace, started_by, now, |_| Ok(()))
    }

    /// Admit a delegation and prepare its opening under the same lock. A
    /// delayed wake must prove its claim again before it writes the transcript.
    #[allow(clippy::too_many_arguments)]
    pub fn start_task_with(
        &self,
        task: &str,
        title: &str,
        session: &str,
        workspace: &Path,
        started_by: StartedBy,
        now: DateTime<Utc>,
        prepare: impl FnOnce(&mut Workflow) -> Result<()>,
    ) -> Result<WorkflowRun> {
        let _lock = self.lock()?;
        let mut w = if self.path(task)?.try_exists()? {
            self.get(task)?
        } else {
            Workflow::new(task.into(), title.into(), workspace.into(), now)
        };
        ensure!(
            !w.runner_pid.is_some_and(crate::process_alive),
            "workflow already has a live runner; after confirming it has stopped, use `mecha workflow recover {task} --reason ...` to clear stale ownership"
        );
        w.ensure_open()?;
        for dependency in &w.depends_on {
            let predecessor = self.get(dependency)?;
            ensure!(
                predecessor.state == "closed" && predecessor.closed_at.is_some(),
                "dependency {dependency} must be completed first"
            );
        }
        prepare(&mut w)?;
        ensure!(w.id == task, "cannot rename workflow");
        if started_by == StartedBy::Owner {
            w.owner_acted();
            if w.wait.as_ref().is_some_and(|wait| wait.session != session) {
                w.cancel_wait();
            }
        }
        w.task_id = Some(task.into());
        w.session_id = Some(session.into());
        w.workspace = workspace.into();
        w.state = "running".into();
        w.runner_pid = Some(std::process::id());
        let run_id = uuid::Uuid::new_v4().to_string();
        w.run_id = Some(run_id.clone());
        w.started_by = started_by;
        w.record("started", session, now);
        self.write(&w)?;
        Ok(WorkflowRun {
            root: self.root.clone(),
            id: task.into(),
            run_id,
            started_by,
        })
    }
    pub fn finish_task(
        &self,
        id: &str,
        run_id: &str,
        failed: bool,
        drafts: Vec<String>,
        questions: Vec<String>,
        now: DateTime<Utc>,
    ) -> Result<Workflow> {
        self.update(id, |w| {
            ensure!(
                w.state == "running" && w.run_id.as_deref() == Some(run_id),
                "workflow run was superseded; its outcome cannot overwrite current work"
            );
            w.state = if w.waiting() {
                "waiting"
            } else if failed {
                "failed"
            } else {
                "awaiting_owner"
            }
            .into();
            w.runner_pid = None;
            for id in drafts {
                if !w.outbox.contains(&id) {
                    w.outbox.push(id);
                }
            }
            for id in questions {
                if !w.questions.contains(&id) {
                    w.questions.push(id);
                }
            }
            w.record(
                if failed { "failed" } else { "run_finished" },
                "Review recorded artifacts and linked actions",
                now,
            );
            Ok(())
        })
    }
    /// Owner assertion that the previous runner stopped. Does not stop a process,
    /// discard partial effects, reconcile deliveries, or grant permission to send.
    pub fn recover(&self, id: &str, reason: &str, now: DateTime<Utc>) -> Result<Workflow> {
        ensure!(
            !reason.trim().is_empty(),
            "record why the previous runner is known to have stopped"
        );
        self.update(id, |w| {
            ensure!(w.closed_at.is_none(), "workflow is closed; reopen it first");
            let detail = format!(
                "Owner confirmed previous runner stopped (pid {:?}, run {:?}): {}",
                w.runner_pid, w.run_id, reason
            );
            w.runner_pid = None;
            w.run_id = None;
            w.state = "interrupted".into();
            w.record("owner_recovered", detail, now);
            Ok(())
        })
    }
    /// Observe the owning stores. References missing or unreadable stay explicitly unknown.
    pub fn refresh(
        &self,
        id: &str,
        outbox: Option<&crate::outbox::OutboxStore>,
        questions: Option<&crate::questions::QuestionStore>,
        now: DateTime<Utc>,
    ) -> Result<Workflow> {
        self.refresh_cached(id, &mut ObservationCache::default(), outbox, questions, now)
    }
    pub fn refresh_cached(
        &self,
        id: &str,
        cache: &mut ObservationCache,
        outbox: Option<&crate::outbox::OutboxStore>,
        questions: Option<&crate::questions::QuestionStore>,
        now: DateTime<Utc>,
    ) -> Result<Workflow> {
        self.update(id, |w| {
            w.observe_cached(cache, outbox, questions, now);
            self.observe_dependencies(w, now);
            Ok(())
        })
    }
    pub fn verify(
        &self,
        id: &str,
        outbox: Option<&crate::outbox::OutboxStore>,
        now: DateTime<Utc>,
    ) -> Result<Workflow> {
        self.update(id, |w| {
            w.check_evidence(outbox, now)?;
            w.verify_history.push(VerifyRecord {
                at: now,
                session: w.session_id.clone(),
                checks: w.verification.len(),
                failed: w
                    .verification
                    .iter()
                    .filter(|c| !c.passed)
                    .map(|c| c.check.clone())
                    .collect(),
            });
            if w.verify_history.len() > VERIFY_HISTORY_LIMIT {
                let excess = w.verify_history.len() - VERIFY_HISTORY_LIMIT;
                w.verify_history.drain(..excess);
            }
            Ok(())
        })
    }
    /// Link existing workflows without duplicating the task board. Cycles are rejected.
    pub fn depend(&self, id: &str, dependency: &str, now: DateTime<Utc>) -> Result<Workflow> {
        self.update(id, |w| {
            let mut todo = vec![dependency.to_string()];
            let mut seen = std::collections::BTreeSet::new();
            while let Some(next) = todo.pop() {
                ensure!(next != id, "workflow dependencies would form a cycle");
                if seen.insert(next.clone()) {
                    todo.extend(self.get(&next)?.depends_on);
                }
            }
            if !w.depends_on.iter().any(|d| d == dependency) {
                w.depends_on.push(dependency.into());
                w.record("dependency_added", dependency, now);
            }
            Ok(())
        })
    }
    pub fn observe_dependencies(&self, w: &mut Workflow, now: DateTime<Utc>) {
        let old = w.observed.clone();
        w.observed.retain(|k, _| !k.starts_with("dependency:"));
        for id in &w.depends_on {
            let state = match self.get(id) {
                Ok(d) if d.state == "closed" && d.closed_at.is_some() => "closed",
                Ok(_) => "waiting",
                Err(_) => "unreadable",
            };
            w.observed.insert(format!("dependency:{id}"), state.into());
        }
        if old != w.observed {
            w.record("source_changed", "Workflow dependency state changed", now);
        }
    }
    /// The owner's attention policy **as written**, or `None` when no file
    /// says anything — the situation brief's reader. [`policy`](Self::policy)
    /// answers a missing file with the default (22–08, UTC), which is right
    /// for a digest that must fire somewhere and wrong for a record of
    /// whether it is inside *the owner's* quiet hours: nobody set those.
    pub fn policy_if_set(&self) -> Result<Option<AttentionPolicy>> {
        // One read, not a check then a read: a file gone between the two
        // would come back as the default reported as the owner's (found on
        // review).
        let text = match fs::read_to_string(self.root.join("attention.toml")) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        let policy: AttentionPolicy = toml::from_str(&text)?;
        policy.validate()?;
        Ok(Some(policy))
    }
    pub fn policy(&self) -> Result<AttentionPolicy> {
        let path = self.root.join("attention.toml");
        let policy = match fs::read_to_string(path) {
            Ok(s) => toml::from_str(&s)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => AttentionPolicy::default(),
            Err(e) => return Err(e.into()),
        };
        policy.validate()?;
        Ok(policy)
    }
    pub fn set_policy(&self, policy: &AttentionPolicy) -> Result<()> {
        use std::os::unix::fs::OpenOptionsExt;
        policy.validate()?;
        let _lock = self.lock()?;
        let tmp = self.root.join("attention.tmp");
        let mut f = OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .mode(0o600)
            .open(&tmp)?;
        f.write_all(toml::to_string_pretty(policy)?.as_bytes())?;
        f.sync_all()?;
        fs::rename(tmp, self.root.join("attention.toml"))?;
        File::open(&self.root)?.sync_all()?;
        Ok(())
    }
}

mod timezone_serde {
    use serde::{Deserialize, Deserializer, Serializer};
    pub fn serialize<S: Serializer>(tz: &chrono_tz::Tz, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(tz.name())
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<chrono_tz::Tz, D::Error> {
        String::deserialize(d)?
            .parse()
            .map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::outbox::{OutboxKind, OutboxStore, Provenance};
    struct Home(PathBuf);
    impl Home {
        fn new() -> Self {
            let p = std::env::temp_dir().join(format!("mecha-workflow-{}", uuid::Uuid::new_v4()));
            fs::create_dir_all(&p).unwrap();
            Self(p)
        }
        fn store(&self) -> WorkflowStore {
            WorkflowStore::at(self.0.join("workflows"))
        }
        fn workflow(&self) -> Workflow {
            Workflow::new(
                "flow-one".into(),
                "Prepare the grant reply".into(),
                self.0.clone(),
                at("2026-09-08T12:00:00Z"),
            )
        }
    }
    impl Drop for Home {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    fn at(s: &str) -> DateTime<Utc> {
        s.parse().unwrap()
    }
    #[test]
    fn memory_steps_round_trip_with_old_and_new_workflow_files() -> Result<()> {
        let h = Home::new();
        let store = h.store();
        let w = Workflow::new("task-lamps".into(), "Lamps".into(), h.0.clone(), Utc::now());
        store.create(w)?;
        let path = store.path("task-lamps")?;
        let old = fs::read(&path)?;
        assert!(serde_json::from_slice::<serde_json::Value>(&old)?
            .get("memory_steps")
            .is_none());
        let mut w = store.get("task-lamps")?;
        assert_eq!(w.memory_steps, None);
        assert_eq!(serde_json::to_vec_pretty(&w)?, old);

        let link = StepsLink {
            object: uuid::Uuid::new_v4().to_string(),
            revision: uuid::Uuid::new_v4().to_string(),
            generation: 2,
        };
        w.memory_steps = Some(link.clone());
        store.write(&w)?;
        let linked = fs::read(&path)?;
        assert_eq!(store.get(&w.id)?.memory_steps.as_ref(), Some(&link));
        let mut newer: serde_json::Value = serde_json::from_slice(&linked)?;
        newer["memory_steps"]["extra"] = serde_json::json!("gaskets");
        fs::write(&path, serde_json::to_vec(&newer)?)?;
        let loaded = store.get(&w.id)?;
        assert_eq!(loaded.memory_steps, Some(link));
        assert_eq!(serde_json::to_vec_pretty(&loaded)?, linked);
        Ok(())
    }
    #[test]
    fn rejected_draft_does_not_block_its_delivered_replacement_or_count_as_delivery() {
        let h = Home::new();
        let out = OutboxStore::open(h.0.join("outbox")).unwrap();
        let stage = |body: &str| {
            out.stage(
                "mail_reply",
                OutboxKind::Message,
                serde_json::json!({"body_markdown": body}),
                Default::default(),
                Provenance::default(),
            )
            .unwrap()
        };
        let rejected = stage("wrong tone");
        let replacement = stage("corrected reply");
        let _lock = out.lock().unwrap();
        out.resolve(
            &rejected.id,
            "rejected",
            Some("replace this draft".into()),
            crate::closure::Actor::Owner,
        )
        .unwrap();
        let mut w = h.workflow();
        w.outbox = vec![rejected.id.clone(), replacement.id.clone()];
        fs::write(h.0.join("reply.md"), "corrected reply").unwrap();
        w.checks = vec![
            Check::ArtifactContains {
                path: "reply.md".into(),
                text: "corrected reply".into(),
            },
            Check::Delivered {
                outbox_id: replacement.id.clone(),
            },
        ];
        let now = at("2026-09-08T13:00:00Z");
        w.observe(Some(&out), None, now);
        w.check_evidence(Some(&out), now).unwrap();
        assert!(!w.verified(), "a pending replacement is unresolved");
        out.begin_delivery(&replacement.id).unwrap();
        w.observe(Some(&out), None, now);
        w.check_evidence(Some(&out), now).unwrap();
        assert!(!w.verified(), "an uncertain replacement is unresolved");
        out.resolve(&replacement.id, "sent", None, crate::closure::Actor::Owner)
            .unwrap();
        w.observe(Some(&out), None, now);
        w.check_evidence(Some(&out), now).unwrap();
        assert!(
            w.verified(),
            "the rejected draft must not poison completed work"
        );
        w.observed
            .insert("question:declined".into(), "abandoned".into());
        assert!(
            w.verified(),
            "an owner-declined question is a resolved decision"
        );
        w.checks.push(Check::Delivered {
            outbox_id: rejected.id,
        });
        w.check_evidence(Some(&out), now).unwrap();
        assert!(
            !w.verified(),
            "rejection cannot satisfy an explicit delivery check"
        );
    }

    /// A woken follow-up's answer reaches the owner as its own notice,
    /// through the coalesced path: held during quiet hours, said once after.
    #[test]
    fn a_woken_follow_up_s_answer_is_its_own_notice_and_waits_out_quiet_hours() {
        let policy = AttentionPolicy {
            timezone: chrono_tz::UTC,
            ..Default::default()
        };
        let noon: DateTime<Utc> = "2026-11-18T12:00:00Z".parse().unwrap();
        let night: DateTime<Utc> = "2026-11-18T23:00:00Z".parse().unwrap();
        let mut w = Workflow::new(
            "followup-x".into(),
            "Follow-up: x".into(),
            "/tmp".into(),
            noon,
        );
        w.record(FOLLOW_UP_ANSWERED, "sess-a", night);
        assert!(!w.tick(&policy, night), "quiet hours hold it");
        assert!(w.tick(&policy, noon + chrono::Duration::days(1)));
        assert_eq!(
            w.notice.as_ref().map(|n| n.reason.as_str()),
            Some("Follow-up answered — open the chat")
        );
        assert!(
            !w.tick(&policy, noon + chrono::Duration::days(1)),
            "said once, not every tick"
        );
        // The woken run's staged draft lands as a source change after the
        // answer; the notice still says the follow-up was answered.
        let later = noon + chrono::Duration::days(2);
        w.record(FOLLOW_UP_ANSWERED, "sess-b", later);
        w.record("source_changed", "a draft was staged", later);
        assert!(w.tick(&policy, later));
        assert_eq!(
            w.notice.as_ref().map(|n| n.reason.as_str()),
            Some("Follow-up answered — open the chat")
        );
        w.record(
            FOLLOW_UP_FAILED,
            "no seat",
            noon + chrono::Duration::days(1),
        );
        assert!(w.tick(&policy, noon + chrono::Duration::days(1)));
        assert_eq!(
            w.notice.as_ref().map(|n| n.reason.as_str()),
            Some("Follow-up could not run — open the workflow")
        );
        // A week on, the outcome has been said: a later change is its own
        // news, not "Follow-up answered" again.
        let week = noon + chrono::Duration::days(9);
        w.record("source_changed", "the owner released the draft", week);
        assert!(w.tick(&policy, week));
        assert_eq!(
            w.notice.as_ref().map(|n| n.reason.as_str()),
            Some("A linked question or draft changed")
        );
    }

    /// A woken follow-up that parked a question is its own notice: the
    /// owner is told there is a question waiting, through the same
    /// coalesced, quiet-hours path — not that the follow-up was answered.
    #[test]
    fn a_woken_follow_up_s_question_is_its_own_notice() {
        let policy = AttentionPolicy {
            timezone: chrono_tz::UTC,
            ..Default::default()
        };
        let noon: DateTime<Utc> = "2026-11-18T12:00:00Z".parse().unwrap();
        let night: DateTime<Utc> = "2026-11-18T23:00:00Z".parse().unwrap();
        let mut w = Workflow::new(
            "followup-y".into(),
            "Follow-up: y".into(),
            "/tmp".into(),
            noon,
        );
        w.record(FOLLOW_UP_WOKEN, "sess-a", night);
        let h = Home::new();
        let store = crate::questions::QuestionStore::open(h.0.join("questions")).unwrap();
        let ask = || {
            store
                .park(
                    "Which file?",
                    vec![],
                    "sess-a",
                    None,
                    None,
                    Default::default(),
                    None,
                )
                .unwrap()
        };
        let q = ask();
        w.session_id = Some("sess-a".into());
        w.record(FOLLOW_UP_ASKED, &q.id, night);
        w.observe(None, Some(&store), night);
        assert!(!w.actions_resolved());
        assert!(!w.tick(&policy, night), "quiet hours hold it");
        assert!(w.tick(&policy, noon + chrono::Duration::days(1)));
        assert_eq!(
            w.notice.as_ref().map(|n| n.reason.as_str()),
            Some("Follow-up has a question for you — answer it in Tasks → Review")
        );
        let now = noon + chrono::Duration::days(1);
        store.dismiss(&q.id).unwrap();
        w.observe(None, Some(&store), now);
        assert!(w.actions_resolved());
        assert!(w.notice.is_none());
        assert!(!w.tick(&policy, now));
        ask();
        w.observe(None, Some(&store), now);
        assert!(w.tick(&policy, now));
        assert_ne!(w.notice.unwrap().reason, QUESTION_NOTICE);
    }

    /// A dismissal is recorded with who made it, and stays dismissed: it is
    /// not news, so the next tick that day does not raise the same notice
    /// again, and it leaves verification standing.
    #[test]
    fn a_dismissal_is_recorded_and_does_not_raise_the_notice_again() {
        let policy = AttentionPolicy::default();
        let noon = at("2026-11-18T12:00:00Z");
        let mut w = Workflow::new(
            "followup-x".into(),
            "Follow-up: x".into(),
            "/tmp".into(),
            noon,
        );
        assert!(
            !w.acknowledge(crate::closure::Actor::Owner, noon),
            "nothing to dismiss, nothing recorded"
        );
        assert!(w.events.is_empty());
        w.record(FOLLOW_UP_ANSWERED, "sess-a", noon);
        assert!(w.tick(&policy, noon));
        w.verified_at = Some(noon);
        let sequence = w.event_sequence;
        let later = noon + chrono::Duration::hours(1);
        assert!(w.acknowledge(crate::closure::Actor::Owner, later));
        assert!(w.notice.is_none());
        let e = w.events.last().unwrap();
        assert_eq!(
            (e.kind.as_str(), e.detail.as_str(), e.at),
            (NOTICE_ACKED, "owner", later)
        );
        assert!(
            !w.tick(&policy, later + chrono::Duration::hours(1)),
            "dismissed stays dismissed that day"
        );
        assert!(w.notice.is_none());
        assert_eq!(w.event_sequence, sequence);
        assert_eq!(w.verified_at, Some(noon), "a dismissal is not material");
        // A real change after it is still news.
        w.record("source_changed", "a draft was staged", later);
        assert!(w.tick(&policy, later + chrono::Duration::hours(2)));
    }

    #[test]
    fn event_history_is_bounded_without_suppressing_new_notices_after_restart() {
        let h = Home::new();
        let mut w = h.workflow();
        let now = at("2026-09-08T13:00:00Z");
        for i in 0..256 {
            w.record("source_changed", i.to_string(), now);
        }
        assert_eq!(w.events.len(), 128);
        assert_eq!(w.events.first().unwrap().detail, "128");
        assert_eq!(w.events.last().unwrap().detail, "255");
        assert!(w.tick(&AttentionPolicy::default(), now));
        let first_key = w.last_notice_key.clone();
        h.store().create(w).unwrap();
        let mut restored = h.store().get("flow-one").unwrap();
        assert!(!restored.tick(&AttentionPolicy::default(), now));
        restored.record("source_changed", "another change", now);
        assert_eq!(restored.events.len(), 128);
        assert!(restored.tick(&AttentionPolicy::default(), now));
        assert_ne!(restored.last_notice_key, first_key);
        fs::write(h.0.join("done.txt"), "finished").unwrap();
        restored.checks.push(Check::ArtifactContains {
            path: "done.txt".into(),
            text: "finished".into(),
        });
        restored.check_evidence(None, now).unwrap();
        let sequence = restored.event_sequence;
        restored.close(now).unwrap();
        assert!(
            restored.verified(),
            "owner closure retains checked evidence"
        );
        assert_eq!(restored.events.len(), 128);
        assert_eq!(restored.event_sequence, sequence + 1);
    }

    #[test]
    fn a_multi_day_workflow_requires_real_artifacts_and_delivery_after_restart() {
        let h = Home::new();
        let out = OutboxStore::open(h.0.join("outbox")).unwrap();
        let draft = out
            .stage(
                "mail_reply",
                OutboxKind::Message,
                serde_json::json!({"thread_id":"t-aurora", "body_markdown":"Thursday at 3pm"}),
                Default::default(),
                Provenance::default(),
            )
            .unwrap();
        let mut w = h.workflow();
        w.outbox.push(draft.id.clone());
        w.checks = vec![
            Check::ArtifactContains {
                path: "reply.md".into(),
                text: "tracked changes".into(),
            },
            Check::Delivered {
                outbox_id: draft.id.clone(),
            },
        ];
        h.store().create(w).unwrap();
        let now = at("2026-09-08T13:00:00Z");
        assert!(!h
            .store()
            .verify("flow-one", Some(&out), now)
            .unwrap()
            .verified());
        fs::write(h.0.join("reply.md"), "Please bring the tracked changes.").unwrap();
        assert!(
            !h.store()
                .verify("flow-one", Some(&out), now)
                .unwrap()
                .verified(),
            "staging isn't delivery"
        );
        {
            let _lock = out.lock().unwrap();
            out.begin_delivery(&draft.id).unwrap();
        }
        let later = at("2026-09-09T13:00:00Z");
        let restarted = h.store();
        assert!(
            !restarted
                .verify("flow-one", Some(&out), later)
                .unwrap()
                .verified(),
            "unknown delivery isn't success"
        );
        assert_eq!(
            restarted
                .refresh("flow-one", Some(&out), None, later)
                .unwrap()
                .section(later),
            "urgent"
        );
        {
            let _lock = out.lock().unwrap();
            out.reconcile_delivery(
                &draft.id,
                crate::outbox::DeliveryOutcome::Delivered,
                "destination message m-123",
                crate::closure::Actor::Owner,
            )
            .unwrap();
        }
        restarted
            .refresh("flow-one", Some(&out), None, later)
            .unwrap();
        assert!(restarted
            .verify("flow-one", Some(&out), later)
            .unwrap()
            .verified());
        fs::write(h.0.join("reply.md"), "wrong artifact").unwrap();
        assert!(
            !restarted
                .verify("flow-one", Some(&out), later)
                .unwrap()
                .verified(),
            "a previous pass cannot stand in for current evidence"
        );
    }
    #[test]
    fn a_crash_recovers_partial_drafts_and_never_looks_complete() {
        let h = Home::new();
        let now = at("2026-09-08T12:00:00Z");
        let mut w = h.workflow();
        w.session_id = Some("session-one".into());
        w.state = "running".into();
        w.runner_pid = Some(u32::MAX);
        h.store().create(w).unwrap();
        let out = OutboxStore::open(h.0.join("outbox")).unwrap();
        let draft = out
            .stage(
                "mail_reply",
                OutboxKind::Message,
                serde_json::json!({}),
                Default::default(),
                Provenance {
                    anticipation: None,
                    session_id: Some("session-one".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        let recovered = h
            .store()
            .refresh("flow-one", Some(&out), None, now)
            .unwrap();
        assert_eq!(recovered.state, "interrupted");
        assert_eq!(recovered.outbox, vec![draft.id]);
        assert_eq!(recovered.section(now), "urgent");
        assert!(!recovered.verified());
        let count = recovered.events.len();
        assert_eq!(
            h.store()
                .refresh("flow-one", Some(&out), None, now)
                .unwrap()
                .events
                .len(),
            count,
            "unchanged polls must not invent events"
        );
    }
    #[test]
    fn quiet_hours_snooze_dedup_and_overdue_escalation_survive_restart() {
        let h = Home::new();
        let mut w = h.workflow();
        w.commitment = Some(Commitment {
            party: "Priya".into(),
            source: "owner instruction".into(),
            follow_up_at: Some(at("2026-09-08T20:00:00Z")),
            due_at: Some(at("2026-09-10T12:00:00Z")),
            expectation: None,
            consequence: None,
        });
        let policy = AttentionPolicy {
            timezone: chrono_tz::America::New_York,
            ..Default::default()
        };
        assert!(
            !w.tick(&policy, at("2026-09-09T02:00:00Z")),
            "22:00 local is quiet"
        );
        assert!(w.tick(&policy, at("2026-09-09T12:00:00Z")), "08:00 digest");
        h.store().create(w).unwrap();
        let mut w = h.store().get("flow-one").unwrap();
        assert!(
            !w.tick(&policy, at("2026-09-09T15:00:00Z")),
            "same daily digest is deduplicated after restart"
        );
        w.snoozed_until = Some(at("2026-09-10T14:00:00Z"));
        assert!(!w.tick(&policy, at("2026-09-10T13:00:00Z")));
        assert_eq!(
            w.section(at("2026-09-10T13:00:00Z")),
            "urgent",
            "snoozing reminders does not hide an overdue commitment"
        );
        assert!(w.tick(&policy, at("2026-09-10T14:00:00Z")));
        assert!(w.notice.unwrap().urgent);
        assert!(
            policy.quiet(at("2026-11-01T05:30:00Z")) && policy.quiet(at("2026-11-01T06:30:00Z")),
            "both repeated DST hours stay quiet"
        );
    }
    #[test]
    fn checks_fail_closed_for_missing_sources_unknown_variants_and_path_escape() {
        let h = Home::new();
        let mut w = h.workflow();
        let now = at("2026-09-08T12:00:00Z");
        assert!(!w.verified());
        w.outbox.push("missing".into());
        w.checks
            .push(serde_json::from_value(serde_json::json!({"kind":"future_check"})).unwrap());
        w.checks.push(Check::ArtifactContains {
            path: "../secret".into(),
            text: "secret".into(),
        });
        h.store().create(w).unwrap();
        h.store().refresh("flow-one", None, None, now).unwrap();
        let result = h.store().verify("flow-one", None, now).unwrap();
        assert!(!result.verified());
        assert!(result.verification.iter().all(|r| !r.passed));
        assert_eq!(result.section(now), "urgent");
        assert!(h.store().get("../outside").is_err());
        fs::write(h.0.join("workflows/corrupt.json"), "{").unwrap();
        assert!(h.store().list().is_err());
    }
    #[test]
    fn owner_recovery_clears_stale_ownership_without_accepting_a_superseded_finish() {
        let h = Home::new();
        let store = h.store();
        let now = at("2026-09-08T13:00:00Z");
        let old = store
            .start_task("flow-one", "work", "old", &h.0, StartedBy::Owner, now)
            .unwrap();
        assert!(store
            .start_task("flow-one", "work", "new", &h.0, StartedBy::Owner, now)
            .is_err());
        // Model the owner's recovery of a recorded PID that now belongs to
        // another process. The old identity must never finish the new run.
        assert!(store.recover("flow-one", " ", now).is_err());
        store
            .recover("flow-one", "Host rebooted; old runner is gone", now)
            .unwrap();
        let recovered = store.get("flow-one").unwrap();
        assert!(recovered.runner_pid.is_none() && recovered.run_id.is_none());
        assert_eq!(recovered.state, "interrupted");
        let fresh = store
            .start_task("flow-one", "work", "new", &h.0, StartedBy::Owner, now)
            .unwrap();
        assert!(
            store
                .finish_task("flow-one", old.run_id(), false, vec![], vec![], now)
                .is_err(),
            "a superseded runner must not overwrite the replacement run"
        );
        drop(old);
        assert_eq!(store.get("flow-one").unwrap().state, "running");
        store
            .finish_task("flow-one", fresh.run_id(), false, vec![], vec![], now)
            .unwrap();
        drop(fresh);
        assert_eq!(store.get("flow-one").unwrap().state, "awaiting_owner");
    }

    #[test]
    fn workflows_in_one_refresh_share_a_snapshot_and_the_next_refresh_rereads() {
        let h = Home::new();
        let out = OutboxStore::open(h.0.join("outbox")).unwrap();
        let draft = out
            .stage(
                "mail_reply",
                OutboxKind::Message,
                serde_json::json!({"body_markdown":"draft"}),
                Default::default(),
                Provenance::default(),
            )
            .unwrap();
        let now = at("2026-09-08T13:00:00Z");
        let mut first = h.workflow();
        first.outbox.push(draft.id.clone());
        let mut second = first.clone();
        let mut cache = ObservationCache::default();
        let questions = crate::questions::QuestionStore::open(h.0.join("questions")).unwrap();
        assert_eq!(cache.outbox_items(&out).unwrap().len(), 1);
        assert_eq!(cache.question_items(&questions).unwrap().1, 0);
        first.observe_cached(&mut cache, Some(&out), None, now);
        fs::write(out.root().join(format!("{}.json", draft.id)), "{").unwrap();
        fs::write(questions.root().join("broken.json"), "{").unwrap();
        second.observe_cached(&mut cache, Some(&out), None, now);
        assert_eq!(cache.outbox_items(&out).unwrap().len(), 1);
        assert_eq!(cache.question_items(&questions).unwrap().1, 0);
        let mut fresh = ObservationCache::default();
        assert!(fresh.outbox_items(&out).is_err());
        assert_eq!(fresh.question_items(&questions).unwrap().1, 1);
        // A failed scan also remains failed for this refresh after a repair.
        fs::remove_file(out.root().join(format!("{}.json", draft.id))).unwrap();
        assert!(fresh.outbox_items(&out).is_err());
        let key = format!("outbox:{}", draft.id);
        assert_eq!(
            second.observed[&key], "pending",
            "the second workflow must use the same read snapshot"
        );
        second.observe(Some(&out), None, now);
        assert_eq!(
            second.observed[&key], "unreadable",
            "a new refresh must reread and fail closed on corruption"
        );
    }

    #[test]
    fn concurrent_writers_preserve_every_event() {
        let h = Home::new();
        h.store().create(h.workflow()).unwrap();
        std::thread::scope(|scope| {
            for i in 0..8 {
                let store = h.store();
                scope.spawn(move || {
                    store
                        .update("flow-one", |w| {
                            w.record("owner_note", i.to_string(), Utc::now());
                            Ok(())
                        })
                        .unwrap();
                });
            }
        });
        assert_eq!(h.store().get("flow-one").unwrap().events.len(), 8);
    }

    /// The one commitment record (S7, R12) absorbed the anticipation
    /// commitment's expectation and consequence; both commitment shapes
    /// already on disk still load. A workflow row written before the fields
    /// reads them as absent and writes back byte-identical, and a draft
    /// prediction's `{beneficiary, expectation, consequence}` still loads
    /// through the owner-evidence reader it was recorded under.
    #[test]
    fn both_recorded_commitment_shapes_still_load_and_the_absorbed_fields_round_trip() {
        let old = r#"{"party":"the reading group","source":"owner instruction","due_at":"2026-09-10T12:00:00Z","follow_up_at":"2026-09-08T20:00:00Z"}"#;
        let c: Commitment = serde_json::from_str(old).unwrap();
        assert_eq!(
            (c.expectation.as_deref(), c.consequence.as_deref()),
            (None, None)
        );
        let rewritten: serde_json::Value = serde_json::to_value(&c).unwrap();
        assert_eq!(
            rewritten,
            serde_json::from_str::<serde_json::Value>(old).unwrap()
        );

        let whole = Commitment {
            expectation: Some("the agenda before Friday".into()),
            consequence: Some("the group meets unprepared".into()),
            ..c
        };
        let back: Commitment =
            serde_json::from_str(&serde_json::to_string(&whole).unwrap()).unwrap();
        assert_eq!(back.expectation, whole.expectation);
        assert_eq!(back.consequence, whole.consequence);

        let evidence: crate::anticipation::Evidence = serde_json::from_str(
            r#"{"goal":"task:agenda","commitment":{"beneficiary":"the reading group","expectation":"the agenda before Friday","consequence":"the group meets unprepared"}}"#,
        )
        .unwrap();
        let Some(crate::anticipation::RecordedCommitment::Legacy(recorded)) = evidence.commitment
        else {
            panic!("the old shape reads as the legacy commitment");
        };
        assert_eq!(recorded.beneficiary, "the reading group");
        assert_eq!(recorded.expectation, "the agenda before Friday");
    }

    /// A row the store wrote with dates, before they were optional, reads
    /// and writes back byte-identical through the store's own serialiser
    /// (ruling (b): nothing on disk is rewritten into another shape).
    #[test]
    fn a_dated_row_written_before_the_dates_were_optional_round_trips_byte_identical() {
        // The compact commitment exactly as an earlier binary wrote it.
        let old = r#"{"party":"the reading group","source":"owner instruction","due_at":"2026-09-10T12:00:00Z","follow_up_at":"2026-09-08T20:00:00Z"}"#;
        let c: Commitment = serde_json::from_str(old).unwrap();
        assert_eq!(serde_json::to_string(&c).unwrap(), old);

        // And a whole workflow row, through the store's pretty writer.
        let h = Home::new();
        let mut w = h.workflow();
        w.commitment = Some(c);
        let written = serde_json::to_vec_pretty(&w).unwrap();
        let text = String::from_utf8(written.clone()).unwrap();
        assert!(
            text.contains(
                "\"due_at\": \"2026-09-10T12:00:00Z\",\n    \"follow_up_at\": \"2026-09-08T20:00:00Z\""
            ),
            "{text}"
        );
        let loaded: Workflow = serde_json::from_slice(&written).unwrap();
        assert_eq!(serde_json::to_vec_pretty(&loaded).unwrap(), written);
    }

    /// An undated commitment states no deadline: it never makes a workflow
    /// urgent, never schedules a follow-up, and is never read as a time. A
    /// dated one past its dates does both — the control.
    #[test]
    fn an_undated_commitment_is_never_overdue_and_never_due_for_follow_up() {
        let h = Home::new();
        let now = at("2026-09-20T15:00:00Z");
        let undated = Commitment {
            party: "the reading group".into(),
            source: "task:agenda".into(),
            due_at: None,
            follow_up_at: None,
            expectation: Some("the agenda before Friday".into()),
            consequence: Some("the group meets unprepared".into()),
        };
        assert!(!undated.overdue(now) && !undated.follow_up_due(now));
        let policy = AttentionPolicy {
            timezone: chrono_tz::UTC,
            ..Default::default()
        };
        let mut w = h.workflow();
        w.commitment = Some(undated.clone());
        assert_ne!(w.section(now), "urgent", "no deadline, nothing overdue");
        assert!(!w.tick(&policy, now), "no follow-up scheduled, no notice");
        assert!(w.notice.is_none());
        let json = serde_json::to_value(&undated).unwrap();
        assert!(
            json.get("due_at").is_none() && json.get("follow_up_at").is_none(),
            "absent, never a zero date: {json}"
        );

        let mut dated = h.workflow();
        dated.commitment = Some(Commitment {
            due_at: Some(at("2026-09-19T12:00:00Z")),
            follow_up_at: Some(at("2026-09-18T12:00:00Z")),
            ..undated
        });
        assert_eq!(dated.section(now), "urgent");
        assert!(dated.tick(&policy, now));
    }
}

#[cfg(test)]
mod lifecycle_tests {
    use super::*;
    #[test]
    fn dependencies_reject_cycles_and_a_dropped_runner_records_interruption() {
        let root =
            std::env::temp_dir().join(format!("mecha-workflow-deps-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&root).unwrap();
        let store = WorkflowStore::at(root.join("workflows"));
        let now = Utc::now();
        for id in ["prepare", "send"] {
            store
                .create(Workflow::new(id.into(), id.into(), root.clone(), now))
                .unwrap();
        }
        store.depend("send", "prepare", now).unwrap();
        assert!(store.depend("prepare", "send", now).is_err());
        assert!(store
            .start_task("send", "send", "s", &root, StartedBy::Owner, now)
            .is_err());
        let guard = store
            .start_task("prepare", "prepare", "s", &root, StartedBy::Owner, now)
            .unwrap();
        assert!(
            store
                .start_task("prepare", "prepare", "s", &root, StartedBy::Owner, now)
                .is_err(),
            "one live runner"
        );
        drop(guard);
        assert_eq!(
            store.get("prepare").unwrap().state,
            "interrupted",
            "process is still alive, but the run isn't"
        );
        store
            .update("prepare", |w| {
                w.closed_at = Some(now);
                w.state = "closed".into();
                Ok(())
            })
            .unwrap();
        let guard = store
            .start_task("send", "send", "s", &root, StartedBy::Owner, now)
            .unwrap();
        store
            .finish_task("send", guard.run_id(), false, vec![], vec![], now)
            .unwrap();
        drop(guard);
        assert_eq!(
            store.get("send").unwrap().state,
            "awaiting_owner",
            "guard cannot overwrite a recorded outcome"
        );
        fs::remove_dir_all(root).unwrap();
    }
}

/// The owner's acts the appraisal reads off a workflow (R16b–e).
#[cfg(test)]
mod owner_verdict_tests {
    use super::*;

    fn at(s: &str) -> DateTime<Utc> {
        s.parse().unwrap()
    }

    #[test]
    fn a_verify_the_owner_runs_is_kept_with_its_session_after_later_events_clear_the_latest() {
        let root =
            std::env::temp_dir().join(format!("mecha-workflow-verify-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&root).unwrap();
        let store = WorkflowStore::at(root.join("workflows"));
        let now = at("2026-09-25T09:00:00Z");
        let mut w = Workflow::new("flow-report".into(), "Report".into(), root.clone(), now);
        w.session_id = Some("20260925T090000-ada".into());
        w.checks = vec![Check::ArtifactContains {
            path: "report.md".into(),
            text: "Summary".into(),
        }];
        store.create(w).unwrap();
        fs::write(root.join("report.md"), "no heading here").unwrap();
        let checked = store.verify("flow-report", None, now).unwrap();
        assert!(!checked.verified());
        // A material event clears `verification`; the history is what stays.
        let later = store
            .update("flow-report", |w| {
                w.record("source_changed", "Linked state changed", now);
                Ok(())
            })
            .unwrap();
        assert!(later.verification.is_empty());
        assert_eq!(
            later.verify_history,
            vec![VerifyRecord {
                at: now,
                session: Some("20260925T090000-ada".into()),
                checks: 1,
                failed: vec![Check::ArtifactContains {
                    path: "report.md".into(),
                    text: "Summary".into(),
                }],
            }]
        );
        // A record from before the field loads with an empty history.
        let mut raw: serde_json::Value = serde_json::to_value(&later).unwrap();
        raw.as_object_mut().unwrap().remove("verify_history");
        let old: Workflow = serde_json::from_value(raw).unwrap();
        assert!(old.verify_history.is_empty());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn each_disposition_is_about_the_session_tracked_when_it_was_made() {
        let now = at("2026-09-25T09:00:00Z");
        let mut w = Workflow::new("flow".into(), "Flow".into(), PathBuf::from("/tmp"), now);
        // Added with a session and never started: `session_id` is the one.
        w.session_id = Some("s-added".into());
        w.record("cancelled", "not now", now);
        w.record("reopened", "Owner reopened workflow", now);
        w.record("started", "s-first", now);
        w.record("owner_closed", "Owner closed after verification", now);
        w.record("reopened", "Owner reopened workflow", now);
        // A second reopen of an open workflow takes back nothing.
        w.record("reopened", "Owner reopened workflow", now);
        w.record("started", "s-second", now);
        w.record("owner_closed", "Owner closed after verification", now);
        let ds = w.owner_dispositions();
        let got: Vec<(Disposition, Option<&str>, bool)> = ds
            .iter()
            .map(|d| (d.kind, d.session.as_deref(), d.reopened_at.is_some()))
            .collect();
        // Before the first `started` in a history that has one, the session
        // cannot be named from the record: unknown, not `s-added`.
        assert_eq!(
            got,
            vec![
                (Disposition::Cancelled, None, true),
                (Disposition::Closed, Some("s-first"), true),
                (Disposition::Closed, Some("s-second"), false),
            ]
        );
        // Handed on: `session_id` is the last `started`, yet every session
        // the workflow ran is named — an owner disposition inside the first
        // one's run would have been the first one's.
        assert_eq!(w.session_id.as_deref(), Some("s-added"));
        for s in ["s-added", "s-first", "s-second"] {
            assert!(w.names_session(s), "{s}");
        }
        assert!(!w.names_session("s-elsewhere"));
        let mut never_started =
            Workflow::new("flow2".into(), "F".into(), PathBuf::from("/tmp"), now);
        never_started.session_id = Some("s-added".into());
        never_started.record("cancelled", "not now", now);
        assert_eq!(
            never_started.owner_dispositions()[0].session.as_deref(),
            Some("s-added")
        );
    }

    /// A deleted conversation's `started` is blanked by `forget`, not
    /// dropped: its close stays its own, and resolves to unknown rather than
    /// to the run before it or to a session named "".
    #[test]
    fn a_forgotten_start_resolves_to_unknown_and_credits_no_other_run() {
        let now = at("2026-09-25T09:00:00Z");
        let mut w = Workflow::new("flow".into(), "Flow".into(), PathBuf::from("/tmp"), now);
        w.record("started", "s-kept", now);
        w.record("owner_closed", "first", now);
        w.record("reopened", "Owner reopened workflow", now);
        w.record("started", "", now);
        w.record("owner_closed", "second", now);
        let sessions: Vec<Option<String>> = w
            .owner_dispositions()
            .into_iter()
            .map(|d| d.session)
            .collect();
        assert_eq!(sessions, vec![Some("s-kept".into()), None]);
    }
}
