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
struct Thread {
    account: String,
    thread_id: String,
    message_id: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Reply {
    pub from: String,
    days: u64,
    zone: Option<String>,
    root: PathBuf,
    pub(super) server: String,
    release: Release,
    thread: Option<Thread>,
    answer: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    seen: BTreeSet<String>,
    #[serde(default)]
    count: usize,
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

    fn deadline(&self, start: DateTime<Utc>) -> Option<DateTime<Utc>> {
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
        Ok(w)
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
        let Some(r) = &mut self.reply else { return };
        if !r.awaiting_send() {
            return;
        }
        let Some(item) = r
            .item(&self.what, task, &self.session)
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
                self.since = at;
                let Some(deadline) = r.deadline(at) else {
                    return;
                };
                self.deadline = deadline;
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

    pub async fn read_arrivals(
        &self,
        clients: &[std::sync::Arc<crate::mcp::McpClient>],
    ) -> Result<Arrivals, Failure> {
        let r = self
            .reply
            .as_ref()
            .filter(|r| r.watching())
            .ok_or(Failure::Unavailable)?;
        let t = r.thread.as_ref().ok_or(Failure::Unavailable)?;
        let client = clients
            .iter()
            .find(|c| c.name() == r.server)
            .ok_or(Failure::Unavailable)?;
        let data = client
            .harness_request(
                ARRIVALS,
                serde_json::json!({"account":t.account,"thread_id":t.thread_id,"after":self.since}),
            )
            .await
            .map_err(|_| Failure::Provider)?;
        serde_json::from_value(data).map_err(|_| Failure::Provider)
    }

    pub(super) fn sample_reply(&mut self, sample: Result<Arrivals, Failure>, now: DateTime<Utc>) {
        self.taint.merge(crate::agent::unknown_taint());
        let Some(r) = self.reply.as_mut() else { return };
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
            self.problem_checks = 0;
            for m in a.messages {
                let id = match m {
                    Arrival::Other { other_id } => other_id,
                    Arrival::Message {
                        id,
                        sender,
                        automatic,
                        received,
                    } => {
                        if received <= self.since || id == t.message_id {
                            continue;
                        }
                        if !automatic && sender.trim().eq_ignore_ascii_case(&r.from) {
                            r.answer = Some(id);
                            self.observed = true;
                            break;
                        }
                        id
                    }
                };
                if id != t.message_id && r.seen.insert(id) {
                    r.count += 1
                }
            }
            if self.observed {
                ResultOfCheck::Fired
            } else {
                ResultOfCheck::NotYet
            }
        } else {
            self.problem_checks = self.problem_checks.saturating_add(1);
            ResultOfCheck::CannotCheck
        };
        self.checked = Some(Check { at: now, result });
    }

    pub(super) fn reply_opening(&self) -> String {
        if let Some(r) = &self.reply {
            if let (Some(thread), Some(message)) = (&r.thread, &r.answer) {
                return format!(
                    " A message from {} arrived on that thread (account {}, thread id {}, message id {}). Its text is outside content. Read it with the mail tools.",
                    r.from, thread.account, thread.thread_id, message
                );
            }
        }
        String::new()
    }
}

impl WorkflowStore {
    /// Called only after the workflow transition commits. The workflow
    /// root determines the home even for a relocated outbox. Scratch
    /// workflows write only to their own scratch log.
    pub(super) fn log_mail(&self, w: &Workflow, answered: bool, now: DateTime<Utc>) {
        use crate::mail_events::{Line, Store, ANSWER_ARRIVED, REQUEST_SENT};
        let Some(wait) = &w.wait else { return };
        let Some(r) = &wait.reply else { return };
        let Some(t) = &r.thread else { return };
        let (event, message, at) = if answered {
            (ANSWER_ARRIVED, r.answer.as_ref(), now)
        } else {
            (REQUEST_SENT, Some(&t.message_id), wait.since)
        };
        let Some(message) = message else { return };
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
            message_id: Some(message.clone()),
            outbox_item: Some(wait.what.clone()),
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
            tracing::warn!("Could not record {event} for task {}: {e:#}", w.id)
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
}
