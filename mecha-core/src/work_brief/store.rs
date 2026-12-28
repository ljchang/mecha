use super::*;
use crate::mcp::McpClient;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{ErrorKind, Read},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    sync::Arc,
};
use uuid::Uuid;

/// Total encoded size, independently of the individual field limits.
const MAX_BYTES: u64 = 2 * 1024 * 1024;

/// Observations supplied by the harness. No action starts a run or sends mail.
pub enum Act {
    Make {
        shape: Shape,
        task_id: Option<String>,
    },
    /// A manual plan is not an impression or acceptance of an offer.
    Plan {
        session_id: String,
        take: bool,
    },
    Edit {
        version: String,
        brief: Brief,
    },
    Agree {
        version: String,
    },
    DrawOpenThread,
    Take,
    Decline,
    ThreadActedOn,
    Propose {
        session_id: String,
        brief: Brief,
    },
    Approve(Brief),
    DropTask,
    BindTask(String),
    /// The task the owner is about to agree under. Before anything is agreed
    /// it may differ from the one the plan began beside, which can have been
    /// closed on the board meanwhile. Afterwards it never moves.
    AgreeUnder(String),
    Run(Run),
    Stopped(String),
    Read {
        hash: String,
        file: Option<String>,
        run: Run,
    },
    ProceedWithout(String),
    Answer {
        thread: Thread,
        message: String,
    },
    Fill(execution::VerifiedFill),
    OwnerFill {
        version: String,
        name: String,
        value: String,
    },
    Outreach {
        request_id: String,
        thread: Thread,
    },
    Stage(String),
    Evidence(completion::Evidence),
    Deliverable(String),
    RaiseAsk(String),
    AnswerAsk(String),
    Retry,
}

impl Item {
    fn new(thread: Thread, shape: Shape, task_id: Option<String>) -> Self {
        let mut item = Self {
            item_id: Uuid::new_v4().to_string(),
            thread,
            shape,
            task_id,
            offer: Offer::Made,
            status: Status::Offered,
            planning_session: None,
            proposed: None,
            approved: None,
            edited: None,
            kept: vec![],
            protected: vec![],
            changed_fields: vec![],
            revisions: 0,
            armed: crate::agent::unknown_taint(),
            runs: vec![],
            stopped: false,
            reads: Default::default(),
            located: Default::default(),
            answers: Default::default(),
            without: Default::default(),
            fills: Default::default(),
            outreach: BTreeMap::new(),
            drafts: vec![],
            deliverable_id: None,
            report_sha256: None,
            decision_question: None,
            asks: BTreeMap::new(),
            pending: vec![],
            warned: false,
        };
        item.log(EventKind::OfferMade, None);
        item
    }

    fn log(&mut self, kind: EventKind, ask_id: Option<String>) {
        self.pending.push(Event {
            event_id: Uuid::new_v4().to_string(),
            item_id: self.item_id.clone(),
            at: chrono::Utc::now(),
            kind,
            ask_id,
            shape: (kind == EventKind::OfferMade).then_some(self.shape),
            changed_fields: (kind == EventKind::BriefApproved).then(|| self.changed_fields.clone()),
        });
    }

    /// New drafts carry their own review. Keep the agreement for legacy
    /// task-only drafts and to recognize a later pick-up of this session.
    fn abandon(&mut self) {
        self.status = Status::Dropped;
        if self.approved.is_some() || !self.drafts.is_empty() {
            return;
        }
        self.proposed = None;
        self.approved = None;
        self.edited = None;
        self.protected.clear();
        self.kept.clear();
        self.changed_fields.clear();
        self.planning_session = None;
        self.outreach.clear();
    }

