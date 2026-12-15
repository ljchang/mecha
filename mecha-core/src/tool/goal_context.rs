//! On-demand goal context: the confirmed goal and the declared-check
//! examples toward it. Numeric sensors never enter a tool result.
use super::{Capabilities, Tool, ToolCtx, ToolOutput};
use anyhow::Result;
use async_trait::async_trait;
use serde_json::{json, Value};
pub struct GoalContext;
#[async_trait]
impl Tool for GoalContext {
    fn name(&self) -> &str {
        "goal_context"
    }
    fn description(&self) -> &str {
        "Retrieve the confirmed goal and recorded examples for a named goal before making or revising a plan. Missing examples mean no recorded evidence, not that the approach is proven."
    }
    fn input_schema(&self) -> Value {
        json!({"type":"object","properties":{"serves":{"type":"string","description":"Goal reference, such as task:<id> or charter:<id>; defaults to the confirmed goal."}}})
    }
    fn read_only(&self) -> bool {
        true
    }
    fn capabilities(&self) -> Capabilities {
        Capabilities::default().private()
    }
    fn effect(&self) -> Option<crate::tool::effect::Effect> {
        Some(crate::tool::effect::Effect::Read)
    }

    async fn call(&self, input: Value, ctx: &ToolCtx) -> Result<ToolOutput> {
        let anchor = ctx.goal_track.as_ref().and_then(|g| g.anchor());
        let goal = match input.get("serves") {
            Some(Value::String(s)) => match s.parse::<crate::goal::GoalRef>() {
                Ok(g) => Some(g),
                Err(e) => return Ok(ToolOutput::err(e.to_string())),
            },
            Some(_) => return Ok(ToolOutput::err("serves must be a goal reference string")),
            None => anchor.clone(),
        };
        let examples: Vec<Value> = ctx.goal_examples.iter().filter(|e| Some(&e.goal) == goal.as_ref()).take(2)
            .map(|e| json!({"session":e.source,"step":crate::step::ellipsize(&e.step,400),"expected":e.expected.as_ref().map(|s| crate::step::ellipsize(s,400)),"evidence":"declared check passed at that time"})).collect();
        let mut answer = json!({"serves":goal,"confirmed_goal":anchor,"examples":examples,
            "evidence_limit":"These are recorded examples, not proof that this goal has been achieved. Declare the expected outcome and a relevant check in the plan."});
        if let Some(version) = ctx
            .goal_context_version
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .as_ref()
        {
            answer["goal_context_revision"] = json!(version.revision());
            answer["owner_goal_evidence"] = json!(version.prompt_block());
        }
        Ok(ToolOutput::ok(answer.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn check_example(goal: &str) -> crate::planning::Example {
        crate::planning::Example {
            goal: goal.parse().unwrap(),
            step: "draft the Lakeside Institute summary".into(),
            expected: Some("summary.md exists".into()),
            source: "s-plan".into(),
            owner_act: None,
        }
    }

    #[tokio::test]
    async fn context_is_private_bounded_and_specific_to_the_requested_goal() {
        let mut ctx = ToolCtx::default();
        for _ in 0..8 {
            ctx.goal_examples.push(check_example("task:t1"));
        }
        let out = GoalContext
            .call(json!({"serves":"task:t1"}), &ctx)
            .await
            .unwrap();
        assert!(!out.external, "the owner's own record, not third-party");
        let v: Value = serde_json::from_str(&out.content).unwrap();
        assert_eq!(v["examples"].as_array().unwrap().len(), 2);
        assert_eq!(
            v["examples"][0].to_string(),
            r#"{"session":"s-plan","step":"draft the Lakeside Institute summary","expected":"summary.md exists","evidence":"declared check passed at that time"}"#,
            "a declared-check example is the bytes it always was"
        );
        assert!(v.get("lessons").is_none());
        let out = GoalContext
            .call(json!({"serves":"task:t2"}), &ctx)
            .await
            .unwrap();
        let v: Value = serde_json::from_str(&out.content).unwrap();
        assert!(v["examples"].as_array().unwrap().is_empty());
        assert!(GoalContext.capabilities().private_data);
        assert!(
            GoalContext
                .call(json!({"serves":42}), &ctx)
                .await
                .unwrap()
                .is_error
        );
    }
}
