//! A task's proposed division of work, answered through the question store.
//! The running checklist remains the transcript's `todo` list.

use super::ask::{Asker, Reply};
use super::{Capabilities, Tool, ToolCtx, ToolOutput};
use crate::message::{Message, Role};
use crate::title::clean_label;
use anyhow::Result;
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

pub const NAME: &str = "propose_plan";
pub const APPROVE: &str = "Approve";

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ProposedPlan {
    pub steps: Vec<Step>,
    #[serde(default)]
    pub questions: Vec<String>,
    /// Written only by the owner answer path. The tool parser rejects this key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_answers: Option<Vec<String>>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Step {
    pub text: String,
    pub by: By,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum By {
    Mecha,
    Owner,
    #[serde(other)]
    Unknown,
}

/// Room for one whole sentence. A real question about which paper was meant
/// ran past 200.
const LINE_CHARS: usize = 400;

impl ProposedPlan {
    fn parse(input: Value) -> Result<Self, &'static str> {
        const SHAPE: &str = "Pass only `steps` (objects with `text` and `by` set to `mecha` or `owner`) and `questions` (an array of strings, empty if none).";
        // Stored plans tolerate new fields and assignees. Tool calls must
        // match the schema, including the required (possibly empty) questions.
        let fields = input.as_object().ok_or(SHAPE)?;
        if fields
            .keys()
            .any(|k| !matches!(k.as_str(), "steps" | "questions"))
            || !input["questions"].is_array()
        {
            return Err(SHAPE);
        }
        let steps = input.get("steps").and_then(Value::as_array).ok_or(SHAPE)?;
        for step in steps {
            let fields = step.as_object().ok_or(SHAPE)?;
            if fields.keys().any(|k| !matches!(k.as_str(), "text" | "by"))
                || !matches!(step["by"].as_str(), Some("mecha" | "owner"))
            {
                return Err(SHAPE);
            }
        }
        let plan: Self = serde_json::from_value(input).map_err(|_| SHAPE)?;
        plan.check_lines()?;
        Ok(plan)
    }

    pub(crate) fn check_lines(&self) -> Result<(), &'static str> {
        if !(1..=12).contains(&self.steps.len()) || self.questions.len() > 5 {
            return Err("Give 1 to 12 steps and at most 5 questions.");
        }
        if self
            .steps
            .iter()
            .map(|s| &s.text)
            .chain(&self.questions)
            .any(|s| s.trim().is_empty() || s.chars().count() > LINE_CHARS)
        {
            return Err("Give each step and question 1 to 400 characters of nonblank text.");
        }
        Ok(())
    }

    /// The only words a listing, notification or review row receives.
    pub(crate) fn summary(&self) -> String {
        let steps = self.steps.len();
        let noun = if steps == 1 { "step" } else { "steps" };
        let questions = match self.questions.len() {
            0 => String::new(),
            1 => " and 1 question".into(),
            n => format!(" and {n} questions"),
        };
        format!("A plan with {steps} {noun}{questions} waits for your approval.")
    }

    /// Keep each step and question on its own terminal line.
    pub fn display(&self) -> String {
        use std::fmt::Write;
        let mut text = self.summary();
        for (i, step) in self.steps.iter().enumerate() {
            let who = match step.by {
                By::Owner => "you",
                By::Mecha => "mecha",
                By::Unknown => "unassigned",
            };
            let _ = write!(text, "\n{}. {who} · {}", i + 1, clean_label(&step.text));
        }
        if !self.questions.is_empty() {
            text.push_str("\nmecha could not answer:");
            for question in &self.questions {
                let _ = write!(text, "\n- {}", clean_label(question));
            }
        }
        text
    }

    /// Block two is exactly the owner's words, which the memory recorder needs.
    pub(crate) fn change_blocks(answer: &str) -> Vec<String> {
        vec![
            "The owner answered the plan with:\n".into(),
            answer.into(),
            "\nFollow it. Do not propose another plan unless they ask for one.".into(),
        ]
    }

    pub(crate) fn response_blocks(&self, answer: &str) -> Vec<String> {
        if answer != APPROVE {
            return Self::change_blocks(answer);
        }
        // Keep approval in one block. TaskApproval records the exact decision
        // separately, and the memory recorder treats block two as a change.
        use std::fmt::Write;
        let mut text = String::from("The owner approved the plan. Do your steps now.");
        if !self.questions.is_empty() {
            text.push_str(" Use these decisions without proposing another plan.");
            for (i, question) in self.questions.iter().enumerate() {
                let _ = write!(text, "\nQuestion {} {question:?} — ", i + 1);
                match self.owner_answers.as_ref().and_then(|a| a.get(i)) {
                    Some(a) if !a.trim().is_empty() => {
                        let _ = write!(text, "the owner answered {a:?}.");
                    }
                    _ => text.push_str("the owner left this to you. Decide it yourself."),
                }
            }
        }
        vec![text]
    }
}

pub struct ProposePlan {
    asker: Arc<dyn Asker>,
    proposals: AtomicUsize,
}

