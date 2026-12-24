//! The owner's last step. The thread is the journal for changes spanning
//! triage, the graph and mail-events. No message text is evidence.
use super::{Bucket, Record, TriageStore, ACTED, CLASSIFIED, DRAFT_SESSION, SURFACED_AT};
use crate::{capture::Lane, mail_events as events, outbox::OutboxItem};
use anyhow::{ensure, Context, Result};
use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::fs::{File, OpenOptions};

pub const OWED: &str = "reply_owed";
pub const CLOSED: &str = "reply_closed";
pub(super) const PENDING: &str = "reply_events_pending";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reply {
    pub task: Option<String>,
    pub line: String,
    pub lane: Lane,
    pub due: Option<NaiveDate>,
    pub since: DateTime<Utc>,
    pub latest: Option<DateTime<Utc>>,
    pub new_message: bool,
    pub returned: Option<Return>,
    #[serde(default)]
    pub ready: bool,
    pub linked: bool,
    pub closing: Option<Finish>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Return {
    Draft,
    Done,
    Late,
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Finish {
    Sent,
    Elsewhere,
    Dropped,
    #[serde(other)]
    Unknown,
}

impl Finish {
    pub fn status(self) -> Result<&'static str> {
        match self {
            Self::Sent | Self::Elsewhere => Ok("done"),
            Self::Dropped => Ok("dropped"),
            Self::Unknown => {
                anyhow::bail!("Reply closing, outcome unknown. Use mail drop-reply to drop it.")
            }
        }
    }
}

pub fn suggestion(r: &Record) -> &'static str {
    match r.verdict.as_ref().and_then(|v| v.request_type.as_deref()) {
        Some("meeting") => "Check availability",
        Some("letter") => "Gather material for the letter",
        Some("student-advising") => "Check the advising requirements",
        Some("lab-application") => "Review the application",
        Some("speaking") => "Check the invitation and availability",
        Some("review") => "Check the review deadline and availability",
        Some("grant-support") => "Check what support is needed",
        Some("data-request") => "Check what can be shared",
        _ => "Gather what I need to answer",
    }
}

impl Record {
    pub fn can_reply_after(&self) -> bool {
        matches!(
            self.state.as_str(),
            CLASSIFIED | super::PARKED | super::DRAFTED
        ) && self
            .verdict
            .as_ref()
            .is_some_and(|v| v.bucket != Bucket::Ignore)
    }

    /// A damaged link can still identify its task. Never infer an id from prose.
    pub fn reply_task_id(&self) -> Option<&str> {
        self.rest.get(OWED)?["task"]
            .as_str()
            .filter(|id| crate::wait::valid_mail_pointer(id))
    }

    pub fn reply(&self) -> Result<Option<Reply>> {
        if self.state != OWED {
            return Ok(None);
        }
        let value = self.rest.get(OWED).context("missing reply link")?;
        Ok(Some(
            serde_json::from_value(value.clone()).context("unreadable reply link")?,
        ))
    }

    pub fn dropped_reply(&self) -> bool {
        self.state == CLASSIFIED && self.rest.get(CLOSED).is_some_and(|v| v["how"] == "dropped")
    }

    pub fn needs_reply_check(&self) -> bool {
        self.state == OWED || self.rest.contains_key(PENDING)
    }

    pub fn carries(&self, row: &Value) -> bool {
        let pointer = &row["captured_from"];
        pointer["kind"] == "mail"
            && pointer["account"] == self.account
            && pointer["id"] == self.thread_id
    }
}

// The old Rust list only reads classified + non-ignore. Store that
// envelope around the real state, keeping the original bucket for this
// reader. The old day-two reader must not surface it a second time.
pub(super) fn encode(r: &mut Record) -> Result<()> {
    if r.state == OWED || r.dropped_reply() {
        let v = r.verdict.as_mut().context("reply requires a verdict")?;
        r.rest.insert("reply_bucket".into(), json!(v.bucket));
        v.bucket = Bucket::Respond;
        r.state = CLASSIFIED.into();
    }
    Ok(())
}

pub(super) fn decode(r: &mut Record) {
    if r.rest.contains_key(OWED) {
        r.state = OWED.into();
    }
    if let (Some(v), Some(bucket)) = (&mut r.verdict, r.rest.remove("reply_bucket")) {
        if let Ok(original) = serde_json::from_value(bucket) {
            v.bucket = original;
        }
    }
}