    /// A proposal replay leaves the file and its delivery queue untouched.
    /// All other acts (including Retry) may flush pending events.
    fn transition(&mut self, act: Act) -> Result<bool> {
        use Act::*;
        use EventKind::*;
        if self.status == Status::Dropped
            && !matches!(
                &act,
                Plan { take: false, .. }
                    | Retry
                    | BindTask(_)
                    | Make { .. }
                    | ThreadActedOn
                    | DropTask
                    | Decline
            )
        {
            bail!("The work item has been dropped.");
        }
        let agreed = matches!(self.status, Status::Approved | Status::Started);
        match act {
            Plan { session_id, take } => {
                if take {
                    anyhow::ensure!(
                        self.status == Status::Offered && self.offer == Offer::Shown,
                        "Offer changed. Reopen this thread."
                    );
                    self.offer = Offer::Taken;
                    self.log(OfferTaken, None);
                } else {
                    anyhow::ensure!(
                        matches!(self.status, Status::Dropped | Status::Offered)
                            && self.runs.is_empty()
                            && self.approved.is_none(),
                        "Refresh the work row before planning."
                    );
                    self.offer = Offer::Manual;
                }
                self.planning_session = Some(session_id);
                self.status = Status::Planning;
            }
            Edit { version, brief } if self.status == Status::Proposed => {
                anyhow::ensure!(
                    self.version() == version,
                    "Brief changed. Reopen it to review the changes."
                );
                brief.editable()?;
                // Protect even label-only edits (address identity ignores labels).
                // Agreement with a later proposal doesn't give away ownership.
                let old = serde_json::to_value(self.brief().context("Missing proposal")?)?;
                let new = serde_json::to_value(&brief)?;
                for field in [
                    Field::Deliverable,
                    Field::GoesTo,
                    Field::Preview,
                    Field::Steps,
                    Field::PeopleToAsk,
                    Field::DoneWhen,
                ] {
                    let key = serde_json::to_value(field)?;
                    let key = key.as_str().context("Field name")?;
                    if old[key] != new[key] && !self.protected.contains(&field) {
                        self.protected.push(field);
                    }
                }
                self.edited = Some(brief);
                self.kept.clear();
            }
            Agree { version } if self.status == Status::Proposed => {
                anyhow::ensure!(
                    self.version() == version,
                    "Brief changed. Reopen it before agreeing."
                );
                return self.transition(Approve(self.brief().context("Missing brief")?.clone()));
            }
            Retry => (),
            Make { shape, task_id } => ensure!(
                self.shape == shape && self.task_id == task_id,
                "This thread already has an offer."
            ),
            BindTask(task) => bind(&mut self.task_id, task)?,
            AgreeUnder(task)
                if self.status == Status::Proposed
                    && self.approved.is_none()
                    && self.runs.is_empty()
                    && self.drafts.is_empty() =>
            {
                self.task_id = Some(task);
            }
            AgreeUnder(task) => bind(&mut self.task_id, task)?,
            DrawOpenThread if self.offer == Offer::Shown => (),
            DrawOpenThread if self.offer == Offer::Made => {
                self.offer = Offer::Shown;
                self.log(OfferShown, None);
            }
            Take if self.status == Status::Planning => (),
            Take if self.offer == Offer::Shown => {
                self.offer = Offer::Taken;
                self.status = Status::Planning;
                self.log(OfferTaken, None);
            }
            Decline if self.offer == Offer::Declined => (),
            Decline
                if self.status != Status::Dropped
                    && self.offer != Offer::Manual
                    && (self.offer == Offer::Shown
                        || matches!(self.status, Status::Planning | Status::Proposed)) =>
            {
                self.offer = Offer::Declined;
                self.abandon();
                self.log(OfferDeclined, None);
            }
            ThreadActedOn if matches!(self.status, Status::Started | Status::Dropped) => (),
            ThreadActedOn => {
                if self.offer != Offer::Manual {
                    self.offer = Offer::Expired;
                    self.log(OfferExpired, None);
                }
                self.abandon();
            }
            Propose { session_id, brief } if self.status == Status::Planning => {
                anyhow::ensure!(
                    self.planning_session
                        .as_ref()
                        .is_none_or(|id| id == &session_id),
                    "Another conversation is planning this work."
                );
                self.planning_session = Some(session_id);
                self.proposed = Some(brief);
                self.status = Status::Proposed;
                self.log(BriefProposed, None);
            }
            Propose { session_id, brief } if self.status == Status::Proposed => {
                // The plan is worked out in conversation, so a later version
                // replaces an earlier one until the owner agrees. `proposed`
                // is then what stood when they did, and what their own edits
                // are measured against.
                ensure!(
                    self.planning_session.as_ref() == Some(&session_id),
                    "Another conversation is planning this work."
                );
                // Equality ignores display names, so even a replay is
                // validated first, just like an approval replay.
                brief.validate(&self.thread)?;
                if self.proposed.as_ref() == Some(&brief) {
                    return Ok(false);
                }
                if let Some(owner) = &self.edited {
                    let mut visible = brief.clone();
                    self.kept.clear();
                    // A field includes its deletions. Positional merging would
                    // silently transfer an edit to a different person or step.
                    macro_rules! preserve {
                        ($key:ident, $name:ident) => {
                            if self.protected.contains(&Field::$name) {
                                if serde_json::to_value(&owner.$key)?
                                    != serde_json::to_value(&brief.$key)?
                                {
                                    self.kept.push(Field::$name);
                                }
                                visible.$key = owner.$key.clone();
                            }
                        };
                    }
                    preserve!(deliverable, Deliverable);
                    preserve!(goes_to, GoesTo);
                    preserve!(preview, Preview);
                    preserve!(steps, Steps);
                    preserve!(people_to_ask, PeopleToAsk);
                    preserve!(done_when, DoneWhen);
                    visible
                        .validate(&self.thread)
                        .context("Keep the owner's edited fields compatible")?;
                    self.edited = Some(visible);
                }
                self.proposed = Some(brief);
                self.revisions = self
                    .revisions
                    .checked_add(1)
                    .with_context(|| format!("The revisions limit is {}.", u32::MAX))?;
            }
            Approve(brief) if self.status == Status::Proposed => {
                self.changed_fields = self
                    .proposed
                    .as_ref()
                    .context("Propose a brief first.")?
                    .changed(&brief);
                self.edited = None;
                self.protected.clear();
                self.approved = Some(brief);
                self.status = Status::Approved;
                self.log(BriefApproved, None);
            }
            Approve(brief) if self.status == Status::Approved => {
                ensure!(
                    self.approved.as_ref() == Some(&brief),
                    "The approved brief is fixed."
                );
                brief.validate(&self.thread)?;
            }
            DropTask if self.status == Status::Dropped => (),
            DropTask => self.abandon(),
            OwnerFill {
                version,
                name,
                value,
            } if self.status == Status::Approved => {
                ensure!(self.version() == version, "Review the updated brief.");
                let brief = self.approved.as_mut().context("Missing agreement")?;
                ensure!(
                    brief
                        .preview
                        .blanks
                        .iter()
                        .any(|b| b.name == name && b.source == Source::Owner),
                    "Choose one of your blanks."
                );
                shown("value", &value, 1024)?;
                ensure!(
                    !value.contains("{{") && !value.contains("}}"),
                    "Give a value without braces."
                );
                let token = format!("{{{{{name}}}}}");
                brief.preview.text = brief.preview.text.replace(&token, &value);
                if let Some(subject) = brief.goes_to.as_mut().and_then(|g| g.subject.as_mut()) {
                    *subject = subject.replace(&token, &value);
                }
                brief.preview.blanks.retain(|b| b.name != name);
                self.changed_fields = self
                    .proposed
                    .as_ref()
                    .context("Missing proposal")?
                    .changed(brief);
            }
            ProceedWithout(id) if self.status == Status::Started => {
                self.without.insert(id);
            }
            Answer { thread, message } if self.status == Status::Started => {
                let (id, _) = self
                    .outreach
                    .iter()
                    .find(|(_, t)| **t == thread)
                    .context("Unknown request thread.")?;
                ensure!(
                    self.answers.get(id).is_none_or(|m| m == &message),
                    "A different answer already woke this request."
                );
                self.answers.insert(id.clone(), message);
            }
            Read { hash, file, run } if self.status == Status::Started => {
                ensure!(
                    self.runs.last() == Some(&run),
                    "This run has ended. Reopen the task."
                );
                if let Some(file) = file {
                    self.located.insert(file);
                }
                ensure!(carried::is_sha256(&hash), "Invalid read record.");
                // Past the cap a read is not kept, so nothing can cite it and
                // its blank stays for the owner. The run goes on.
                if self.reads.len() < MAX_READS {
                    self.reads.insert(hash);
                }
            }
            Fill(execution::VerifiedFill { name, value, run })
                if self.status == Status::Started =>
            {
                ensure!(self.runs.last() == Some(&run), "Run changed.");
                ensure!(
                    self.brief().is_some_and(|b| b
                        .preview
                        .blanks
                        .iter()
                        .any(|x| x.name == name && x.source != Source::Owner)),
                    "Unknown lookup blank."
                );
                shown("value", &value, 1024)?;
                ensure!(
                    !value.contains("{{") && !value.contains("}}"),
                    "A fill cannot introduce a blank."
                );
                self.fills.insert(name, value);
            }
            Stopped(id)
                if self.status == Status::Started
                    && self.runs.last().is_some_and(|r| r.run_id == id) =>
            {
                self.stopped = true
            }
            Run(run) if agreed && self.runs.contains(&run) => (),
            Run(run) if agreed && !self.ended() => {
                self.stopped = false;
                self.report_sha256 = None;
                self.status = Status::Started;
                ensure!(
                    !self.runs.iter().any(|r| r.run_id == run.run_id),
                    "The run already belongs to a session."
                );
                self.runs.push(run);
            }
            Stage(draft) if agreed => {
                if !self.drafts.contains(&draft) {
                    self.drafts.push(draft);
                }
            }
            Outreach { request_id, thread } if agreed => {
                if let Some(old) = self.outreach.get(&request_id) {
                    ensure!(*old == thread, "This request already has a thread.");
                } else {
                    ensure!(
                        self.thread != thread && !self.outreach.values().any(|t| t == &thread),
                        "Use a separate outreach thread for each request."
                    );
                    self.outreach.insert(request_id, thread);
                }
            }
            Evidence(evidence) => self.record_evidence(evidence)?,
            Deliverable(value) if agreed => bind(&mut self.deliverable_id, value)?,
            RaiseAsk(ask) => match self.asks.get(&ask) {
                Some(true) => bail!("This ask is already answered."),
                Some(false) => (),
                None => {
                    self.asks.insert(ask.clone(), false);
                    self.log(AskRaised, Some(ask));
                }
            },
            AnswerAsk(ask) => {
                let answered = self
                    .asks
                    .get_mut(&ask)
                    .context("Raise the ask before answering it.")?;
                if !*answered {
                    *answered = true;
                    self.log(AskAnswered, Some(ask));
                }
            }
            _ => bail!(
                "This act cannot follow {:?} ({:?}).",
                self.status,
                self.offer
            ),
        }
        Ok(true)
    }

