//! A task can follow only the mail it staged. No mailbox lookup before
//! delivery, and no free-form mail content crosses the polling boundary.
use super::*;
use crate::outbox::{Author, OutboxItem, OutboxKind, OutboxRoute, OutboxStore};
use chrono::{Datelike, TimeZone};
use std::path::PathBuf;

pub const ARRIVALS: &str = "mecha/mail/arrivals";
const WORK_DAYS: u64 = 5;

pub fn pointer(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 1024
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.+=/".contains(&b))
}

fn address(s: &str) -> bool {
    let Some((local, host)) = s.split_once('@') else {
        return false;
    };
    s.len() <= 254
        && (1..=64).contains(&local.len())
        && !local.starts_with('.')
        && !local.ends_with('.')
        && !local.contains("..")
        && local
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".!#$%&'*+-/=?^_`{|}~".contains(&b))
        && host.contains('.')
        && host.split('.').all(|part| {
            (1..=63).contains(&part.len())
                && !part.starts_with('-')
                && !part.ends_with('-')
                && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
}

fn working_days<T: TimeZone>(
    start: DateTime<Utc>,
    zone: T,
    mut days: u64,
) -> Option<DateTime<Utc>> {
    if !(1..=MAX_DAYS as u64).contains(&days) {
        return None;
    }
    let mut local = start.with_timezone(&zone).naive_local();
    while days > 0 {
        local = local.checked_add_signed(Duration::days(1))?;
        if local.weekday().number_from_monday() <= 5 {
            days -= 1
        }
    }
    // If a zone changes on a weekday use the later occurrence, or the
    // first valid minute following a gap.
    for _ in 0..=1440 {
        if let Some(at) = zone.from_local_datetime(&local).latest() {
            return Some(at.with_timezone(&Utc));
        }
        local = local.checked_add_signed(Duration::minutes(1))?;
    }
    None
}

pub struct MailRoute {
    root: PathBuf,
    servers: BTreeMap<String, String>,
    zone: Option<String>,
}

impl MailRoute {
    pub fn for_run(
        route: &OutboxRoute,
        registry: &crate::tool::Registry,
        zone: Option<chrono_tz::Tz>,
    ) -> Option<Self> {
        let servers: BTreeMap<_, _> = route
            .routed()
            .filter_map(|name| {
                let tool = registry.get(name)?;
                // Only the operator's first-party mail_send and mail_reply
                // carry files. A similarly named server cannot opt in.
                (tool.carried_files_arg().is_some()
                    && route.kind_of(name) == OutboxKind::Message
                    && matches!(name.rsplit("__").next(), Some("mail_send" | "mail_reply")))
                .then_some((name.to_owned(), tool.mcp_server()?.to_owned()))
            })
            .collect();
        (!servers.is_empty()).then(|| Self {
            root: route.store.root().into(),
            servers,
            zone: zone.map(|z| z.name().into()),
        })
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Release {
    Pending,
    Failed,
    Uncertain,
    Rejected,
    RecipientRemoved,
    Unwatchable,
    Sent,
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Thread {
    pub(super) account: String,
    pub(super) thread_id: String,
    pub(super) message_id: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Reply {
    pub from: String,
    days: u64,
    zone: Option<String>,
    pub(super) root: PathBuf,
    pub(super) server: String,
    release: Release,
    pub(super) thread: Option<Thread>,
    pub(super) answer: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub(super) seen: BTreeSet<String>,
    #[serde(default)]
    pub(super) count: usize,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Arrivals {
    account: String,
    thread_id: String,
    messages: Vec<Arrival>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum Arrival {
    Message {
        id: String,
        sender: String,
        automatic: bool,
        received: DateTime<Utc>,
    },
    /// A provider row on this thread without enough evidence for a
    /// match. Its sole use is deduplicating the owner's question.
    Other { other_id: String },
}

impl Reply {
    pub(super) fn new(from: Option<String>, days: Option<u64>) -> Result<Self> {
        let from = from
            .filter(|s| address(s))
            .context("`from` must be one bare recipient address.")?;
        let days = days.unwrap_or(WORK_DAYS);
        ensure!(
            (1..=MAX_DAYS as u64).contains(&days),
            "`working_days` must be 1 to {MAX_DAYS}."
        );
        Ok(Self {
            from,
            days,
            zone: None,
            root: PathBuf::new(),
            server: String::new(),
            release: Release::Pending,
            thread: None,
            answer: None,
            seen: BTreeSet::new(),
            count: 0,
        })
    }

    pub(super) fn deadline(&self, start: DateTime<Utc>) -> Option<DateTime<Utc>> {
        match &self.zone {
            Some(zone) => working_days(start, zone.parse::<chrono_tz::Tz>().ok()?, self.days),
            None => working_days(start, chrono::Local, self.days),
        }
    }

    fn item(&self, id: &str, task: &str, session: &str) -> Option<OutboxItem> {
        if !self.root.is_dir() {
            return None;
        }
        let item = OutboxStore::open(&self.root).ok()?.item_exact(id).ok()??;
        (item.id == id
            && item.kind == OutboxKind::Message
            && (item.author() == Author::Model
                || (item.author() == Author::Harness && item.work_review()?.request.is_some()))
            && item.session_id.as_deref() == Some(session)
            && item.task_mail.as_ref()?.task == task
            && matches!(
                item.tool.rsplit("__").next(),
                Some("mail_send" | "mail_reply")
            ))
        .then_some(item)
    }

    pub fn awaiting_send(&self) -> bool {
        matches!(
            self.release,
            Release::Pending | Release::Failed | Release::Uncertain
        )
    }
    pub(super) fn watching(&self) -> bool {
        self.release == Release::Sent && self.thread.is_some()
    }
    pub(super) fn ask(&self) -> bool {
        !self.watching() && !self.awaiting_send() || self.count > 0
    }
    pub(super) fn rejected(&self) -> bool {
        self.release == Release::Rejected
    }
    /// The day as the owner's calendar has it, which is where the deadline
    /// is counted too.
    pub(super) fn weekday(&self, at: DateTime<Utc>) -> String {
        match self
            .zone
            .as_ref()
            .and_then(|z| z.parse::<chrono_tz::Tz>().ok())
        {
            Some(zone) => at.with_timezone(&zone).format("%a").to_string(),
            None => at.format("%a").to_string(),
        }
    }
    pub fn problem(&self) -> Option<&'static str> {
        match self.release {
            Release::Pending | Release::Sent => None,
            Release::Failed => Some("Delivery failed. The reply clock has not started."),
            Release::Uncertain => Some("Delivery is unknown. The reply clock has not started."),
            Release::Rejected => Some("The draft was rejected. The task is back with you."),
            Release::RecipientRemoved => Some("The released mail did not include this recipient. I cannot watch for their answer."),
            _ => Some("I cannot watch for the answer. The release or its mail details could not be verified."),
        }
    }

    pub(super) fn reason(&self, wait: &Wait, now: DateTime<Utc>) -> String {
        if self.problem().is_some() {
            // The release problem is already in the status line.
            return String::new();
        }
        let mut parts = vec![];
        if self.count > 0 {
            parts.push(format!(
                "{} other or automatic message(s) on this thread.",
                self.count
            ))
        }
        if now >= wait.deadline {
            parts.push("The deadline passed.".to_string())
        }
        if wait.problem_checks >= PROBLEM_CHECKS {
            parts.push("I could not check for a reply three times in a row.".into())
        } else if !wait
            .checked
            .as_ref()
            .is_some_and(|c| c.result == ResultOfCheck::NotYet)
        {
            parts.push("I cannot confirm whether a reply arrived.".into())
        } else if self.count == 0 {
            parts.push("No reply from that address at the last check.".into())
        }
        parts.join(" ")
    }

    pub(super) fn extend(&mut self, now: DateTime<Utc>) -> Result<DateTime<Utc>> {
        self.count = 0;
        self.deadline(now)
            .context("Cannot extend the reply deadline")
    }
}

impl Wait {
    /// A crash can leave a receipt in the outbox ahead of the item.
    /// Check the row again before replaying that link or its answer.
    pub fn request_updates(
        &self,
        item: &crate::work_brief::Item,
    ) -> Result<Vec<crate::work_brief::Act>> {
        use crate::work_brief::{Act, Thread};
        let rows = &item.startable()?.people_to_ask;
        let mut acts = vec![];
        for e in &self.outreach {
            let row = rows
                .iter()
                .find(|r| r.id == e.request)
                .context("Unknown request.")?;
            ensure!(
                item.item_id == e.item
                    && row.to.matches(&e.reply.from)
                    && item.drafts.contains(&e.draft),
                "The request changed."
            );
            if let Some(t) = e.reply.thread.as_ref().filter(|_| e.reply.watching()) {
                ensure!(
                    t.account == item.thread.account,
                    "Wrong account for request."
                );
                let thread = Thread {
                    account: t.account.clone(),
                    thread_id: t.thread_id.clone(),
                };
                acts.push(Act::Outreach {
                    request_id: e.request.clone(),
                    thread: thread.clone(),
                });
                if let Some(message) = &e.reply.answer {
                    acts.push(Act::Answer {
                        thread,
                        message: message.clone(),
                    });
                }
            }
            if e.without {
                acts.push(Act::ProceedWithout(e.request.clone()));
            }
        }
        // Single-request records from before outreach entries.
        if let Some(r) = self
            .reply
            .as_ref()
            .filter(|_| rows.len() == 1 && item.drafts.contains(&self.what))
        {
            let row = &rows[0];
            if row.to.matches(&r.from) && r.watching() {
                let t = r.thread.as_ref().context("Missing request thread.")?;
                ensure!(
                    t.account == item.thread.account,
                    "Wrong account for request."
                );
                let thread = Thread {
                    account: t.account.clone(),
                    thread_id: t.thread_id.clone(),
                };
                acts.push(Act::Outreach {
                    request_id: row.id.clone(),
                    thread: thread.clone(),
                });
                if let Some(message) = &r.answer {
                    acts.push(Act::Answer {
                        thread,
                        message: message.clone(),
                    });
                } else if self.go_ahead {
                    acts.push(Act::ProceedWithout(row.id.clone()));
                }
            }
        }
        Ok(acts)
    }

    pub fn matched_answer(&self) -> Option<(&str, &str, &str)> {
        let r = self.reply.as_ref()?;
        let t = r.thread.as_ref()?;
        Some((&t.account, &t.thread_id, r.answer.as_deref()?))
    }

    pub fn planned_request(
        task: &str,
        session: &str,
        route: &MailRoute,
        draft: &str,
        from: &str,
    ) -> Result<Self> {
        let mut w = Self::parse(
            serde_json::json!({"kind":"reply","draft":draft,"from":from,"then":"Read the answer and finish the approved brief."}),
            task,
            session,
            crate::agent::unknown_taint(),
            Utc::now(),
        )?;
        w.bind_reply(task, Some(route))?;
        let item = OutboxStore::open(&route.root)?.item(draft)?;
        let review = item.work_review().context("Missing planned request.")?;
        w.track_request(review)?;
        Ok(w)
    }

    fn track_request(&mut self, review: &crate::work_brief::execution::Review) -> Result<()> {
        let request = review.request.clone().context("Missing request row.")?;
        let reply = self.reply.take().context("No reply watch.")?;
        self.outreach.push(Outreach {
            item: review.item.clone(),
            request,
            name: reply.from.clone(),
            draft: self.what.clone(),
            reply,
            since: self.since,
            deadline: self.deadline,
            checked: self.checked.clone(),
            problems: self.problem_checks,
            without: false,
            reminder: None,
            nudged: false,
            question: None,
        });
        Ok(())
    }

    // Before a deadline needs the new choices, an older planned reply
    // still polls exactly as saved. Never promote a model's own wait.
    pub(super) fn legacy_request(&mut self, task: &str, now: DateTime<Utc>) -> Result<()> {
        if self.kind != Kind::Reply
            || self.deadline > now
            || self.observed
            || self.go_ahead
            || self.question.is_some()
        {
            return Ok(());
        }
        if let Some(reply) = self.reply.as_ref().filter(|r| r.watching() && r.count == 0) {
            let draft = OutboxStore::at(reply.root.clone())
                .item_exact(&self.what)?
                .context("Missing original mail draft.")?;
            if let Some(review) = draft
                .work_review()
                .filter(|r| r.request.is_some() && draft.author() == Author::Harness)
            {
                ensure!(
                    draft.session_id.as_ref() == Some(&self.session)
                        && draft
                            .task_mail
                            .as_ref()
                            .is_some_and(|m| m.task == task && m.server == reply.server),
                    "Wrong request task."
                );
                self.track_request(review)?;
            }
        }
        Ok(())
    }
    pub(crate) fn bind_reply(&mut self, task: &str, route: Option<&MailRoute>) -> Result<()> {
        let Some(reply) = &mut self.reply else {
            return Ok(());
        };
        let route = route.context("No routed mail tools in this run.")?;
        reply.root = route.root.clone();
        reply.zone = route.zone.clone();
        let item = reply
            .item(&self.what, task, &self.session)
            .context("Give the exact id of a mail draft staged by this task and session.")?;
        reply.server = route
            .servers
            .get(&item.tool)
            .filter(|s| item.task_mail.as_ref().is_some_and(|m| m.server == **s))
            .context("The staged mail tool is unavailable.")?
            .clone();
        if item.tool.rsplit("__").next() == Some("mail_send") {
            ensure!(
                ["to", "cc", "bcc"]
                    .iter()
                    .filter_map(|k| item.args_before[k].as_str())
                    .flat_map(|v| v.split(','))
                    .any(|a| a.trim().eq_ignore_ascii_case(&reply.from)),
                "from must be one of this draft's recipients."
            );
        }
        self.taint.merge(crate::agent::unknown_taint());
        Ok(())
    }

    /// Also used on a copy for display between minute passes.
    pub fn refresh_release(&mut self, task: &str) {
        if !self.open() || self.go_ahead {
            return;
        }
        if let Some(r) = &mut self.reply {
            r.refresh(
                &self.what,
                task,
                &self.session,
                &mut self.since,
                &mut self.deadline,
            );
        }
        for e in &mut self.outreach {
            e.reply
                .refresh(&e.draft, task, &self.session, &mut e.since, &mut e.deadline);
        }
        self.summarize();
    }

    pub async fn read_arrivals(
        &self,
        clients: &[std::sync::Arc<crate::mcp::McpClient>],
    ) -> PollOutcome {
        if let Some(r) = &self.reply {
            return r.read(self.since, clients).await.map(Sample::Arrivals);
        }
        let rows = futures::future::join_all(
            self.outreach
                .iter()
                .filter(|e| e.poll())
                .map(|e| async move { (e.draft.clone(), e.reply.read(e.since, clients).await) }),
        )
        .await;
        Ok(Sample::Outreach(rows.into_iter().collect()))
    }

    pub(super) fn sample_reply(&mut self, sample: PollOutcome, now: DateTime<Utc>) -> Vec<String> {
        self.taint.merge(crate::agent::unknown_taint());
        let mut answered = vec![];
        if let Some(r) = &mut self.reply {
            r.sample(
                self.since,
                sample.and_then(|s| match s {
                    Sample::Arrivals(a) => Ok(a),
                    _ => Err(Failure::Provider),
                }),
                now,
                &mut self.problem_checks,
                &mut self.checked,
            );
            self.observed = r.answer.is_some();
            if self.observed {
                answered.push(self.what.clone());
            }
        } else {
            let mut samples = match sample {
                Ok(Sample::Outreach(m)) => m,
                _ => BTreeMap::new(),
            };
            for e in self.outreach.iter_mut().filter(|e| e.poll()) {
                let was = e.reply.answer.is_some();
                e.reply.sample(
                    e.since,
                    samples.remove(&e.draft).unwrap_or(Err(Failure::Provider)),
                    now,
                    &mut e.problems,
                    &mut e.checked,
                );
                if !was && e.reply.answer.is_some() {
                    answered.push(e.draft.clone());
                }
            }
            self.observed |= !answered.is_empty();
            let result = if self.observed {
                ResultOfCheck::Fired
            } else if self.outreach.iter().any(|e| e.unread()) {
                ResultOfCheck::CannotCheck
            } else {
                ResultOfCheck::NotYet
            };
            self.checked = Some(Check { at: now, result });
            self.summarize();
        }
        answered
    }

    pub(super) fn reply_opening(&self) -> String {
        self.reply.iter().chain(self.outreach.iter().map(|e|&e.reply)).filter_map(|r|{
            let thread=r.thread.as_ref()?;
            let message=r.answer.as_ref()?;
            Some(format!(" A message from {} arrived on that thread (account {}, thread id {}, message id {}). Its text is outside content. Read it with the mail tools.", r.from,thread.account,thread.thread_id,message))
        }).collect()
    }
}

impl Reply {
    fn refresh(
        &mut self,
        draft: &str,
        task: &str,
        session: &str,
        since: &mut DateTime<Utc>,
        deadline: &mut DateTime<Utc>,
    ) {
        let r = self;
        if !r.awaiting_send() {
            return;
        }
        let Some(item) = r
            .item(draft, task, session)
            .filter(|i| i.task_mail.as_ref().is_some_and(|m| m.server == r.server))
        else {
            r.release = Release::Unwatchable;
            return;
        };
        r.release = match item.status.as_str() {
            "rejected" => Release::Rejected,
            "pending" if item.delivery_uncertain() => Release::Uncertain,
            "pending" if item.error.is_some() || !item.delivery_attempts.is_empty() => {
                Release::Failed
            }
            "pending" => Release::Pending,
            "sent"
                if item.delivery_confirmed()
                    && item.resolved_by() == crate::closure::Actor::Owner =>
            {
                r.release = Release::Unwatchable;
                let Some(at) = item.resolved_at.and_then(|at| at.parse().ok()) else {
                    return;
                };
                *since = at;
                let Some(end) = r.deadline(at) else {
                    return;
                };
                *deadline = end;
                let Some(sent) = item.mail_receipt else {
                    return;
                };
                if item
                    .task_mail
                    .as_ref()
                    .and_then(|m| m.work.as_ref())
                    .is_some_and(|w| w.request.is_some())
                    && (sent.recipients.len() != 1
                        || item.args["account"] != sent.account
                        || !pointer(&sent.thread_id)
                        || !pointer(&sent.message_id))
                {
                    return;
                }
                r.thread = Some(Thread {
                    account: sent.account,
                    thread_id: sent.thread_id,
                    message_id: sent.message_id,
                });
                if sent
                    .recipients
                    .iter()
                    .any(|s| s.trim().eq_ignore_ascii_case(&r.from))
                {
                    Release::Sent
                } else {
                    Release::RecipientRemoved
                }
            }
            _ => Release::Unwatchable,
        };
    }

    async fn read(
        &self,
        since: DateTime<Utc>,
        clients: &[std::sync::Arc<crate::mcp::McpClient>],
    ) -> Result<Arrivals, Failure> {
        let r = self;
        if !r.watching() {
            return Err(Failure::Unavailable);
        }
        let t = r.thread.as_ref().ok_or(Failure::Unavailable)?;
        let client = clients
            .iter()
            .find(|c| c.name() == r.server)
            .ok_or(Failure::Unavailable)?;
        let data = client
            .harness_request(
                ARRIVALS,
                serde_json::json!({"account":t.account,"thread_id":t.thread_id,"after":since}),
            )
            .await
            .map_err(|_| Failure::Provider)?;
        serde_json::from_value(data).map_err(|_| Failure::Provider)
    }

    fn sample(
        &mut self,
        since: DateTime<Utc>,
        sample: Result<Arrivals, Failure>,
        now: DateTime<Utc>,
        problems: &mut u8,
        checked: &mut Option<Check>,
    ) {
        let r = self;
        let Some(t) = r.thread.as_ref() else { return };
        let valid = sample.ok().filter(|a| {
            a.account == t.account
                && a.thread_id == t.thread_id
                && a.messages.len() <= 10000
                && a.messages.iter().all(|m| match m {
                    Arrival::Message { id, sender, .. } => pointer(id) && !sender.trim().is_empty(),
                    Arrival::Other { other_id } => pointer(other_id),
                })
        });
        let result = if let Some(a) = valid {
            *problems = 0;
            for m in a.messages {
                let id = match m {
                    Arrival::Other { other_id } => other_id,
                    Arrival::Message {
                        id,
                        sender,
                        automatic,
                        received,
                    } => {
                        if received <= since || id == t.message_id {
                            continue;
                        }
                        if r.answer.as_ref() == Some(&id) {
                            continue;
                        }
                        if r.answer.is_none()
                            && !automatic
                            && sender.trim().eq_ignore_ascii_case(&r.from)
                        {
                            r.answer = Some(id);
                            continue;
                        }
                        id
                    }
                };
                if id != t.message_id && r.seen.insert(id) {
                    r.count += 1
                }
            }
            if r.answer.is_some() {
                ResultOfCheck::Fired
            } else {
                ResultOfCheck::NotYet
            }
        } else {
            *problems = problems.saturating_add(1);
            ResultOfCheck::CannotCheck
        };
        *checked = Some(Check { at: now, result });
    }
}

impl WorkflowStore {
    pub(super) fn log_mail(
        &self,
        w: &Workflow,
        ids: &[String],
        answered: bool,
        now: DateTime<Utc>,
    ) {
        let Some(wait) = &w.wait else { return };
        for id in ids {
            if let Some(e) = wait.outreach.iter().find(|e| e.draft == *id) {
                self.log_reply(id, &e.reply, e.since, answered, now);
            } else if let Some(r) = &wait.reply {
                self.log_reply(id, r, wait.since, answered, now);
            }
        }
    }
    fn log_reply(
        &self,
        id: &str,
        r: &Reply,
        since: DateTime<Utc>,
        answered: bool,
        now: DateTime<Utc>,
    ) {
        use crate::mail_events::{ANSWER_ARRIVED, REQUEST_SENT};
        let Some(t) = &r.thread else { return };
        let (event, message, at) = if answered {
            (ANSWER_ARRIVED, r.answer.as_ref(), now)
        } else {
            (REQUEST_SENT, Some(&t.message_id), since)
        };
        let Some(message) = message else { return };
        self.log_event(id, t, event, Some(message), at)
    }

    pub(super) fn log_event(
        &self,
        id: &str,
        t: &Thread,
        event: &str,
        message: Option<&str>,
        at: DateTime<Utc>,
    ) {
        use crate::mail_events::{Line, Store};
        let log = match self.root.parent() {
            Some(home) if self.root.ends_with("workflows") => Store::in_home(home),
            _ => Store::in_home(&self.root),
        };
        let line = Line {
            task: None,
            reason: None,
            v: 1,
            event: event.into(),
            at: at.to_rfc3339(),
            account: Some(t.account.clone()),
            thread_id: t.thread_id.clone(),
            message_id: message.map(String::from),
            outbox_item: Some(id.to_owned()),
            arrived_at: None,
            bucket: None,
            rule: None,
            request_type: None,
            proposed: None,
            tags: vec![],
            author: None,
            edited: false,
        };
        if let Err(e) = log.append(&[line]) {
            tracing::warn!("Could not record {event} for draft {id}: {e:#}")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        closure::Actor,
        outbox::{MailReceipt, Provenance, TaskMail},
    };
    use serde_json::json;

    const TARGET: &str = "crew@example.org";
    const TASK: &str = "task-crates";

    struct Case {
        dir: crate::testdir::TestDir,
        store: WorkflowStore,
        questions: QuestionStore,
        out: OutboxStore,
        id: String,
        route: MailRoute,
        now: DateTime<Utc>,
        rings: usize,
    }
    impl Case {
        fn new(tool: &str) -> Self {
            let dir = crate::testdir::TestDir::new("reply");
            let store = WorkflowStore::at(dir.join("workflows"));
            let questions = QuestionStore::open(dir.join("questions")).unwrap();
            let out = OutboxStore::open(dir.join("drafts")).unwrap();
            let route = MailRoute {
                root: out.root().into(),
                zone: Some("America/New_York".into()),
                servers: BTreeMap::from([(tool.into(), "mail".into())]),
            };
            let draft = out
                .stage_as(
                    Author::Model,
                    tool,
                    OutboxKind::Message,
                    if tool == "mail_reply" {
                        json!({"thread_id":"orig"})
                    } else {
                        json!({"to":"shop@example.org","bcc":"CREW@example.org"})
                    },
                    Taint::default(),
                    Provenance {
                        session_id: Some("chat".into()),
                        ..Default::default()
                    },
                    None,
                    Some(TaskMail {
                        work: None,
                        task: TASK.into(),
                        server: "mail".into(),
                    }),
                )
                .unwrap();
            Self {
                dir,
                store,
                out,
                id: draft.id,
                route,
                questions,
                now: Utc::now() - Duration::days(45),
                rings: 0,
            }
        }
        fn wait(&self, task: &str, session: &str, from: &str) -> Result<Wait> {
            let mut w = Wait::parse(
                json!({"kind":"reply","draft":self.id,"then":"Check the order.","from":from}),
                task,
                session,
                Taint::default(),
                self.now,
            )?;
            w.bind_reply(task, Some(&self.route))?;
            Ok(w)
        }
        fn park(&self) {
            let run = self
                .store
                .start_task(TASK, "Check", "chat", &self.dir, StartedBy::Owner, self.now)
                .unwrap();
            self.store
                .update(TASK, |w| w.set_wait(self.wait(TASK, "chat", TARGET)?))
                .unwrap();
            self.store
                .finish_task(
                    TASK,
                    run.run_id(),
                    false,
                    vec![self.id.clone()],
                    vec![],
                    self.now,
                )
                .unwrap();
        }
        fn row(&self) -> Workflow {
            self.store.get(TASK).unwrap()
        }
        fn saved(&self) -> Wait {
            self.row().wait.unwrap()
        }
        fn board() -> Value {
            json!({"items":[{"id":TASK,"status":"waiting"}]})
        }
        fn pass(&mut self) -> Option<Claim> {
            self.store
                .check_wait(
                    &self.row(),
                    &self.questions,
                    &Self::board(),
                    self.now,
                    true,
                    |_| self.rings += 1,
                )
                .unwrap()
        }
        fn send(&mut self, to: Option<&str>) {
            self.out.begin_delivery(&self.id).unwrap();
            let item = self
                .out
                .resolve_with_receipt(
                    &self.id,
                    "sent",
                    None,
                    Some("thread in prose".into()),
                    Actor::Owner,
                    to.map(|to| MailReceipt {
                        account: "work".into(),
                        thread_id: "thread123".into(),
                        message_id: "outgoing".into(),
                        recipients: vec![to.into()],
                    }),
                )
                .unwrap();
            self.now = item.resolved_at.unwrap().parse().unwrap();
            assert!(self.pass().is_none());
        }
        fn poll(&mut self, rows: Value) -> Option<Claim> {
            self.now += CHECK_INTERVAL;
            let token = self
                .store
                .reserve_check(&self.row(), &Self::board(), self.now)
                .unwrap()
                .unwrap();
            let sample = serde_json::from_value(
                json!({"account":"work","thread_id":"thread123","messages":rows}),
            )
            .map(Sample::Arrivals)
            .map_err(|_| Failure::Provider);
            self.store
                .finish_poll(TASK, &token, self.now, Some(sample))
                .unwrap();
            self.pass()
        }
        fn ask(&self) -> Question {
            self.questions.open_items().unwrap().pop().unwrap()
        }
    }

    #[test]
    fn only_this_tasks_mail_and_one_original_recipient() {
        let c = Case::new("mail_send");
        assert!(c.wait(TASK, "chat", TARGET).is_ok());
        assert!(c.wait("other", "chat", TARGET).is_err());
        assert!(c.wait(TASK, "other", TARGET).is_err());
        for from in [
            "rew@example.org",
            "crew@example.org,shop@example.org",
            "<crew@example.org>",
            "x\n@example.org",
        ] {
            assert!(c.wait(TASK, "chat", from).is_err());
        }
        assert!(Case::new("mail_forward")
            .wait(TASK, "chat", TARGET)
            .is_err());
        for days in [0, 91] {
            assert!(Reply::new(Some(TARGET.into()), Some(days)).is_err());
        }
        assert_eq!(Reply::new(Some(TARGET.into()), Some(90)).unwrap().days, 90);
        // Each refusal names the field that is wrong.
        for (key, value, says) in [
            (
                "deadline",
                json!(c.now + Duration::days(3)),
                "no `deadline`",
            ),
            ("draft", Value::Null, "needs `draft`"),
            ("from", Value::Null, "needs `from`"),
            ("watching", json!("the answer"), "takes no `watching`"),
            ("draft", json!("the mail to the crew"), "`draft` must be"),
        ] {
            let mut input = json!({"kind":"reply","draft":c.id,"then":"Check.","from":TARGET});
            input[key] = value;
            let why = Wait::parse(input, TASK, "chat", Taint::default(), c.now).unwrap_err();
            assert!(why.to_string().contains(says), "{why:#}");
        }
    }

    #[test]
    fn release_starts_the_only_clock_and_preserves_wall_time_across_dst() {
        let mut c = Case::new("mail_send");
        c.park();
        c.now += Duration::days(40);
        assert!(c.pass().is_none());
        assert_eq!(c.rings, 0);
        assert!(c.saved().line().contains("Waiting for you to send"));
        assert!(c.saved().due_at().is_none());
        c.send(Some(TARGET));
        let wait = c.saved();
        assert_eq!(wait.since, c.now);
        assert_eq!(
            wait.deadline,
            working_days(c.now, chrono_tz::America::New_York, 5).unwrap()
        );
        let start = "2026-03-06T18:00:00Z".parse().unwrap();
        let end = wait.reply.unwrap().deadline(start).unwrap();
        assert_eq!(end.to_rfc3339(), "2026-03-13T17:00:00+00:00");
        assert_eq!(c.rings, 0);
    }

    #[test]
    fn uncertainty_failure_and_rejection_start_no_clock() {
        let mut c = Case::new("mail_reply");
        c.park();
        c.out.begin_delivery(&c.id).unwrap();
        c.pass();
        assert!(c.saved().line().contains("unknown"));
        assert!(c.out.begin_delivery(&c.id).is_err());
        c.out.record_not_dispatched(&c.id, "failed").unwrap();
        c.pass();
        assert!(c.saved().line().contains("failed"));
        assert!(c.saved().due_at().is_none());
        c.out
            .resolve(&c.id, "rejected", None, Actor::Owner)
            .unwrap();
        assert!(c.pass().is_none());
        assert_eq!(c.row().state, "awaiting_owner");
        assert_eq!(c.saved().state, State::Cancelled);
        assert_eq!(c.rings, 0);
    }

    #[test]
    fn edited_recipient_and_old_server_ask_at_once_without_reading_prose() {
        for tool in ["mail_send", "mail_reply"] {
            for to in [None, Some("else@example.org")] {
                let mut c = Case::new(tool);
                c.park();
                c.out
                    .update_args(&c.id, json!({"to":"else@example.org"}), Actor::Owner)
                    .unwrap();
                c.send(to);
                c.pass();
                assert_eq!(c.rings, 1);
                assert!(c.saved().due_at().is_none());
                assert!(c.ask().question.contains("cannot watch"));
                assert!(!c.ask().question.contains("thread in prose"));
                assert_eq!(c.ask().options, [CONTINUE, STOP]);
            }
        }
    }

    #[test]
    fn planned_mail_wakes_only_for_the_address_on_its_receipt() {
        let mut c = Case::new("mail_send");
        let review = crate::work_brief::execution::Review {
            reminder: None,
            item: "fern".into(),
            request: Some("room".into()),
            done_when: None,
            allowed: vec![TARGET.into()],
            outside: vec![],
            blanks: vec![],
            located: vec![],
        };
        let draft=c.out.stage_as(Author::Harness,"mail_send",OutboxKind::Message,
        json!({"to":TARGET,"account":"work","body_markdown":"Which room?","subject":"Room"}),
        crate::agent::unknown_taint(),Provenance{session_id:Some("chat".into()),..Default::default()},None,
        Some(TaskMail{task:TASK.into(),server:"mail".into(),work:Some(review)})).unwrap();
        c.id = draft.id;
        c.park();
        c.send(Some(TARGET));
        let at = c.now + Duration::seconds(1);
        let row = |id: &str, sender: &str| json!({"id":id,"sender":sender,"automatic":false,"received":at});
        assert!(c
            .poll(json!([row("wrong", "other@example.test")]))
            .is_none());
        assert!(c.poll(json!([row("right", TARGET)])).is_some());
        assert_eq!(
            c.saved().matched_answer(),
            Some(("work", "thread123", "right"))
        );
        assert!(c.pass().is_none());
    }

    #[test]
    fn one_question_then_one_armed_wake_and_two_id_only_lines() {
        let mut c = Case::new("mail_reply");
        c.park();
        c.send(Some(TARGET));
        let arrival = |id: &str, sender: &str, automatic: bool, received: DateTime<Utc>| json!({"id":id,"sender":sender,"automatic":automatic,"received":received});
        let at = c.now + Duration::seconds(1);
        assert!(c
            .poll(json!([arrival("early", TARGET, false, c.now)]))
            .is_none());
        assert_eq!(c.rings, 0);
        let auto = arrival("auto", TARGET, true, at);
        assert!(c.poll(json!([auto])).is_none());
        let first = c.ask();
        assert_eq!(first.options, [KEEP, CONTINUE, STOP]);
        assert!(c
            .poll(json!([
                auto,
                arrival("other", "othercrew@example.org", false, at)
            ]))
            .is_none());
        assert_eq!(c.ask().id, first.id);
        assert!(c.ask().question.contains("2 other"));
        assert!(!c.ask().question.contains("othercrew"));
        assert_eq!(c.rings, 1);
        c.poll(json!([arrival("answer", "CREW@example.org", false, at)]))
            .unwrap();
        assert_eq!(
            c.questions.get(&first.id).unwrap().status,
            crate::questions::WITHDRAWN
        );
        assert!(c.pass().is_none());
        assert!(c.saved().due_at().is_none());
        let mut taint = Taint::default();
        let mut wait = c.saved();
        wait.taint = Taint::default();
        let text = wait.opening(&mut taint);
        assert!(taint.trifecta_armed());
        for field in [
            TARGET,
            "thread123",
            "work",
            "message id answer",
            "outside content",
            "mail tools",
        ] {
            assert!(text.contains(field), "{text}")
        }
        let log = crate::mail_events::Store::in_home(&c.dir);
        let kept = log.load().unwrap();
        assert_eq!(kept.lines.len(), 2);
        assert_eq!(
            (kept.counts().request_sent, kept.counts().answer_arrived),
            (1, 1)
        );
        assert!(kept
            .lines
            .iter()
            .all(|l| l.account.as_deref() == Some("work") && l.thread_id == "thread123"));
        assert!(!std::fs::read_to_string(log.path()).unwrap().contains('@'));
        let _run = c
            .store
            .start_task(TASK, "Check", "chat", &c.dir, StartedBy::Owner, c.now)
            .unwrap();
        assert!(c
            .store
            .update(TASK, |w| w.set_wait(c.wait(TASK, "chat", TARGET)?))
            .is_err());
    }

    #[test]
    fn review_delivery_incomplete_rows_only_count_and_deduplicate() {
        let mut c = Case::new("mail_send");
        c.park();
        c.send(Some(TARGET));
        let other = json!({"other_id":"unreadable"});
        for _ in 0..2 {
            assert!(c.poll(json!([other])).is_none());
            assert_eq!(c.saved().problem_checks, 0);
            assert!(c.ask().question.contains("1 other"));
            assert_eq!(c.rings, 1);
        }
        let answer = json!({"id":"answer","sender":TARGET,"automatic":false,"received":c.now});
        assert!(c.poll(json!([other, answer])).is_some());
        assert!(c.questions.open_items().unwrap().is_empty());
    }

    #[test]
    fn a_wrong_thread_or_account_is_a_failed_read_and_unknown_fields_stay_out() {
        let mut c = Case::new("mail_send");
        c.park();
        c.send(Some(TARGET));
        let mut wait = c.saved();
        let at = c.now + CHECK_INTERVAL;
        let message = json!({"id":"answer","sender":TARGET,"automatic":false,"received":at});
        for (account, thread) in [("other", "thread123"), ("work", "other")] {
            let rows = json!({"account":account,"thread_id":thread,"messages":[message]});
            wait.sample_reply(Ok(serde_json::from_value(rows).unwrap()), at);
            assert_eq!(
                wait.checked.as_ref().unwrap().result,
                ResultOfCheck::CannotCheck
            );
            assert!(!wait.observed);
        }
        let mut unexpected = message;
        unexpected["body"] = json!("outside text");
        assert!(serde_json::from_value::<Arrival>(unexpected).is_err());
        assert_eq!(wait.problem_checks, 2);
    }

    #[test]
    fn deadline_reports_only_the_last_successful_negative_and_stop_cancels() {
        for (rows, negative) in [(json!([]), true), (Value::Null, false)] {
            let mut c = Case::new("mail_send");
            c.park();
            c.send(Some(TARGET));
            c.now = c.saved().deadline - CHECK_INTERVAL;
            assert!(c.poll(rows).is_none());
            let q = c.ask();
            assert_eq!(q.question.contains("No reply"), negative);
            assert!(q.question.contains("deadline passed"));
            c.store
                .answer_wait(&c.questions, &q.id, STOP, c.now)
                .unwrap();
            assert_eq!(c.saved().state, State::Cancelled);
            assert!(c.saved().due_at().is_none());
        }
    }

    #[test]
    fn keep_acknowledges_the_messages_and_only_three_consecutive_failures_ask() {
        let mut c = Case::new("mail_send");
        c.park();
        c.send(Some(TARGET));
        let at = c.now;
        let rows = json!([{"id":"other","sender":"other@example.org","automatic":false,"received":at+Duration::seconds(1)}]);
        c.poll(rows.clone());
        c.store
            .answer_wait(&c.questions, &c.ask().id, KEEP, c.now)
            .unwrap();
        c.poll(rows);
        assert_eq!(c.saved().since, at);
        c.poll(Value::Null);
        c.poll(json!([]));
        for _ in 0..2 {
            c.poll(Value::Null);
        }
        assert_eq!(c.rings, 1);
        c.poll(Value::Null);
        assert_eq!(c.rings, 2);
        assert!(c.ask().question.contains("three times"));
        assert!(!c.ask().question.contains("No reply"));
        c.store
            .answer_wait(&c.questions, &c.ask().id, CONTINUE, c.now)
            .unwrap();
        c.pass().unwrap();
        assert!(c
            .saved()
            .opening(&mut Taint::default())
            .contains("could not be checked"));
    }

    #[test]
    fn several_requests_cannot_disappear_on_load() {
        let mut c = Case::new("mail_send");
        c.park();
        c.send(Some(TARGET));
        let mut wire = serde_json::to_value(c.saved()).unwrap();
        // This is the old shape, with the draft and clock on the wait.
        wire.as_object_mut().unwrap().remove("outreach");
        let legacy: Wait = serde_json::from_value(wire.clone()).unwrap();
        assert!(legacy.due_at().is_some());
        let reply = wire.as_object_mut().unwrap().remove("reply").unwrap();
        wire["outreach"] = json!([{"item":"elm","request":"a","draft":c.id,"name":"Ana","reply":reply,"since":c.now,"deadline":c.now,"problems":0,"without":false}]);
        let mut stored = serde_json::to_value(c.row()).unwrap();
        stored["wait"] = wire;
        let path = c.dir.join("workflows").join(format!("{TASK}.json"));
        std::fs::write(&path, serde_json::to_vec(&stored).unwrap()).unwrap();
        assert!(c.saved().line().contains("Waiting for Ana since"));
        stored["wait"]["outreach"][0]["reply"]["release"] = json!("future");
        std::fs::write(&path, serde_json::to_vec(&stored).unwrap()).unwrap();
        assert!(c.saved().due_at().is_none());
        assert!(c.saved().line().contains("Check"));
        stored["wait"]["outreach"][0]["reply"] = json!({});
        std::fs::write(&path, serde_json::to_vec(&stored).unwrap()).unwrap();
        assert_eq!(c.store.readable().unwrap().1.len(), 1);
    }

    fn group(n: usize) -> Case {
        use crate::work_brief::execution::Review;
        let mut c = Case::new("mail_send");
        let run = c
            .store
            .start_task(TASK, "Check", "chat", &c.dir, StartedBy::Owner, c.now)
            .unwrap();
        for i in 0..n {
            let name = [
                "Ana", "Bo", "Cy", "Di", "El", "Fe", "Gi", "Hu", "Io", "Jo", "Ki", "Lu",
            ][i];
            let to = format!("{name}@example.test");
            let draft=c.out.stage_as(Author::Harness,"mail_send",OutboxKind::Message,
                json!({"to":to,"account":"work","subject":"Room","body_markdown":"Which room?"}),
                crate::agent::unknown_taint(),Provenance{session_id:Some("chat".into()),..Default::default()},None,
                Some(TaskMail{task:TASK.into(),server:"mail".into(),work:Some(Review {reminder:None,
                    item:"fern".into(),request:Some(name.into()),done_when:None,allowed:vec![to.clone()],outside:vec![],blanks:vec![],located:vec![]
                })})).unwrap();
            let mut next = Wait::planned_request(TASK, "chat", &c.route, &draft.id, &to).unwrap();
            next.name_request(name);
            c.store.update(TASK, |w| w.set_wait(next)).unwrap();
            c.out.begin_delivery(&draft.id).unwrap();
            c.out
                .resolve_with_receipt(
                    &draft.id,
                    "sent",
                    None,
                    None,
                    Actor::Owner,
                    Some(MailReceipt {
                        account: "work".into(),
                        thread_id: format!("thread{i}"),
                        message_id: format!("out{i}"),
                        recipients: vec![to],
                    }),
                )
                .unwrap();
        }
        c.now = Utc::now();
        c.store
            .finish_task(TASK, run.run_id(), false, vec![], vec![], c.now)
            .unwrap();
        assert!(c.pass().is_none());
        c
    }

    impl Case {
        fn scan(&mut self, answers: &[usize], other: bool) -> Option<Claim> {
            self.now += CHECK_INTERVAL;
            let at = self.now - CHECK_INTERVAL - Duration::seconds(1);
            let at = at.max(self.saved().since + Duration::seconds(1));
            let token = self
                .store
                .reserve_check(&self.row(), &Self::board(), self.now)
                .unwrap()
                .unwrap();
            let rows=self.saved().outreach.iter().enumerate().map(|(i,e)|{
                let mut mail=vec![];
                if answers.contains(&i){
                    mail.push(json!({"id":format!("a{i}"),"sender":e.reply.from,"automatic":false,"received":at}));
                }
                if other {
                    mail.push(json!({"id":"auto","sender":e.reply.from,"automatic":true,"received":at}));
                    mail.push(json!({"id":"someone","sender":"other@example.test","automatic":false,"received":at}));
                }
                (e.draft.clone(),Ok(serde_json::from_value(json!({"account":"work","thread_id":format!("thread{i}"),"messages":mail})).unwrap()))
            }).collect();
            let wire = serde_json::to_value(Sample::Outreach(rows)).unwrap();
            self.store
                .finish_poll(
                    TASK,
                    &token,
                    self.now,
                    Some(Ok(serde_json::from_value(wire).unwrap())),
                )
                .unwrap();
            self.pass()
        }
        fn consume(&mut self, claim: Claim) {
            assert!(self.pass().is_none());
            let run = self
                .store
                .start_task(
                    TASK,
                    "Check",
                    "chat",
                    &self.dir,
                    StartedBy::FollowUp,
                    self.now,
                )
                .unwrap();
            self.store
                .begin_wake(TASK, run.run_id(), &claim.token, self.now)
                .unwrap();
            assert!(self
                .store
                .begin_wake(TASK, run.run_id(), &claim.token, self.now)
                .is_err());
            self.now += CHECK_INTERVAL;
            assert!(self
                .store
                .reserve_check(&self.row(), &Self::board(), self.now)
                .unwrap()
                .is_none());
            self.store
                .finish_task(TASK, run.run_id(), false, vec![], vec![], self.now)
                .unwrap();
        }
    }

    #[test]
    fn several_requests_batch_answers_and_pick_up_mail_received_during_the_run() {
        let mut c = group(3);
        assert!(c
            .saved()
            .line()
            .starts_with("Waiting for Ana, Bo and Cy since "));
        let deadline = c.saved().outreach[2].deadline;
        let claim = c.scan(&[0, 1], false).unwrap();
        let opening = c.saved().opening(&mut Taint::default());
        for id in ["a0", "a1"] {
            assert!(opening.contains(id));
        }
        c.consume(claim);
        assert_eq!(c.row().state, "waiting");
        assert_eq!(c.saved().outreach[2].deadline, deadline);
        assert_eq!(c.saved().line(), "Ana and Bo answered. Waiting for Cy.");
        let claim = c.scan(&[0, 1, 2], false).unwrap();
        c.consume(claim);
        assert!(!c.row().waiting());
        let events = crate::mail_events::Store::in_home(&c.dir).load().unwrap();
        assert_eq!(events.lines.len(), 6);
    }

    #[test]
    fn several_requests_allow_all_twelve_wakes() {
        let mut c = group(12);
        for i in 0..12 {
            let claim = c.scan(&[i], false).unwrap();
            c.consume(claim);
        }
        assert_eq!(c.rings, 0);
    }

    #[test]
    fn several_requests_keep_one_ask_per_thread_and_cancel_together() {
        for outside in [true, false] {
            let mut c = group(2);
            assert!(c.scan(&[], true).is_none());
            assert!(c.scan(&[], true).is_none());
            assert_eq!(c.questions.open_items().unwrap().len(), 2);
            assert_eq!(c.rings, 2);
            let board = if outside {
                json!({"items":[{"id":TASK,"status":"done"}]})
            } else {
                c.store
                    .update(TASK, |w| {
                        w.cancel_wait();
                        Ok(())
                    })
                    .unwrap();
                Case::board()
            };
            c.store
                .check_wait(&c.row(), &c.questions, &board, c.now, true, |_| panic!())
                .unwrap();
            assert!(c.questions.open_items().unwrap().is_empty());
            assert!(c.saved().due_at().is_none());
        }
    }

    #[test]
    fn several_requests_deadline_decision_belongs_to_the_people_shown() {
        for answer in [KEEP, CONTINUE, STOP] {
            let mut c = group(2);
            let later = c.saved().outreach[1].deadline;
            c.store
                .update(TASK, |w| {
                    w.wait.as_mut().unwrap().outreach[0].deadline = c.now;
                    Ok(())
                })
                .unwrap();
            assert!(c.pass().is_none());
            let q = c.ask();
            assert!(q.question.contains("Ana") && !q.question.contains("Bo"));
            c.store
                .answer_wait(&c.questions, &q.id, answer, c.now)
                .unwrap();
            assert_eq!(c.saved().outreach[1].deadline, later);
            if answer == CONTINUE {
                let claim = c.pass().unwrap();
                c.consume(claim);
                assert!(c.row().waiting());
            } else if answer == KEEP {
                assert!(c.saved().outreach[0].deadline > c.now);
            } else {
                assert!(!c.row().waiting());
            }
        }
    }

    #[test]
    fn several_requests_ask_for_a_second_answer_but_never_spend_another_wake() {
        let mut c = group(2);
        let claim = c.scan(&[0], false).unwrap();
        c.consume(claim);
        for _ in 0..2 {
            c.now += CHECK_INTERVAL;
            let token = c
                .store
                .reserve_check(&c.row(), &Case::board(), c.now)
                .unwrap()
                .unwrap();
            let rows=c.saved().outreach.iter().enumerate().map(|(i,e)|{
                let messages=if i==0 {json!([{"sender":e.reply.from,"automatic":false,"id":"second","received":c.now}])} else {json!([])};
                (e.draft.clone(),Ok(serde_json::from_value(json!({"account":"work","thread_id":format!("thread{i}"),"messages":messages})).unwrap()))
            }).collect();
            c.store
                .finish_poll(TASK, &token, c.now, Some(Ok(Sample::Outreach(rows))))
                .unwrap();
            assert!(c.pass().is_none());
        }
        assert_eq!(c.rings, 1);
        assert_eq!(c.saved().outreach[0].reply.answer.as_deref(), Some("a0"));
        let q = c.ask();
        assert!(q.question.contains("Ana"));
        c.store
            .answer_wait(&c.questions, &q.id, KEEP, c.now)
            .unwrap();
        assert!(c.pass().is_none());
        assert!(c.questions.open_items().unwrap().is_empty());
    }

    #[test]
    fn several_requests_wrong_pointer_or_unreadable_peer_cannot_hide_an_answer() {
        let mut c = group(3);
        c.now += CHECK_INTERVAL;
        let token = c
            .store
            .reserve_check(&c.row(), &Case::board(), c.now)
            .unwrap()
            .unwrap();
        let rows=c.saved().outreach.iter().enumerate().map(|(i,e)|{
            let messages=json!([{"sender":e.reply.from,"automatic":false,"id":format!("id{i}"),"received":c.now}]);
            (e.draft.clone(), if i==1 {Err(Failure::Provider)} else {Ok(serde_json::from_value(json!({"account":"work","thread_id":"thread2","messages":messages})).unwrap())})
        }).collect();
        c.store
            .finish_poll(TASK, &token, c.now, Some(Ok(Sample::Outreach(rows))))
            .unwrap();
        let claim = c.pass().unwrap();
        c.consume(claim);
        let w = c.saved();
        assert_eq!(w.line(), "Cy answered. Waiting for Ana and Bo.");
        assert!(w.outreach[0].unread() && w.outreach[1].unread());
        assert!(w.outreach[2].reply.answer.is_some());
    }

    #[test]
    fn reminder_is_staged_once_per_silent_person_and_rejection_asks_again() {
        let mut c = group(3);
        let claim = c.scan(&[1], false).unwrap();
        c.consume(claim);
        c.store
            .update(TASK, |w| {
                for e in &mut w.wait.as_mut().unwrap().outreach {
                    e.deadline = c.now;
                }
                Ok(())
            })
            .unwrap();
        assert!(c.scan(&[1], false).is_none());
        let q = c.ask();
        assert!(q.options.iter().any(|s| s == "Draft a reminder"));
        let before = c.saved();
        c.store
            .answer_wait(&c.questions, &q.id, "Draft a reminder", c.now)
            .unwrap();
        // Reopen the same durable decision after a lost workflow write.
        c.store
            .update(TASK, |w| {
                w.wait = Some(before);
                Ok(())
            })
            .unwrap();
        assert!(c.pass().is_none());
        assert!(c.saved().pending_reminder(&c.out).unwrap().is_some());
        assert!(c.pass().is_none());
        let drafts: Vec<_> = c
            .out
            .items_strict()
            .unwrap()
            .into_iter()
            .filter(|d| d.tool == "mail_reply")
            .collect();
        assert_eq!(drafts.len(), 2);
        assert!(c.questions.open_items().unwrap().is_empty());
        for d in &drafts {
            assert_eq!(d.author(), Author::Harness);
            assert_eq!(d.status, "pending");
            assert!(d.delivery_attempts.is_empty());
            let (i, to) = match d.args["thread_id"].as_str().unwrap() {
                "thread0" => (0, "Ana@example.test"),
                "thread2" => (2, "Cy@example.test"),
                _ => panic!("wrong thread"),
            };
            assert_eq!(
                d.args,
                json!({"account":"work","thread_id":format!("thread{i}"),"message_id":format!("out{i}"),
                "reply_all":false,"from_only":false,"body_markdown":"Hello,\n\nI wanted to check whether you had a chance to look at my message below. Thank you."})
            );
            let review = d.work_review().unwrap();
            let held = json!({"to":[to],"cc":[]});
            review.check(d, Some(&held), &[]).unwrap();
            for list in [
                None,
                Some(json!({"to":["extra@example.test"]})),
                Some(json!({"to":[to],"cc":["extra@example.test"]})),
            ] {
                assert!(review
                    .check(d, list.as_ref(), &["extra@example.test".into()])
                    .is_err());
            }
            for (k, value) in [
                ("body_markdown", json!("changed")),
                ("reply_all", json!(true)),
                ("bcc", json!("extra@example.test")),
                ("message_id", json!("new")),
            ] {
                let mut edited = d.clone();
                edited.args[k] = value;
                assert!(review.check(&edited, Some(&held), &[]).is_err());
            }
            let mut changed = d.clone();
            changed.args_before["thread_id"] = json!("moved");
            assert!(review.check(&changed, Some(&held), &[]).is_err());
            changed.args["thread_id"] = json!("moved");
            changed.args["body_markdown"] = json!("changed");
            changed.args_before = changed.args.clone();
            assert!(review.check(&changed, Some(&held), &[]).is_err());
            if i == 0 {
                c.out
                    .resolve(&d.id, "rejected", None, Actor::Owner)
                    .unwrap();
            } else {
                c.out.begin_delivery(&d.id).unwrap();
                c.out
                    .resolve_with_receipt(
                        &d.id,
                        "sent",
                        None,
                        None,
                        Actor::Owner,
                        Some(MailReceipt {
                            account: "work".into(),
                            thread_id: "thread2".into(),
                            message_id: "again".into(),
                            recipients: vec![to.into()],
                        }),
                    )
                    .unwrap();
            }
        }
        c.pass();
        assert!(c.saved().outreach[2].deadline > c.now);
        assert_eq!(
            c.saved().outreach[2]
                .reply
                .thread
                .as_ref()
                .unwrap()
                .thread_id,
            "thread2"
        );
        let q = c.ask();
        assert!(q.question.contains("Ana") && !q.question.contains("Cy"));
        assert!(q.options.iter().any(|s| s == "Draft a reminder"));
        c.store
            .answer_wait(&c.questions, &q.id, CONTINUE, c.now)
            .unwrap();
        let claim = c.pass().unwrap();
        c.consume(claim);
        c.now += Duration::days(10);
        c.scan(&[], false);
        let q = c.ask();
        assert!(q.question.contains("Cy") && !q.options.iter().any(|s| s == "Draft a reminder"));
    }

    #[test]
    fn reminder_review_does_not_hold_up_an_answer() {
        let mut c = group(1);
        c.now += Duration::days(10);
        c.scan(&[], false);
        let q = c.ask();
        c.store
            .answer_wait(&c.questions, &q.id, REMIND, c.now)
            .unwrap();
        let claim = c.scan(&[0], false).unwrap();
        c.consume(claim);
        assert!(!c.row().waiting());
        assert!(c
            .out
            .items_strict()
            .unwrap()
            .iter()
            .any(|d| d.tool == "mail_reply" && d.delivery_attempts.is_empty()));
    }
    #[test]
    fn a_reminder_draft_that_is_gone_does_not_hold_up_an_answer() {
        let mut c = group(2);
        c.now += Duration::days(10);
        c.scan(&[], false);
        let q = c.ask();
        c.store
            .answer_wait(&c.questions, &q.id, REMIND, c.now)
            .unwrap();
        for d in c.out.items_strict().unwrap() {
            if d.tool == "mail_reply" {
                std::fs::remove_file(c.out.root().join(format!("{}.json", d.id))).unwrap();
            }
        }
        // Asked again, and offered no second reminder: the first may have gone.
        assert!(c.scan(&[], false).is_none());
        assert!(!c.ask().options.iter().any(|s| s == REMIND));
        assert!(c.scan(&[0], false).is_some());
    }

    /// The answer is on disk before the reminder is staged, and is replayed
    /// every pass, so a request draft that is gone must not end the wait.
    #[test]
    fn a_reminder_that_cannot_be_drafted_does_not_hold_up_an_answer() {
        let mut c = group(2);
        c.now += Duration::days(10);
        c.scan(&[], false);
        let q = c.ask();
        let first = c.saved().outreach[0].draft.clone();
        std::fs::remove_file(c.out.root().join(format!("{first}.json"))).unwrap();
        c.store
            .answer_wait(&c.questions, &q.id, REMIND, c.now)
            .unwrap();
        assert!(c.saved().outreach[0].reminder.is_none());
        assert!(c.saved().outreach[1].reminder.is_some());
        assert!(c.pass().is_none());
        let q = c.ask();
        assert!(q.question.contains("Ana") && !q.question.contains("Bo"));
        assert!(!q.options.iter().any(|s| s == REMIND));
        assert!(c.scan(&[0], false).is_some());
    }

    /// Ten refused starts name nobody, so the question offers only what the
    /// wait can do: go on waiting, each request on its own clock, or stop.
    #[test]
    fn a_question_that_names_nobody_offers_no_way_on_without_them() {
        let mut c = group(2);
        let clocks =
            |c: &Case| -> Vec<_> { c.saved().outreach.iter().map(|e| e.deadline).collect() };
        let before = clocks(&c);
        c.store
            .update(TASK, |w| {
                w.wait.as_mut().unwrap().refusals = MAX_REFUSALS;
                Ok(())
            })
            .unwrap();
        assert!(c.pass().is_none());
        let q = c.ask();
        assert_eq!(q.options, [KEEP, STOP]);
        assert!(!q.question.contains("You chose"), "{}", q.question);
        c.store
            .answer_wait(&c.questions, &q.id, KEEP, c.now)
            .unwrap();
        assert!(c.pass().is_none());
        assert!(c.questions.open_items().unwrap().is_empty());
        assert_eq!(clocks(&c), before);
        assert!(c.scan(&[0], false).is_some());
    }

    /// An ordinary wait on one reply, whose draft has gone from the outbox.
    #[test]
    fn a_missing_original_draft_does_not_silence_the_deadline() {
        let mut c = Case::new("mail_send");
        c.park();
        c.send(Some(TARGET));
        c.pass();
        std::fs::remove_file(c.out.root().join(format!("{}.json", c.id))).unwrap();
        c.now += Duration::days(10);
        assert!(c.pass().is_none());
        assert!(c.ask().question.contains("What should happen next?"));
    }

    #[test]
    fn a_waiting_line_names_the_owners_day() {
        let c = group(1);
        c.store
            .update(TASK, |w| {
                let wait = w.wait.as_mut().unwrap();
                wait.outreach[0].reply.zone = Some("America/New_York".into());
                wait.since = "2026-12-24T02:00:00Z".parse().unwrap();
                Ok(())
            })
            .unwrap();
        assert_eq!(c.saved().line(), "Waiting for Ana since Wed");
    }

    #[test]
    fn going_on_without_the_last_person_leaves_nobody_to_name_or_ask_about() {
        let mut c = group(1);
        c.now += Duration::days(10);
        c.scan(&[], false);
        let q = c.ask();
        c.store
            .update(TASK, |w| {
                w.wait.as_mut().unwrap().outreach[0].reply.count = 2;
                Ok(())
            })
            .unwrap();
        c.store
            .answer_wait(&c.questions, &q.id, CONTINUE, c.now)
            .unwrap();
        assert_eq!(c.saved().people(), None);
        assert_eq!(c.saved().line(), "Going on without an answer.");
        assert!(c.pass().is_some());
        assert!(c.questions.open_items().unwrap().is_empty());
    }

    #[test]
    fn an_idle_pass_over_several_requests_writes_nothing() {
        let mut c = group(3);
        c.scan(&[], false);
        let path = c.dir.join("workflows").join(format!("{TASK}.json"));
        let at = || std::fs::metadata(&path).unwrap().modified().unwrap();
        let before = at();
        assert!(c.pass().is_none());
        assert_eq!(at(), before);
    }

    #[test]
    fn reminder_also_follows_an_old_single_request_receipt() {
        let mut c = group(1);
        c.store
            .update(TASK, |w| {
                let wait = w.wait.as_mut().unwrap();
                wait.reply = Some(wait.outreach.pop().unwrap().reply);
                wait.deadline = c.now;
                wait.checked = Some(Check {
                    at: c.now,
                    result: ResultOfCheck::NotYet,
                });
                Ok(())
            })
            .unwrap();
        assert!(c.pass().is_none());
        let q = c.ask();
        assert!(q.options.iter().any(|o| o == REMIND));
        c.store
            .answer_wait(&c.questions, &q.id, REMIND, c.now)
            .unwrap();
        assert!(c.saved().pending_reminder(&c.out).unwrap().is_some());
    }
}
