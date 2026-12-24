//! A deadline decision may stage once. Only an outbox release can send.
use super::*;
use crate::outbox::{Author, OutboxItem, OutboxKind, OutboxStore, Provenance};
use crate::work_brief::execution::Review;

pub(super) const REMIND: &str = "Draft a reminder";
const BODY: &str =
    "Hello,\n\nI wanted to check whether you had a chance to look at my message below. Thank you.";

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Reminder {
    pub original: String,
    question: String,
}

fn arguments(account: &str, thread: &str, message: &str) -> Value {
    serde_json::json!({"account":account,"thread_id":thread,"message_id":message,"reply_all":false,"from_only":false,"body_markdown":BODY})
}

impl Reminder {
    pub(crate) fn check(
        &self,
        d: &OutboxItem,
        held: Option<&Value>,
        review: &Review,
    ) -> Result<()> {
        let args = &d.args_before;
        let account = args["account"]
            .as_str()
            .context("Missing reminder account.")?;
        let thread = args["thread_id"]
            .as_str()
            .context("Missing outreach thread.")?;
        let message = args["message_id"]
            .as_str()
            .context("Missing outgoing message.")?;
        ensure!(
            d.author() == Author::Harness
                && d.tool.rsplit("__").next() == Some("mail_reply")
                && d.args == arguments(account, thread, message)
                && d.args == *args
                && review.request.is_none()
                && review.done_when.is_none()
                && review.allowed.len() == 1,
            "The reminder changed. Nothing was sent."
        );
        let list = held.context("Review the reminder recipient before sending.")?;
        ensure!(
            list["to"].as_array().is_some_and(|a| a.len() == 1
                && a[0]
                    .as_str()
                    .is_some_and(|s| s.eq_ignore_ascii_case(&review.allowed[0])))
                && ["cc", "bcc"].iter().all(|key| list
                    .get(key)
                    .is_none_or(|v| v.as_array().is_some_and(Vec::is_empty))),
            "Send the reminder only to the person asked."
        );
        Ok(())
    }
}

pub(super) struct Nudge {
    pub draft: String,
    pub at: DateTime<Utc>,
    pub message: Option<String>,
    pub thread: super::reply::Thread,
}

impl Outreach {
    pub(super) fn can_remind(&self, now: DateTime<Utc>) -> bool {
        self.silent()
            && self.deadline <= now
            && !self.unread()
            && self.reminder.is_none()
            && !self.nudged
    }

    /// The question id survives a crash between staging and saving the workflow.
    pub(super) fn remind(&mut self, task: &str, session: &str, question: &str) -> Result<()> {
        let out = OutboxStore::open(&self.reply.root)?;
        let _lock = out.lock()?;
        let original = out
            .item_exact(&self.draft)?
            .context("Missing request draft.")?;
        let receipt = original
            .mail_receipt
            .as_ref()
            .context("Missing request receipt.")?;
        let thread = self
            .reply
            .thread
            .as_ref()
            .context("Missing request thread.")?;
        let mut mail = original
            .task_mail
            .clone()
            .context("Missing request task.")?;
        let review = mail.work.as_mut().context("Missing request review.")?;
        ensure!(
            original.author() == Author::Harness
                && original.delivery_confirmed()
                && original.resolved_by() == crate::closure::Actor::Owner
                && original.session_id.as_deref() == Some(session)
                && mail.task == task
                && mail.server == self.reply.server
                && review.item == self.item
                && review.request.as_ref() == Some(&self.request)
                && receipt.account == thread.account
                && receipt.thread_id == thread.thread_id
                && receipt.message_id == thread.message_id
                && receipt.recipients.len() == 1
                && receipt.recipients[0].eq_ignore_ascii_case(&self.reply.from),
            "Cannot verify the original request."
        );
        let previous = out.items_strict()?;
        for d in previous {
            let Some(r) = d
                .work_review()
                .and_then(|w| w.reminder.as_ref())
                .filter(|r| r.original == self.draft)
            else {
                continue;
            };
            if r.question == question {
                self.reminder = Some(d.id);
                return Ok(());
            }
            ensure!(
                d.status == "rejected" && !d.delivery_uncertain(),
                "A reminder already exists."
            );
        }
        let prefix = original
            .tool
            .strip_suffix("mail_send")
            .context("Missing mail route.")?;
        review.allowed = vec![self.reply.from.to_ascii_lowercase()];
        review.request = None;
        review.reminder = Some(Reminder {
            original: self.draft.clone(),
            question: question.into(),
        });
        let d = out.stage_as(
            Author::Harness,
            &format!("{prefix}mail_reply"),
            OutboxKind::Message,
            arguments(&thread.account, &thread.thread_id, &thread.message_id),
            crate::agent::unknown_taint(),
            Provenance {
                session_id: Some(session.into()),
                workspace: original.workspace,
                ..Default::default()
            },
            None,
            Some(mail),
        )?;
        self.reminder = Some(d.id);
        Ok(())
    }

    pub(super) fn refresh_reminder(&mut self) -> Result<Option<Nudge>> {
        let Some(id) = &self.reminder else {
            return Ok(None);
        };
        if self.nudged {
            return Ok(None);
        }
        let out = OutboxStore::open(&self.reply.root)?;
        let d = out.item_exact(id)?.context("Missing reminder draft.")?;
        ensure!(
            d.work_review()
                .and_then(|r| r.reminder.as_ref())
                .is_some_and(|r| r.original == self.draft),
            "Wrong reminder."
        );
        match d.status.as_str() {
            "pending" => {}
            "rejected" => self.reminder = None,
            "sent" if d.delivery_confirmed() && d.resolved_by() == crate::closure::Actor::Owner => {
                let at = d.resolved_at.context("Missing reminder time.")?.parse()?;
                self.deadline = self
                    .reply
                    .deadline(at)
                    .context("Cannot extend reminder deadline.")?;
                self.nudged = true;
                self.problems = 0;
                let message = d.mail_receipt.map(|r| r.message_id);
                if let Some(mid) = &message {
                    self.reply.seen.insert(mid.clone());
                }
                return Ok(Some(Nudge {
                    draft: id.clone(),
                    at,
                    message,
                    thread: self
                        .reply
                        .thread
                        .clone()
                        .context("Missing reminder thread.")?,
                }));
            }
            _ => anyhow::bail!("Cannot verify reminder delivery."),
        }
        Ok(None)
    }
}

impl Wait {
    pub fn pending_reminder(&self, store: &OutboxStore) -> Result<Option<String>> {
        for e in self.outreach.iter().filter(|e| !e.nudged) {
            if let Some(id) = &e.reminder {
                let d = store.item_exact(id)?.context("Missing reminder draft.")?;
                if d.status == "pending" {
                    return Ok(Some(id.clone()));
                }
            }
        }
        Ok(None)
    }
}
