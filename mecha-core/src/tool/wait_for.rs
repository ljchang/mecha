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
    checker: Option<super::code::Checker>,
    task: Option<(Arc<ParkingAsker>, WorkflowStore)>,
}

impl WaitFor {
    pub fn new(asker: Arc<ParkingAsker>, store: WorkflowStore) -> Self {
        Self {
            checker: None,
            task: Some((asker, store)),
        }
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
        if self.checker.is_some() {
            return "End this task run until a date, task completion or change. Call alone. Give what as an RFC 3339 timestamp with zone (date), another task id (task), or one line describing what you watch (check). For check, supply a Python program up to 8192 bytes, as in code mode. Checks can read available mail, calendars, documents, sheets, other read-only MCP tools without egress, and local files (fs_read from the beginning, fs_list, standing grants only). Use kind task for task completion because checks cannot read the board (kg_task_list). Up to 8 reads and 1 MiB total, no models or library. End with a nonempty string expression of at most 512 characters, not print. Return only the status that matters because a whole page changes on every read. Runs now and every five minutes. A change from the first result after trimming wakes you. Give then as one line of next steps and deadline as an RFC 3339 timestamp within 90 days when the owner should be asked. Only one open wait per task.";
        }
        "End this task run until a future date or another board task is done. Call alone. Give what as an RFC 3339 timestamp with zone or another task id, then as one line of next steps, and deadline as an RFC 3339 timestamp within 90 days when the owner should be asked. Only one open wait per task."
    }

    fn input_schema(&self) -> Value {
        let mut schema = json!({"type":"object","additionalProperties":false,"required":["kind","what","then","deadline"],
            "properties":{"kind":{"type":"string","enum":["date","task"]},"what":{"type":"string","minLength":1},
            "then":{"type":"string","minLength":1,"maxLength":300},"deadline":{"type":"string","format":"date-time"}}});
        if self.checker.is_some() {
            schema["properties"]["kind"]["enum"] = json!(["date", "task", "check"]);
            schema["properties"]["program"] =
                json!({"type":"string","minLength":1,"maxLength":crate::wait::PROGRAM_BYTES});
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
                .wait_for(store, input, ctx, self.checker.as_ref())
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
