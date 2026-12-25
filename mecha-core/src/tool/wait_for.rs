//! End a task run only after its event and continuation are durable.
use super::{Capabilities, Tool, ToolCtx, ToolOutput};
use crate::{questions::ParkingAsker, workflow::WorkflowStore};
use anyhow::Result;
use async_trait::async_trait;
use serde_json::{json, Value};
use std::sync::Arc;

pub const NAME: &str = "wait_for";

#[derive(Default)]
pub struct WaitFor {
    mail: Option<crate::wait::MailRoute>,
    description: String,
    checker: Option<super::code::Checker>,
    task: Option<(Arc<ParkingAsker>, WorkflowStore)>,
}

impl WaitFor {
    pub fn new(asker: Arc<ParkingAsker>, store: WorkflowStore) -> Self {
        Self {
            checker: None,
            mail: None,
            description: String::new(),
            task: Some((asker, store)),
        }
    }
    pub fn with_mail(mut self, mail: Option<crate::wait::MailRoute>) -> Self {
        if mail.is_some() {
            self.description = format!(
                "{} For a person's answer to a mail use kind reply: `draft` is the id the staging \
                 result of mail_send or mail_reply gave in this task and session, and `from` is one \
                 address it goes to. The clock starts when the owner sends that draft, and the owner \
                 is asked after `working_days`, five unless you say, so give no `deadline`.",
                self.description()
            );
        }
        self.mail = mail;
        self
    }
    pub fn with_checker(mut self, checker: Option<super::code::Checker>) -> Self {
        self.checker = checker;
        self
    }
}

#[async_trait]
impl Tool for WaitFor {
    fn name(&self) -> &str {
        "wait_for"
    }

    fn description(&self) -> &str {
        if !self.description.is_empty() {
            return &self.description;
        }
        if self.checker.is_some() {
            return "End this task run and be woken in this same conversation when something happens. Call alone, and use this rather than sleeping. For kind date give exactly one of `at` for a specific time or `after_minutes` for any delay (1 to 129600 whole minutes). For another board task being done use kind task with `task` (a check cannot read the board, kg_task_list). For anything else use kind check: `watching` says in one line what you watch, and `program` is a Python program as in code mode, up to 8192 bytes. A check can read available mail, calendars, documents, sheets, other read-only MCP tools without egress, and local files (fs_read from the beginning, fs_list, standing grants only), with up to 8 reads and 1 MiB in total, no models and no library. End it with a nonempty string expression of at most 2000 characters, not print, holding only the status that matters. It runs now and every five minutes, and you are woken when the result differs from the first one, so it must not hold the time, a count of seconds or a whole page. `then` is one line on what you do next. `deadline` is when to ask the owner instead, within 90 days, and a date needs none. Only one open wait per task.";
        }
        "End this task run and be woken in this same conversation when something happens. Call alone, and use this rather than sleeping. For kind date give exactly one of `at` for a specific time or `after_minutes` for any delay (1 to 129600 whole minutes). For another board task being done use kind task with `task`. `then` is one line on what you do next. `deadline` is when to ask the owner instead, within 90 days, and a date needs none. Only one open wait per task."
    }

    fn input_schema(&self) -> Value {
        let mut schema = json!({"type":"object","additionalProperties":false,"required":["kind","then"],
            "properties":{
                "kind":{"type":"string","enum":["date","task"]},
                "at":{"type":"string","format":"date-time","description":"For kind date: the time to wake, with its zone, like 2027-01-05T09:00:00-05:00. Give exactly one of `at` and `after_minutes`."},
                "after_minutes":{"type":"integer","minimum":1,"maximum":crate::wait::MAX_MINUTES,"description":"For kind date: use `after_minutes` for any delay, in whole minutes from now. Give exactly one of `at` and `after_minutes`."},
                "task":{"type":"string","minLength":1,"description":"For kind task: the id of the other task, like task-1a2b3c4d."},
                "then":{"type":"string","minLength":1,"description":"One line on what you will do when woken, at most 300 characters."},
                "deadline":{"type":"string","format":"date-time","description":"When to ask the owner if nothing has happened, with its zone. Not needed for a date."}}});
        if self.checker.is_some() {
            schema["properties"]["kind"]["enum"] = json!(["date", "task", "check"]);
            schema["properties"]["watching"] = json!({"type":"string","minLength":1,
                "description":"For kind check: one line saying what the program watches, at most 300 characters."});
            schema["properties"]["program"] = json!({"type":"string","minLength":1,
                "description":"For kind check: the program. Its last line is the string that is compared."});
        }
        if self.mail.is_some() {
            schema["properties"]["kind"]["enum"]
                .as_array_mut()
                .unwrap()
                .push(json!("reply"));
            schema["properties"]["draft"] = json!({"type":"string","minLength":1,
                "description":"For kind reply: the outbox id from staging the mail."});
            schema["properties"]["from"] = json!({"type":"string","format":"email",
                "description":"For kind reply: whose answer you wait for, one bare address the mail goes to."});
            schema["properties"]["working_days"] = json!({"type":"integer","minimum":1,"maximum":90,
                "description":"For kind reply: working days after the mail is sent before the owner is asked."});
        }
        schema
    }

    fn hosts_programs(&self) -> bool {
        self.checker.is_some()
    }

    fn read_only(&self) -> bool {
        true
    }
    fn capabilities(&self) -> Capabilities {
        self.checker
            .as_ref()
            .map_or_else(Capabilities::default, super::code::Checker::capabilities)
    }
    fn effect(&self) -> Option<super::effect::Effect> {
        Some(super::effect::Effect::StoreWrite)
    }

    async fn call(&self, input: Value, ctx: &ToolCtx) -> Result<ToolOutput> {
        let Some((asker, store)) = &self.task else {
            return Ok(ToolOutput::err("No task in replay."));
        };
        Ok(
            match asker
                .wait_for(store, input, ctx, self.checker.as_ref(), self.mail.as_ref())
                .await
            {
                Ok(()) => ToolOutput::ok("Wait saved. This task run ends here."),
                Err(e) => {
                    ToolOutput::err(format!("Wait not saved. This task has not parked. {e:#}"))
                }
            },
        )
    }
}