    pub fn unknown(&self) -> bool {
        // The shape is a reading, and "could not tell" is one of its words. It
        // only words the offer, so it never makes an item inert.
        self.status == Status::Unknown
            || self.offer == Offer::Unknown
            || self.protected.contains(&Field::Unknown)
            || self.kept.contains(&Field::Unknown)
            || self.changed_fields.contains(&Field::Unknown)
            || self.pending.iter().any(|e| {
                e.kind == EventKind::Unknown
                    || e.changed_fields
                        .as_ref()
                        .is_some_and(|f| f.contains(&Field::Unknown))
            })
            || self
                .proposed
                .iter()
                .chain(&self.approved)
                .chain(&self.edited)
                .any(|b| {
                    b.deliverable == Deliverable::Unknown
                        || b.done_when.kind == DoneKind::Unknown
                        || b.steps.iter().any(|s| s.by == By::Unknown)
                        || b.preview.blanks.iter().any(|x| x.source == Source::Unknown)
                })
    }

    fn validate(&self) -> Result<()> {
        self.thread.validate()?;
        id("item id", &self.item_id)?;
        if let Some(hash) = &self.report_sha256 {
            ensure!(
                carried::is_sha256(hash)
                    && self
                        .approved
                        .as_ref()
                        .is_some_and(|b| b.deliverable == Deliverable::Report),
                "Invalid report digest."
            );
        }
        if let Some(ask) = &self.decision_question {
            id("decision question", ask)?;
            ensure!(
                self.approved
                    .as_ref()
                    .is_some_and(|b| b.deliverable == Deliverable::Decision),
                "Unexpected decision question."
            );
        }
        for (key, value) in [
            ("task id", &self.task_id),
            ("planning session", &self.planning_session),
            ("deliverable id", &self.deliverable_id),
        ] {
            if let Some(value) = value {
                id(key, value)?;
            }
        }
        for (field, count, limit) in [
            ("runs", self.runs.len(), 128),
            ("drafts", self.drafts.len(), 128),
            ("asks", self.asks.len(), 128),
            ("outreach", self.outreach.len(), 12),
            ("reads", self.reads.len(), MAX_READS),
        ] {
            ensure!(count <= limit, "Keep {field} to at most {limit} entries.");
        }
        for run in &self.runs {
            id("session id", &run.session_id)?;
            id("run id", &run.run_id)?;
        }
        for draft in &self.drafts {
            id("draft id", draft)?;
        }
        for ask in self.asks.keys() {
            id("ask id", ask)?;
        }
        for id in &self.without {
            ensure!(
                self.approved
                    .as_ref()
                    .is_some_and(|b| b.people_to_ask.iter().any(|r| &r.id == id)),
                "Unknown skipped request."
            );
        }
        for (key, value) in &self.answers {
            ensure!(
                self.outreach.contains_key(key) && crate::wait::valid_mail_pointer(value),
                "Unknown request answer."
            );
        }
        for (request, thread) in &self.outreach {
            thread.validate()?;
            ensure!(
                self.approved
                    .as_ref()
                    .is_some_and(|b| b.people_to_ask.iter().any(|r| r.id == *request)),
                "Use an approved request id."
            );
        }
        for brief in self
            .proposed
            .iter()
            .chain(&self.approved)
            .chain(&self.edited)
        {
            brief.validate(&self.thread)?;
        }
        ensure!(
            !self.unknown(),
            "An unrecognized word makes this item read-only."
        );
        ensure!(
            (self.proposed.is_some() == self.planning_session.is_some()
                || self.status == Status::Planning)
                && (self.edited.is_none() || self.status == Status::Proposed)
                && self.protected.len() <= 6
                && self.kept.len() <= 6,
            "A proposal needs its planning session."
        );
        let planning = matches!(self.offer, Offer::Taken | Offer::Manual);
        let consistent = match self.status {
            Status::Offered => {
                matches!(self.offer, Offer::Made | Offer::Shown) && self.proposed.is_none()
            }
            Status::Planning => planning && self.proposed.is_none(),
            Status::Proposed => planning && self.proposed.is_some() && self.approved.is_none(),
            Status::Approved | Status::Started => planning && self.approved.is_some(),
            Status::Dropped => true,
            Status::Unknown => false,
        };
        ensure!(consistent, "Inconsistent offer and brief status.");
        let expected = match &self.approved {
            Some(b) => self
                .proposed
                .as_ref()
                .context("Missing proposal.")?
                .changed(b),
            None => vec![],
        };
        ensure!(self.changed_fields == expected, "Incorrect changed fields.");
        // An offer, its responses and the two snapshots, plus two lines per ask.
        ensure!(
            self.pending.len() <= 264,
            "Keep pending to at most 264 task events."
        );
        for event in &self.pending {
            id("event id", &event.event_id)?;
            ensure!(
                event.changed_fields.as_ref().is_none_or(|v| v.len() <= 6),
                "Keep pending changed_fields to at most 6 entries."
            );
            ensure!(
                event.item_id == self.item_id
                    && event.shape == (event.kind == EventKind::OfferMade).then_some(self.shape)
                    && event.changed_fields.is_some() == (event.kind == EventKind::BriefApproved)
                    && event.ask_id.is_some()
                        == matches!(event.kind, EventKind::AskRaised | EventKind::AskAnswered)
                    && event
                        .ask_id
                        .as_ref()
                        .is_none_or(|a| self.asks.contains_key(a)),
                "Invalid pending event."
            );
        }
        Ok(())
    }
}