impl Reply {
    pub fn new(
        r: &Record,
        line: Option<&str>,
        lane: Lane,
        due: Option<NaiveDate>,
        now: DateTime<Utc>,
    ) -> Result<Self> {
        ensure!(
            r.can_reply_after(),
            "Reply after requires a classified, parked or drafted thread that is not ignored."
        );
        ensure!(
            crate::wait::valid_mail_pointer(&r.thread_id)
                && crate::wait::valid_mail_pointer(&r.account)
                && !r.account.contains('/'),
            "Invalid mail pointer"
        );
        let line = line
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| suggestion(r));
        ensure!(
            line.chars().count() <= 240 && !line.chars().any(char::is_control),
            "Use one line of up to 240 characters."
        );
        Ok(Self {
            task: None,
            line: line.into(),
            lane,
            due,
            since: now,
            latest: r.date.parse().ok(),
            new_message: false,
            returned: None,
            ready: false,
            linked: false,
            closing: None,
        })
    }

    /// A legacy name may contain the subject. Only a fresh, typed name
    /// and this separately entered instruction may seed the work.
    pub fn instruction(&self) -> String {
        format!("\nThis work is for a reply on the captured mail thread. First: {}. Stage a reply on that thread for the owner to review. Do not send it.\n", self.line)
    }

    fn matches(&self, r: &Record, item: &OutboxItem, unique: bool) -> bool {
        let Some((account, thread)) = events::reply_target(&item.tool, &item.args) else {
            return false;
        };
        if let Some(receipt) = &item.mail_receipt {
            return receipt.account == r.account && receipt.thread_id == r.thread_id;
        }
        thread == r.thread_id && account.map_or(unique, |a| a == r.account)
    }

    pub fn sent<'a>(
        &self,
        r: &Record,
        items: &'a [OutboxItem],
        unique: bool,
    ) -> Option<&'a OutboxItem> {
        items.iter().find(|item| {
            item.delivery_confirmed()
                && (item.work_review().is_none()
                    || item
                        .mail_receipt
                        .as_ref()
                        .is_some_and(|receipt| !receipt.message_id.is_empty()))
                && item.resolved_by() == crate::closure::Actor::Owner
                && item
                    .resolved_at
                    .as_deref()
                    .and_then(|s| s.parse::<DateTime<Utc>>().ok())
                    .is_some_and(|at| at >= self.since)
                && self.matches(r, item, unique)
        })
    }

    pub fn staged<'a>(
        &self,
        r: &Record,
        items: &'a [OutboxItem],
        unique: bool,
    ) -> Option<&'a OutboxItem> {
        items.iter().find(|item| {
            item.status == "pending"
                && item
                    .task_mail
                    .as_ref()
                    .is_none_or(|stamp| Some(&stamp.task) == self.task.as_ref())
                && item
                    .created_at
                    .parse::<DateTime<Utc>>()
                    .is_ok_and(|at| at >= self.since)
                && self.matches(r, item, unique)
        })
    }
}

pub struct Locked<'a> {
    store: &'a TriageStore,
    _file: File,
}

impl TriageStore {
    pub fn lock(&self) -> Result<Locked<'_>> {
        let file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.root.join(".lock"))?;
        file.lock()?;
        Ok(Locked {
            store: self,
            _file: file,
        })
    }

    pub fn for_task(&self, row: &Value) -> Result<Option<(Record, Reply)>> {
        self.task_link(row, true)
    }

    /// A broken chip must not block ordinary edits. Keep failures to read
    /// the underlying record and unfinished graph writes distinct.
    pub fn for_edit(&self, row: &Value) -> Result<Option<(Record, Reply)>> {
        self.task_link(row, false)
    }

    fn task_link(&self, row: &Value, strict: bool) -> Result<Option<(Record, Reply)>> {
        let ptr = &row["captured_from"];
        let (Some(a), Some(t)) = (ptr["account"].as_str(), ptr["id"].as_str()) else {
            return Ok(None);
        };
        if ptr["kind"] != "mail" || a.contains('/') {
            return Ok(None);
        }
        let Some(rec) = self.get_checked(a, t)? else {
            return Ok(None);
        };
        ensure!(rec.carries(row), "The mail pointer no longer matches.");
        if rec.reply_task_id().is_some_and(|id| row["id"] != id) {
            return Ok(None);
        }
        let link = match rec.reply() {
            Ok(Some(link)) => link,
            Ok(None) => return Ok(None),
            Err(_) if !strict => return Ok(None),
            Err(e) => {
                return Err(e.context(format!(
                "Unreadable reply link. Use mecha mail drop-reply {} --account {} to release it.",
                super::handle(&rec.thread_id),
                rec.account
            )))
            }
        };
        ensure!(
            link.linked && link.task.is_some(),
            "Refresh Mail to finish linking this task."
        );
        Ok((row["id"] == json!(link.task)).then_some((rec, link)))
    }
}