impl ProposePlan {
    /// One tool per task session. Count earlier proposals across resumes and
    /// reserve a slot atomically for each valid call in this run, including
    /// calls made together before any of them reaches the transcript.
    pub fn new(asker: Arc<dyn Asker>, history: &[Message]) -> Self {
        let previous = history
            .iter()
            .filter(|m| m.role == Role::Assistant)
            .flat_map(Message::tool_uses)
            .filter(|(_, name, input)| {
                *name == NAME && ProposedPlan::parse((*input).clone()).is_ok()
            })
            .take(2)
            .count();
        Self {
            asker,
            proposals: AtomicUsize::new(previous),
        }
    }
}

#[async_trait]
impl Tool for ProposePlan {
    // The replay inventory reads the literal name from this method.
    fn name(&self) -> &str {
        "propose_plan"
    }

    fn description(&self) -> &str {
        "Propose a plan to the owner and wait for their answer. List the steps in order, who does each, and only questions you cannot answer yourself. Propose at most twice per session."
    }

    fn input_schema(&self) -> Value {
        let text = json!({"type":"string", "minLength":1, "description":"One line, at most 400 characters."});
        json!({
            "type":"object", "additionalProperties":false, "required":["steps","questions"],
            "properties":{
                "steps":{"type":"array","minItems":1,"maxItems":12,"items":{
                    "type":"object","additionalProperties":false,"required":["text","by"],
                    "properties":{"text":text, "by":{"type":"string","enum":["mecha","owner"]}}
                }},
                "questions":{"type":"array","maxItems":5,"items":text}
            }
        })
    }