fn bind(slot: &mut Option<String>, value: String) -> Result<()> {
    ensure!(
        slot.as_ref().is_none_or(|old| old == &value),
        "Cannot replace an existing id."
    );
    *slot = Some(value);
    Ok(())
}

/// Reads one job may record.
const MAX_READS: usize = 2048;

#[derive(Clone)]
pub struct Store {
    pub(super) root: PathBuf,
}

/// One thread's admission ticket, held for as long as it lives.
#[must_use]
pub struct Ticket(pub(super) File);

/// Unlocked in words and not only closed (`trigger::RunLock` has the same
/// rule): a program being started at that moment holds a copy of the
/// descriptor until it runs, and the thread would read as busy.
impl Drop for Ticket {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

impl Store {
    pub fn remember_height(&self, height: u16) -> Result<()> {
        crate::create_private_dir(&self.root)?;
        crate::imagelib::write_atomic_mode(
            &self.root.join("height"),
            height.to_string().as_bytes(),
            Some(0o600),
        )
    }

    pub fn height(&self) -> Option<u16> {
        fs::read_to_string(self.root.join("height"))
            .ok()?
            .parse()
            .ok()
    }

    pub fn in_home(home: &Path) -> Self {
        Self {
            root: home.join("work-briefs"),
        }
    }

