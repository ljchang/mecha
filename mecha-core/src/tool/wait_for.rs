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
    task: Option<(Arc<ParkingAsker>, WorkflowStore)>,
}

impl WaitFor {
    pub fn new(asker: Arc<ParkingAsker>, store: WorkflowStore) -> Self {
        Self {
            task: Some((asker, store)),
        }
    }
}

#[async_trait]
impl Tool for WaitFor {
    fn name(&self) -> &str {
        "wait_for"
    }

    fn description(&self) -> &str {
        "End this task run until a future date or another board task is done. Call alone. Give what as an RFC 3339 timestamp with zone or another task id, then as one line of next steps, and deadline as an RFC 3339 timestamp within 90 days when the owner should be asked. Only one open wait per task."
    }

    fn input_schema(&self) -> Value {
        json!({"type":"object","additionalProperties":false,"required":["kind","what","then","deadline"],
            "properties":{"kind":{"type":"string","enum":["date","task"]},"what":{"type":"string","minLength":1},
            "then":{"type":"string","minLength":1,"maxLength":300},"deadline":{"type":"string","format":"date-time"}}})
    }

    fn read_only(&self) -> bool {
        true
    }
    fn capabilities(&self) -> Capabilities {
        Capabilities::default()
    }
    fn effect(&self) -> Option<super::effect::Effect> {
        Some(super::effect::Effect::StoreWrite)
    }

    async fn call(&self, input: Value, ctx: &ToolCtx) -> Result<ToolOutput> {
        let Some((asker, store)) = &self.task else {
            return Ok(ToolOutput::err("No task in replay."));
        };
        Ok(match asker.wait_for(store, input, ctx) {
            Ok(()) => ToolOutput::ok("Wait saved. This task run ends here."),
            Err(e) => ToolOutput::err(format!("Wait not saved. This task has not parked. {e:#}")),
        })
    }
}