    // Like ask_user, available while planning. The owner is the principal,
    // and no network or third party is involved. Parking still writes a store.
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
        let plan = match ProposedPlan::parse(input) {
            Ok(plan) => plan,
            Err(why) => return Ok(ToolOutput::err(why)),
        };
        if self.proposals.fetch_add(1, Ordering::Relaxed) >= 2 {
            return Ok(ToolOutput::err("You have proposed two plans this session. Proceed or ask one question with `ask_user`."));
        }
        Ok(match self.asker.ask_plan(ctx, &plan).await {
            Ok(Some(Reply::Answered(answer))) => {
                ToolOutput::ok(plan.response_blocks(&answer).concat())
            }
            Ok(Some(Reply::Parked(note))) => ToolOutput::ok(note),
            Ok(None) => {
                ToolOutput::err("The owner did not answer. Stop and leave the plan unapproved.")
            }
            Err(e) => {
                // Nothing was parked for the owner to answer.
                ctx.cancel_run(crate::agent::CancelReason::Shutdown);
                ToolOutput::err(format!(
                    "The plan was NOT saved. Do not carry out its steps. Stop and report the problem ({e:#})."
                ))
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::questions::{ParkingAsker, QuestionKind, QuestionStore};
    use crate::tool::effect::{class_of, EffectClass};

    fn proposal() -> Value {
        json!({"steps":[{"text":"Count the crates","by":"mecha"},{"text":"Check the count","by":"owner"}],
               "questions":["Which lamps?"]})
    }

    struct Present;
    #[async_trait]
    impl Asker for Present {
        async fn ask(&self, question: &str, options: &[String]) -> Option<String> {
            assert!(question.contains("1. mecha · Count the crates"));
            assert!(question.contains("2. you · Check the count"));
            assert!(question.contains("Which lamps?"));
            assert_eq!(options, ["Approve"]);
            Some("Approve".into())
        }

        async fn ask_about(
            &self,
            ctx: &ToolCtx,
            question: &str,
            options: &[String],
            _: Option<&crate::goal::GoalHypothesis>,
        ) -> Option<Reply> {
            self.ask_in(ctx, question, options)
                .await
                .map(Reply::Answered)
        }
    }

    #[tokio::test]
    async fn strict_input_and_character_limits_before_asking() {
        let step = json!({"text":"Count lamps","by":"mecha"});
        let tool = ProposePlan::new(Arc::new(Present), &[]);
        let ctx = ToolCtx::default();
        for bad in [
            Value::Null,
            json!([[step.clone()], []]),
            json!({"steps":[],"questions":[]}),
            json!({"steps":[step]}),
            json!({"steps":[step],"questions":[],"extra":true}),
            json!({"steps":[step],"questions":["Which lamps?"],"owner_answers":["Amber"]}),
            json!({"steps":[["Count lamps","owner"]],"questions":[]}),
            json!({"steps":[{"text":"Count lamps","by":"owner","extra":true}],"questions":[]}),
            json!({"steps":[{"text":"Count lamps","by":"you"}],"questions":[]}),
            json!({"steps":[{"text":"Count lamps","by":{"owner":null}}],"questions":[]}),
            json!({"steps":[{"text":"","by":"owner"}],"questions":[]}),
            json!({"steps":[{"text":"x".repeat(LINE_CHARS + 1),"by":"owner"}],"questions":[]}),
            json!({"steps":vec![step.clone();13],"questions":[]}),
            json!({"steps":[step],"questions":[1]}),
            json!({"steps":[step],"questions":[" "]}),
            json!({"steps":[step],"questions":["x".repeat(LINE_CHARS + 1)]}),
            json!({"steps":[step],"questions":vec!["Which lamps?";6]}),
        ] {
            let result = tool.call(bad.clone(), &ctx).await.unwrap();
            assert!(result.is_error && !result.external, "{bad}");
        }
        let boundary = json!({"text":"燈".repeat(LINE_CHARS),"by":"owner"});
        let plan = ProposedPlan::parse(
            json!({"steps":vec![boundary;12],"questions":vec!["燈".repeat(LINE_CHARS);5]}),
        )
        .unwrap();
        assert_eq!(
            plan.summary(),
            "A plan with 12 steps and 5 questions waits for your approval."
        );
        let single = ProposedPlan::parse(json!({"steps":[step],"questions":[]})).unwrap();
        assert_eq!(
            single.summary(),
            "A plan with 1 step waits for your approval."
        );
        assert!(tool.read_only());
        assert_eq!(tool.capabilities(), Capabilities::default());
        assert_eq!(class_of(&tool, false), EffectClass::StoreWrite);
        let result = tool.call(proposal(), &ctx).await.unwrap();
        assert!(!result.is_error && !result.external);
        assert!(result.content.contains("The owner approved the plan."));
        assert!(result.content.contains("Which lamps?"));
        assert!(result.content.contains("Decide it yourself."));
    }

    #[tokio::test]
    async fn a_failed_plan_save_stops_the_run_without_claiming_a_park() {
        let dir = crate::testdir::TestDir::new("unsaved-plan");
        let store = Arc::new(QuestionStore::open(dir.as_path()).unwrap());
        std::fs::remove_dir_all(&dir).unwrap();
        let asker = Arc::new(ParkingAsker::new(store, "lamps", None));
        let ctx = ToolCtx {
            cancel: Some(Default::default()),
            cancel_reason: Some(Default::default()),
            ..Default::default()
        };
        let tool = ProposePlan::new(asker.clone(), &[]);
        let result = tool.call(proposal(), &ctx).await.unwrap();
        assert!(result.is_error && !result.external);
        assert!(asker.parked().is_empty());
        assert!(ctx.cancel.unwrap().is_cancelled());
        assert_eq!(
            *ctx.cancel_reason.unwrap().lock().unwrap(),
            Some(crate::agent::CancelReason::Shutdown)
        );
        assert!(result
            .content
            .starts_with("The plan was NOT saved. Do not carry out its steps."));
    }

    #[tokio::test]
    async fn a_parked_plan_separates_model_words_and_resumes_on_the_exact_answer() {
        let dir = crate::testdir::TestDir::new("park-plan");
        let store = Arc::new(QuestionStore::open(dir.as_path()).unwrap());
        let asker = Arc::new(ParkingAsker::new(
            store.clone(),
            "lamps",
            Some("task-1".into()),
        ));
        let token = tokio_util::sync::CancellationToken::new();
        let ctx = ToolCtx {
            cancel: Some(token.clone()),
            ..Default::default()
        };
        let tool = ProposePlan::new(asker.clone(), &[]);
        let result = tool.call(proposal(), &ctx).await.unwrap();
        assert!(token.is_cancelled());
        assert!(!result.is_error && !result.external && !result.content.contains("approved"));
        let q = store.get(&asker.parked()[0]).unwrap();
        assert_eq!(q.kind, QuestionKind::Plan);
        assert!(q.is_open() && q.taint.untrusted);
        assert_eq!(q.options, ["Approve"]);
        assert_eq!(
            q.question,
            "A plan with 2 steps and 1 question waits for your approval."
        );
        assert_eq!(q.asked(), q.question);
        assert_eq!(q.summary(), format!("{}  (task-1)", q.question));
        assert_eq!(serde_json::to_value(&q.plan).unwrap(), proposal());
        let saved = store.answer(&q.id, "Approve").unwrap();
        assert!(saved.answered_at.is_some());
        let text = saved
            .resume_blocks(saved.answer.as_deref().unwrap())
            .concat();
        assert!(text.contains("The owner approved the plan."));
        assert!(text.contains("Which lamps?") && text.contains("Decide it yourself."));
        for change in ["approve", "Approve ", "Use the gasket list"] {
            assert_eq!(
                q.resume_blocks(change),
                [
                    "The owner answered the plan with:\n",
                    change,
                    "\nFollow it. Do not propose another plan unless they ask for one."
                ]
            );
        }
    }

    #[tokio::test]
    async fn a_resume_counts_earlier_proposals_and_calls_in_this_run_share_the_limit() {
        use crate::message::Block;
        let call = |id: &str| {
            Message::assistant(vec![Block::ToolUse {
                id: id.into(),
                name: NAME.into(),
                input: proposal(),
            }])
        };
        let ctx = ToolCtx::default();
        for count in 0..=2 {
            let history = [call("one"), call("two")];
            let tool = ProposePlan::new(Arc::new(Present), &history[..count]);
            for _ in count..2 {
                assert!(!tool.call(proposal(), &ctx).await.unwrap().is_error);
            }
            let third = tool.call(proposal(), &ctx).await.unwrap();
            assert!(third.is_error && third.content.contains("ask_user"));
        }
    }
}