    pub(super) fn path(&self, thread: &Thread) -> PathBuf {
        // Neither a lossy filename substitution nor a provider id as a path.
        let digest = Sha256::digest(serde_json::to_vec(thread).expect("string fields"))
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        self.root.join(format!("{digest}.json"))
    }

    /// A nonblocking, per-thread admission ticket. Neither ticket locks
    /// the store. Readers, proposals and unrelated threads stay independent.
    fn ticket(&self, key: &Thread, kind: &str) -> Result<Ticket> {
        key.validate()?;
        crate::create_private_dir(&self.root)?;
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(self.path(key).with_extension(kind))?;
        file.try_lock()
            .context("This thread is busy. Try again shortly.")?;
        Ok(Ticket(file))
    }
    pub fn planning_turn(&self, key: &Thread) -> Result<Ticket> {
        self.ticket(key, "turn")
    }
    pub fn capture_ticket(&self, key: &Thread) -> Result<Ticket> {
        self.ticket(key, "capture")
    }

    fn lock(&self) -> Result<File> {
        crate::create_private_dir(&self.root)?;
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(self.root.join(".lock"))?;
        file.lock()?;
        Ok(file)
    }

    fn archived(&self, item: &Item) -> PathBuf {
        let key: String = Sha256::digest(item.item_id.as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        self.path(&item.thread)
            .with_extension(format!("{key}.ended"))
    }

    fn read(&self, path: &Path) -> Result<Item> {
        self.read_item(path, false)?.context("Missing work item.")
    }

    fn read_item(&self, path: &Path, only_runs: bool) -> Result<Option<Item>> {
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)?;
        ensure!(file.metadata()?.is_file(), "Expected a regular work item.");
        let mut bytes = Vec::new();
        let mut bounded = file.take(MAX_BYTES + 1);
        if only_runs {
            let empty = br#"{"runs":[]"#;
            bounded
                .by_ref()
                .take(empty.len() as u64)
                .read_to_end(&mut bytes)?;
            if bytes == empty {
                return Ok(None);
            }
        }
        bounded.read_to_end(&mut bytes)?;
        ensure!(bytes.len() as u64 <= MAX_BYTES, "Work item exceeds 2 MiB.");
        let item: Item = serde_json::from_slice(&bytes)?;
        ensure!(
            self.path(&item.thread) == path || (item.ended() && self.archived(&item) == path),
            "Work item key mismatch."
        );
        if !item.unknown() {
            item.validate()?;
        }
        Ok((!only_runs || !item.runs.is_empty()).then_some(item))
    }