impl Locked<'_> {
    pub fn mark(&self, account: &str, thread_id: &str, action: &str, state: &str) -> Result<bool> {
        let Some(mut rec) = self.store.get_checked(account, thread_id)? else {
            return Ok(false);
        };
        anyhow::ensure!(
            rec.state != OWED,
            "A reply is still owed. Drop the task or mark the reply sent first."
        );
        rec.state = state.to_string();
        rec.acted = Some(action.to_string());
        rec.acted_at = Some(chrono::Utc::now().to_rfc3339());
        self.store.write(&rec)?;
        Ok(true)
    }

    pub fn captured(&self, mut r: Record) -> Result<()> {
        ensure!(r.state != OWED, "A reply task is already linked.");
        r.state = ACTED.into();
        r.acted = Some("task".into());
        r.acted_at = Some(Utc::now().to_rfc3339());
        self.store.write(&r)
    }

    pub fn save(&self, r: &mut Record, link: &Reply) -> Result<()> {
        ensure!(
            r.state == OWED || r.can_reply_after(),
            "Thread cannot take Reply after."
        );
        r.state = OWED.into();
        r.rest.remove(CLOSED);
        r.rest.insert(OWED.into(), json!(link));
        r.rest.entry(SURFACED_AT).or_insert(json!(link.since));
        self.store.write(r)
    }

    /// Only the owner can request this repair. Preserve a usable task id so
    /// dropping it still goes through the board's actor check and close hook.
    /// Without an id, release just the thread and leave the graph alone.
    pub fn repair_for_drop(&self, r: &mut Record) -> Result<Option<Reply>> {
        ensure!(
            r.state == OWED && r.reply().is_err(),
            "Reply link changed. Refresh Mail."
        );
        let link = Reply {
            task: r.reply_task_id().map(str::to_owned),
            lane: Lane::Yours,
            line: "Unreadable reply link".into(),
            due: None,
            since: Utc::now(),
            latest: None,
            new_message: false,
            returned: None,
            ready: false,
            linked: true,
            closing: Some(Finish::Unknown),
        };
        if link.task.is_none() {
            self.finish(r, &link, Finish::Dropped, None)?;
            return Ok(None);
        }
        self.save(r, &link)?;
        Ok(Some(link))
    }

    /// The reader acknowledges exactly what it displayed. A newer arrival
    /// or a replacement task wins over the older tab.
    pub fn seen(&self, r: &mut Record, task: &str, latest: DateTime<Utc>) -> Result<()> {
        let Some(mut link) = r.reply()? else {
            return Ok(());
        };
        if link.task.as_deref() == Some(task) && link.latest == Some(latest) && link.new_message {
            link.new_message = false;
            self.save(r, &link)?;
        }
        Ok(())
    }

    pub fn arrival(&self, account: &str, thread: &str, date: &str) -> Result<()> {
        if account.contains('/') {
            return Ok(());
        }
        let Some(mut r) = self.store.get(account, thread) else {
            return Ok(());
        };
        if r.account != account || r.thread_id != thread {
            return Ok(());
        }
        let Ok(Some(mut link)) = r.reply() else {
            return Ok(());
        };
        let Ok(at) = date.parse::<DateTime<Utc>>() else {
            return Ok(());
        };
        if at > link.latest.unwrap_or(link.since) {
            link.latest = Some(at);
            link.new_message = true;
            self.save(&mut r, &link)?;
        }
        Ok(())
    }

    pub fn linked(&self, r: &mut Record, link: &mut Reply) -> Result<()> {
        if link.linked {
            return Ok(());
        }
        link.linked = true;
        r.rest.insert(OWED.into(), json!(link));
        self.event(r, link, events::REPLY_OWED, None, None, link.since)
    }

    pub fn return_once(
        &self,
        r: &mut Record,
        link: &mut Reply,
        reason: Return,
        draft: Option<&str>,
    ) -> Result<()> {
        let ready = reason != Return::Late;
        let changed = ready && !link.ready;
        link.ready |= ready;
        let new_draft =
            draft.is_some_and(|id| r.rest.get(DRAFT_SESSION).and_then(Value::as_str) != Some(id));
        if let Some(id) = draft {
            r.rest.insert(DRAFT_SESSION.into(), json!(id));
        }
        if link.returned.is_some() {
            if changed || new_draft {
                self.save(r, link)?;
            }
            return Ok(());
        }
        link.returned = Some(reason);
        r.rest.insert(OWED.into(), json!(link));
        self.event(
            r,
            link,
            events::REPLY_RETURNED,
            Some(json!(reason)),
            draft,
            Utc::now(),
        )
    }

    pub fn finish(
        &self,
        r: &mut Record,
        link: &Reply,
        how: Finish,
        item: Option<&OutboxItem>,
    ) -> Result<()> {
        how.status()?;
        let now = Utc::now();
        let dropped = how == Finish::Dropped;
        r.state = if dropped { CLASSIFIED } else { ACTED }.into();
        r.acted = (!dropped).then(|| {
            if how == Finish::Sent {
                "reply"
            } else {
                "replied_elsewhere"
            }
            .into()
        });
        r.acted_at = (!dropped).then(|| now.to_rfc3339());
        r.rest.remove(OWED);
        r.rest
            .insert(CLOSED.into(), json!({"task":link.task, "how":how}));
        let at = item
            .and_then(|i| i.resolved_at.as_deref()?.parse().ok())
            .unwrap_or(now);
        self.event(
            r,
            link,
            if dropped {
                events::REPLY_DROPPED
            } else {
                events::REPLY_SENT
            },
            Some(json!(how)),
            item.map(|i| i.id.as_str()),
            at,
        )
    }

    fn event(
        &self,
        r: &mut Record,
        link: &Reply,
        event: &str,
        reason: Option<Value>,
        item: Option<&str>,
        at: DateTime<Utc>,
    ) -> Result<()> {
        let line = json!({"v":1,"event":event,"thread_id":r.thread_id,"account":r.account,"task":link.task,
            "reason":reason,"at":at,"outbox_item":item});
        r.rest
            .entry(PENDING)
            .or_insert(json!([]))
            .as_array_mut()
            .context("bad pending mail events")?
            .push(line);
        self.store.write(r)?;
        if let Err(e) = self.flush(r) {
            eprintln!("Could not record mail event, will retry: {e:#}");
        }
        Ok(())
    }

    /// Under the same lock as the transition, check the complete id/time
    /// tuple before retrying an append that may already have succeeded.
    pub fn flush(&self, r: &mut Record) -> Result<()> {
        let Some(pending) = r.rest.get(PENDING) else {
            return Ok(());
        };
        let mut lines: Vec<events::Line> = serde_json::from_value(pending.clone())?;
        let log = events::Store::for_writer(
            self.store.root(),
            &TriageStore::default_root()?,
            &crate::work::mecha_home()?,
        );
        let kept = log.load()?;
        lines.retain(|l| !kept.lines.contains(l));
        log.append(&lines)?;
        r.rest.remove(PENDING);
        self.store.write(r)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        closure::Actor,
        outbox::{OutboxStore, TaskMail},
        testdir::TestDir,
    };

    fn record() -> Record {
        serde_json::from_value(json!({
            "thread_id":"spruce", "account":"desk", "state":"classified",
            "date":"2026-10-14T09:30:00Z", "subject":"outside-subject",
            "from":"sender@example.org",
            "verdict":{"bucket":"respond","urgency":"week","proposed":"archive",
                "one_line":"outside-model","request_type":"meeting"}
        }))
        .unwrap()
    }

    fn linked(store: &TriageStore) -> (Record, Reply) {
        let mut r = record();
        let mut link =
            Reply::new(&r, Some("Check the room"), Lane::Shared, None, Utc::now()).unwrap();
        link.task = Some("birch".into());
        let lock = store.lock().unwrap();
        lock.save(&mut r, &link).unwrap();
        lock.linked(&mut r, &mut link).unwrap();
        (r, link)
    }

    #[test]
    fn old_list_sees_the_envelope_new_reader_keeps_the_original_verdict() {
        let dir = TestDir::new("reply-wire");
        let store = TriageStore::open(dir.as_path()).unwrap();
        let (mut r, _) = linked(&store);
        // A later correction can change an existing obligation's verdict.
        r.verdict.as_mut().unwrap().bucket = Bucket::Ignore;
        store.write(&r).unwrap();
        let mut old: Record =
            serde_json::from_slice(&std::fs::read(dir.join(r.file_name())).unwrap()).unwrap();
        // Literally the previous needs_me predicate. It did not handle unknown states.
        assert!(
            old.state == CLASSIFIED
                && old
                    .verdict
                    .as_ref()
                    .is_some_and(|v| v.bucket != Bucket::Ignore)
        );
        assert!(!old.day_two_candidate("2028-04-02T01:00:00Z", 24));
        old.state = "future-state".into();
        assert!(old.needs_me());
        let current = store.list().unwrap().pop().unwrap();
        assert_eq!(current.state, OWED);
        assert!(!current.needs_me());
        assert_eq!(current.verdict.unwrap().bucket, Bucket::Ignore);
    }

    #[test]
    fn a_stale_offer_cannot_save_over_a_dismissed_thread() {
        let dir = TestDir::new("reply-dismissed");
        let store = TriageStore::open(dir.as_path()).unwrap();
        let mut r = record();
        let link = Reply::new(&r, None, Lane::Yours, None, Utc::now()).unwrap();
        r.state = "dismissed".into();
        assert!(store.lock().unwrap().save(&mut r, &link).is_err());
        assert!(store.list().unwrap().is_empty());
    }

    #[test]
    fn a_line_can_only_come_from_the_owner_or_a_fixed_choice() {
        let mut r = record();
        assert_eq!(suggestion(&r), "Check availability");
        r.verdict.as_mut().unwrap().request_type = Some("outside-prose".into());
        let make = |line| Reply::new(&r, line, Lane::Mecha, None, Utc::now());
        let link = make(None).unwrap();
        assert_eq!(link.line, "Gather what I need to answer");
        let seed = link.instruction();
        assert!(seed.contains("Stage a reply on that thread") && seed.contains("Do not send"));
        assert!(!seed.contains("outside"));
        assert!(make(Some("first\nsecond")).is_err());
        assert!(make(Some(&"a".repeat(241))).is_err());
    }

    #[test]
    fn later_mail_and_sweeps_do_not_finish_work_and_the_return_is_once() {
        let dir = TestDir::new("reply-return");
        let store = TriageStore::open(dir.as_path()).unwrap();
        linked(&store);
        store
            .lock()
            .unwrap()
            .arrival("desk", "spruce", "2026-10-14T09:31:00Z")
            .unwrap();
        assert_eq!(store.put(&record()).unwrap(), super::super::Put::Skipped);
        assert!(store
            .mark("desk", "spruce", "dismiss", "dismissed")
            .is_err());
        let mut r = store.get("desk", "spruce").unwrap();
        let mut link = r.reply().unwrap().unwrap();
        assert!(link.new_message && link.returned.is_none());
        let lock = store.lock().unwrap();
        lock.return_once(&mut r, &mut link, Return::Late, None)
            .unwrap();
        lock.return_once(&mut r, &mut link, Return::Done, None)
            .unwrap();
        assert!(r.needs_me());
        assert_eq!(r.reply().unwrap().unwrap().returned, Some(Return::Late));
        assert!(!r
            .for_privileged_run()
            .to_string()
            .contains("Check the room"));
        r.verdict.as_mut().unwrap().bucket = Bucket::Ignore;
        lock.finish(&mut r, &link, Finish::Dropped, None).unwrap();
        assert!(r.needs_me());
        assert!(r.reply().unwrap().is_none());
        let restored = store.get("desk", "spruce").unwrap();
        assert!(restored.needs_me());
        assert_eq!(restored.verdict.unwrap().bucket, Bucket::Ignore);
        let log = events::Store::in_home(&dir);
        let lines = log.load().unwrap().lines;
        assert_eq!(
            lines.iter().map(|l| l.event.as_str()).collect::<Vec<_>>(),
            [
                events::REPLY_OWED,
                events::REPLY_RETURNED,
                events::REPLY_DROPPED
            ]
        );
        assert_eq!(lines[1].reason.as_deref(), Some("late"));
        let text = std::fs::read_to_string(log.path()).unwrap();
        for word in ["Check", "outside", "sender"] {
            assert!(!text.contains(word));
        }
        // Crash after append, before clearing the pending line.
        r.rest.insert(PENDING.into(), json!(lines));
        lock.flush(&mut r).unwrap();
        assert_eq!(log.load().unwrap().lines.len(), 3);
        // A partial final append is never concatenated with the retry.
        let last = log.load().unwrap().lines.pop().unwrap();
        std::fs::write(log.path(), "{").unwrap();
        r.rest.insert(PENDING.into(), json!([last]));
        lock.flush(&mut r).unwrap();
        assert_eq!(log.load().unwrap().lines, vec![last]);
    }

    #[test]
    fn only_the_displayed_arrival_is_acknowledged() {
        let dir = TestDir::new("reply-seen");
        let store = TriageStore::open(dir.as_path()).unwrap();
        linked(&store);
        let lock = store.lock().unwrap();
        lock.arrival("desk", "spruce", "2026-10-14T09:31:00Z")
            .unwrap();
        let mut r = store.get("desk", "spruce").unwrap();
        let latest = r.reply().unwrap().unwrap().latest.unwrap();
        lock.seen(&mut r, "elm", latest).unwrap();
        lock.seen(&mut r, "birch", latest - chrono::Duration::seconds(1))
            .unwrap();
        assert!(
            store
                .get("desk", "spruce")
                .unwrap()
                .reply()
                .unwrap()
                .unwrap()
                .new_message
        );
        lock.seen(&mut r, "birch", latest).unwrap();
        assert!(
            !store
                .get("desk", "spruce")
                .unwrap()
                .reply()
                .unwrap()
                .unwrap()
                .new_message
        );
    }

    #[test]
    fn a_desk_or_matching_task_draft_returns_and_only_a_confirmed_reply_closes() {
        let dir = TestDir::new("reply-evidence");
        let store = TriageStore::open(dir.as_path()).unwrap();
        let (r, link) = linked(&store);
        let out = OutboxStore::open(dir.join("out")).unwrap();
        let mut item = out
            .stage_by_owner(
                "mail__mail_reply",
                json!({"thread_id":"spruce","account":"desk","body":"sent"}),
            )
            .unwrap();
        let staged = |d: &OutboxItem| link.staged(&r, std::slice::from_ref(d), true).is_some();
        let sent = |d: &OutboxItem| link.sent(&r, std::slice::from_ref(d), false).is_some();
        assert!(staged(&item) && !sent(&item));
        item.task_mail = Some(TaskMail {
            work: None,
            task: "pine".into(),
            server: "mail".into(),
        });
        assert!(!staged(&item));
        item.task_mail.as_mut().unwrap().task = "birch".into();
        assert!(staged(&item));
        item.args["account"] = json!("wrong");
        assert!(!staged(&item));
        item.args["account"] = json!("desk");
        item.args["thread_id"] = json!("wrong");
        assert!(!staged(&item));
        let mut unconfirmed = item.clone();
        unconfirmed.status = "sent".into();
        unconfirmed.resolved_at = Some(Utc::now().to_rfc3339());
        unconfirmed.resolved_by = Some(Actor::Owner);
        assert!(!sent(&unconfirmed));
        out.begin_delivery(&item.id).unwrap();
        let mut item = out.resolve(&item.id, "sent", None, Actor::Owner).unwrap();
        assert!(sent(&item));
        item.tool = "mail_forward".into();
        assert!(!sent(&item));
        item.tool = "mail_reply".into();
        item.args["account"] = Value::Null;
        assert!(!sent(&item));
        item.args["account"] = json!("desk");
        item.resolved_at = Some((link.since - chrono::Duration::seconds(1)).to_rfc3339());
        assert!(!sent(&item));
    }
}