    pub fn get(&self, thread: &Thread) -> Result<Option<Item>> {
        self.find(thread, false)
    }

    /// Display only. Never use the listing shortcut to authorize work.
    pub fn with_run(&self, thread: &Thread) -> Result<Option<Item>> {
        self.find(thread, true)
    }

    fn find(&self, thread: &Thread, only_runs: bool) -> Result<Option<Item>> {
        thread.validate()?;
        let path = self.path(thread);
        match self.read_item(&path, only_runs) {
            Ok(None) => Ok(None),
            Ok(Some(item)) => {
                ensure!(&item.thread == thread, "Work item key mismatch.");
                Ok(Some(item))
            }
            Err(e)
                if e.downcast_ref::<std::io::Error>()
                    .is_some_and(|e| e.kind() == ErrorKind::NotFound) =>
            {
                Ok(None)
            }
            Err(e) => Err(e.context(format!("reading {}", path.display()))),
        }
    }

    fn save(&self, item: &Item, _lock: &File) -> Result<()> {
        item.validate()?;
        let bytes = serde_json::to_vec(item)?;
        ensure!(
            bytes.len() as u64 <= MAX_BYTES,
            "Reduce the work item to 2 MiB or less."
        );
        crate::imagelib::write_atomic_mode(&self.path(&item.thread), &bytes, Some(0o600))?;
        File::open(&self.root)?.sync_all()?;
        Ok(())
    }

    /// Triage observes the committed state transition under its own writer
    /// lock. Do no graph I/O here. Unseen offers also have a record.
    pub(crate) fn observe_mail(
        &self,
        rec: &crate::mail_triage::Record,
        previous: Option<&str>,
    ) -> Result<()> {
        use crate::mail_triage::{reply::OWED, ACTED, CLASSIFIED, DISMISSED, DRAFTED, PARKED};
        let key = Thread {
            account: rec.account.clone(),
            thread_id: rec.thread_id.clone(),
        };
        let state = rec.state.as_str();
        let shape = rec.verdict.as_ref().and_then(planning::offer_shape);
        if state == CLASSIFIED && shape.is_none()
            || !matches!(
                state,
                CLASSIFIED | ACTED | DISMISSED | DRAFTED | PARKED | OWED
            )
        {
            return Ok(());
        }
        let lock = self.lock()?;
        let Some(mut item) = self.get(&key)? else {
            if state == CLASSIFIED {
                self.save(
                    &Item::new(key, shape.context("Missing offer shape")?, None),
                    &lock,
                )?;
            }
            return Ok(());
        };
        if previous != Some(state)
            && state != CLASSIFIED
            && (item.status == Status::Offered || state == DISMISSED)
        {
            item.transition(Act::ThreadActedOn)?;
            self.save(&item, &lock)?;
        }
        Ok(())
    }

    /// Commit the observation and its retry id together, before touching MCP.
    /// Never hold the writer lock across a round trip. Concurrent flushes may
    /// repeat a call, so the graph checks the event id and the exact payload.
    pub async fn apply(
        &self,
        thread: &Thread,
        act: Act,
        graph: Option<&Arc<McpClient>>,
    ) -> Result<Item> {
        let dropping = matches!(act, Act::DropTask);
        let item = self.record(thread, act)?;
        if dropping {
            self.clear_watch(&item)?;
        }
        self.flush(thread, item, graph).await
    }

    pub(crate) fn record(&self, thread: &Thread, act: Act) -> Result<Item> {
        self.checked_record(thread, act, None)
    }

    pub(super) fn checked_record(
        &self,
        thread: &Thread,
        act: Act,
        version: Option<&str>,
    ) -> Result<Item> {
        let lock = self.lock()?;
        let item = match self.get(thread)? {
            None => match act {
                Act::Make { shape, task_id } => Item::new(thread.clone(), shape, task_id),
                Act::Plan {
                    session_id,
                    take: false,
                } => {
                    let mut item = Item::new(thread.clone(), Shape::Unknown, None);
                    item.pending.clear();
                    item.status = Status::Dropped;
                    item.transition(Act::Plan {
                        session_id,
                        take: false,
                    })?;
                    item
                }
                _ => bail!("Make an offer first."),
            },
            Some(mut item) => {
                ensure!(
                    version.is_none_or(|v| v == item.version()),
                    "Work changed. Review it again."
                );
                ensure!(
                    !item.unknown(),
                    "Unrecognized work item. Update mecha before changing it."
                );
                if matches!(&act, Act::Plan { take: false, .. })
                    && item.ended()
                    && item.approved.is_some()
                {
                    // Keep earlier task-only draft guards, session ownership
                    // and unsynced observations separate from the next task.
                    // A crash between the writes still leaves the old row.
                    crate::imagelib::write_atomic_mode(
                        &self.archived(&item),
                        &serde_json::to_vec(&item)?,
                        Some(0o600),
                    )?;
                    File::open(&self.root)?.sync_all()?;
                    item = Item::new(thread.clone(), Shape::Unknown, None);
                    item.pending.clear();
                    item.status = Status::Dropped;
                }
                if let Act::Deliverable(id) = &act {
                    if !item.ended()
                        && item.approved.as_ref().is_some_and(|b| {
                            matches!(b.deliverable, Deliverable::Report | Deliverable::Decision)
                        })
                    {
                        ensure!(
                            self.local_delivery(&item)? == Some(id.as_str()),
                            "No confirmed deliverable."
                        );
                    }
                }
                if !item.transition(act)? {
                    return Ok(item);
                }
                item
            }
        };
        self.save(&item, &lock)?;
        Ok(item)
    }

    async fn flush(
        &self,
        thread: &Thread,
        item: Item,
        graph: Option<&Arc<McpClient>>,
    ) -> Result<Item> {
        let Some(task) = &item.task_id else {
            return Ok(item);
        };
        if item.pending.is_empty() {
            return Ok(item);
        }
        let mut sent = 0;
        if let Some(graph) = graph {
            if let Ok(Some(writer)) = graph.work_event_writer().await {
                for event in &item.pending {
                    if writer
                        .record(task, serde_json::to_value(event)?)
                        .await
                        .is_err()
                    {
                        break;
                    }
                    sent += 1;
                }
            }
        }
        if sent == 0 && item.warned {
            return Ok(item);
        }
        let lock = self.lock()?;
        let mut current = self.get(thread)?.context("Work item was forgotten.")?;
        ensure!(current.item_id == item.item_id, "Work item was replaced.");
        let acknowledged = &item.pending[..sent];
        current
            .pending
            .retain(|e| !acknowledged.iter().any(|done| done.event_id == e.event_id));
        if sent < item.pending.len() && !current.pending.is_empty() && !current.warned {
            tracing::warn!("Work events pending. The graph has not acknowledged them. Retry with a graph supporting work events.");
            current.warned = true;
        }
        self.save(&current, &lock)?;
        Ok(current)
    }

    /// The board can name a different conversation. Only the item binds
    /// the task. A failed read cannot prove this is an ordinary task.
    pub fn for_task(&self, task: &str) -> Result<Option<Item>> {
        self.for_run(task, true, None)
    }

    /// The board establishes whether mail is involved. Only in that case
    /// can a damaged record hide an agreement. Return an ended item only
    /// when the caller needs to recognize its session and start fresh.
    pub fn for_run(&self, task: &str, mail: bool, resume: Option<&str>) -> Result<Option<Item>> {
        let mut found = None;
        for path in self.paths()? {
            if resume.is_none() && path.extension().is_some_and(|e| e == "ended") {
                continue;
            }
            let item = match self.read(&path) {
                Ok(i) => i,
                Err(_) if !mail => continue,
                Err(e) => {
                    return Err(e.context(format!("Cannot check work item {}", path.display())))
                }
            };
            if item.task_id.as_deref() == Some(task) {
                if item.ended() {
                    if resume.is_some_and(|s| item.runs.iter().any(|r| r.session_id == s)) {
                        return Ok(Some(item));
                    }
                    continue;
                }
                ensure!(!item.unknown(), "Unknown work item.");
                if item.approved.is_some() {
                    ensure!(found.is_none(), "Several briefs name this task.");
                    found = Some(item);
                }
            }
        }
        Ok(found)
    }

    /// Every item still in play, agreed or not. One that cannot be read is
    /// an error: it may name the task the caller is asking about.
    pub fn in_play(&self) -> Result<Vec<Item>> {
        let mut items = vec![];
        for path in self.paths()? {
            if path.extension().is_some_and(|e| e == "ended") {
                continue;
            }
            let item = self
                .read(&path)
                .with_context(|| format!("Cannot check work item {}", path.display()))?;
            if !item.ended() {
                items.push(item);
            }
        }
        Ok(items)
    }

    fn paths(&self) -> Result<Vec<PathBuf>> {
        let entries = match fs::read_dir(&self.root) {
            Ok(entries) => entries,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(vec![]),
            Err(e) => return Err(e.into()),
        };
        let mut paths = Vec::new();
        for entry in entries {
            let path = entry?.path();
            if path
                .extension()
                .is_some_and(|e| e == "json" || e == "ended")
            {
                paths.push(path);
            }
        }
        Ok(paths)
    }

    /// Items that hold up a release, each with why: one that cannot be read,
    /// or one written with a word this build does not know.
    pub(crate) fn unreadable(&self) -> Result<Vec<(PathBuf, String)>> {
        Ok(self
            .paths()?
            .into_iter()
            .filter_map(|p| match self.read(&p) {
                Err(e) => Some((p, format!("{e:#}"))),
                Ok(item) if item.unknown() => {
                    Some((p, "it holds a word from a newer mecha".into()))
                }
                Ok(_) => None,
            })
            .collect())
    }

    pub(crate) fn check_release(
        &self,
        draft: &crate::outbox::OutboxItem,
        body: &str,
    ) -> Result<()> {
        if let Some(review) = draft.work_review() {
            return review.check_blanks(body);
        }
        for path in self.paths()? {
            let item = self
                .read(&path)
                .with_context(|| format!("Cannot check work item {}", path.display()))?;
            if item.drafts.contains(&draft.id)
                || draft
                    .task_mail
                    .as_ref()
                    .is_some_and(|m| Some(&m.task) == item.task_id.as_ref())
            {
                ensure!(!item.unknown(), "Cannot check an unrecognized work item.");
                if let Some(name) = item.visible_blank(body) {
                    bail!("Fill the blank {{{{{name}}}}} before sending.");
                }
            }
        }
        Ok(())
    }

    fn clear_watch(&self, item: &Item) -> Result<()> {
        if let Some(task) = item.task_id.as_deref().filter(|_| !item.runs.is_empty()) {
            let home = self.root.parent().context("Missing work home.")?;
            crate::workflow::WorkflowStore::at(home.join("workflows"))
                .forget_brief(task, item, home)?;
        }
        Ok(())
    }

    fn forget(&self, matches: impl Fn(&Item) -> bool) -> Result<usize> {
        if !self.root.try_exists()? {
            return Ok(0);
        }
        let mut count = 0;
        for path in self.paths()? {
            let item = self
                .read(&path)
                .with_context(|| format!("reading {}", path.display()))?;
            if matches(&item) {
                // A task start takes the workflow lock before reading the brief.
                self.clear_watch(&item)?;
                let _lock = self.lock()?;
                let current = self.read(&path)?;
                ensure!(
                    item.item_id == current.item_id && current.version() == item.version(),
                    "Work changed during forget. Try again."
                );
                fs::remove_file(path)?;
                count += 1;
            }
        }
        File::open(&self.root)?.sync_all()?;
        Ok(count)
    }

    /// Prose and pins cannot reliably be separated by contributor. Remove
    /// the whole local item. Already accepted graph observations contain
    /// no session, mailbox, thread, recipient, pin or brief text.
    pub(crate) fn forget_session(
        &self,
        session: &str,
        drafts: &[String],
        asks: &[String],
    ) -> Result<usize> {
        self.forget(|item| {
            item.planning_session.as_deref() == Some(session)
                || item.runs.iter().any(|r| r.session_id == session)
                || item.drafts.iter().any(|d| drafts.contains(d))
                || asks.iter().any(|a| item.asks.contains_key(a))
                || item
                    .proposed
                    .iter()
                    .chain(&item.approved)
                    .chain(&item.edited)
                    .any(|b| {
                        b.preview.blanks.iter().any(|blank|
                matches!(&blank.source,Source::Tool{session_id,..} if session_id==session))
                    })
        })
    }

    pub fn forget_task(&self, task: &str) -> Result<usize> {
        self.forget(|item| item.task_id.as_deref() == Some(task))
    }
}
