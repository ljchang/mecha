//! A run lends its slot to a quarantined observer. Observers can see the
//! wait. Only the owner ledger receives the decision.
use crate::agent::{emit, Agent, AgentEvent, RunContext, Taint};
use crate::appraisal_run::{self, NotArmed, Served};
use crate::appraisal_store::{
    AppraisalStore, Control, ControlOutcome as Outcome, ControlRow, ExpectationKind, MAX_JUDGMENTS,
};
use crate::brief::{LocalServer, SituationBrief};
use crate::emotion::{Condition, Reading};
use crate::goal::GoalRef;
use crate::message::{Message, StopReason, Usage};
use crate::provider::Provider;
use crate::quarantine::QuarantinedPass;
use crate::session::{
    call::{Call, RunCalls},
    ControlStats, Session,
};
use crate::tool::todo::{PlanKey, Status, TodoTool};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc::UnboundedSender;
use tokio::time::{Duration, Instant};

/// Sent passes per run; in the web chat, per typed turn.
const MAX_CALLS: usize = 6;
/// Give the acting model a batch to recover before asking the same question.
const QUIET_BATCHES: usize = 1;
/// A stalled observer must give the slot back to the acting run.
const DEADLINE: Duration = Duration::from_secs(60);

const ASK: &str = r#"What would you do at this point? No action will be taken.
Explain your recommendation before choosing. Reply with just one JSON object in this order:
{"reason":"...","control":"recall","prediction":"...","expectation_kind":"next_result"}
Give a plain reason in at most 400 characters. Choose exactly one control:
recall — What do I already know that bears on this?
revise_plan — Is this still the right approach?
explore — What else could I try?
change_instructions — How should I be working?
seek_information — What do I need to find out first?
test_why — Which explanation is right?
ask_owner — Is this mine to decide?
end_run — Is it worth going on?
continue — Is anything wrong at all? Choose continue when nothing is wrong.
Predict what should be observable next if the control were applied. Use next_result for a result, owner_act for an owner action or uncheckable if neither could settle it."#;

pub struct Controller {
    provider: Arc<dyn Provider>,
    model: String,
    session_id: String,
    store: AppraisalStore,
    goals: Vec<(GoalRef, String)>,
    pub(crate) served: Option<Served>,
    pub(crate) todo: Option<Arc<TodoTool>>,
    counts: Mutex<Counts>,
}

#[derive(Default)]
struct Counts {
    stats: Option<ControlStats>,
    outcomes: BTreeMap<Outcome, usize>,
    unwritten: usize,
    last: Option<(usize, BTreeSet<String>)>,
}

pub(crate) struct Batch {
    index: usize,
    active: Vec<String>,
}

pub(crate) struct Point<'a> {
    pub batch: Batch,
    pub calls: &'a RunCalls,
    pub messages: &'a [Message],
    pub taint: Taint,
    pub turns: u32,
    pub usage: &'a Usage,
    pub cost: Option<f64>,
    pub repeats: Option<crate::boredom::Rungs>,
}

struct Events {
    run_id: String,
    names: BTreeSet<String>,
    details: String,
}

impl Point<'_> {
    fn events(&self) -> Option<Events> {
        let index = self.batch.index;
        let mut batch = self
            .calls
            .iter()
            .filter(|c| c.batch == index && !c.harness)
            .peekable();
        let run_id = batch.peek()?.run_id.clone();
        let mut names = BTreeSet::new();
        let mut details = String::new();
        let mut add = |reading: Reading, tool: &str, event: String| {
            if reading.warrants_control() {
                let name = reading.condition.name();
                names.insert(name.to_owned());
                let _ = writeln!(details, "{name} ({tool}) {event}");
            }
        };
        for call in batch {
            if let Some(r) = Reading::call(call) {
                let tool = if call.schema_hash.is_some() {
                    &call.name
                } else {
                    "unregistered"
                };
                add(
                    r,
                    tool,
                    format!(
                        "expected the call succeeds, got {} at result:{}",
                        if call.is_error {
                            "an error"
                        } else {
                            "no success"
                        },
                        call.tool_use_id
                    ),
                );
            }
        }
        if let Some((rung, tool)) = self.calls.crossing(index) {
            add(
                Reading::repeat(&run_id, index, rung),
                tool,
                format!("no forecast, repeat threshold {rung:?} crossed"),
            );
        }
        if let Some(feedback) = self.messages.last().and_then(|m| m.planning.as_ref()) {
            for step in &feedback.steps {
                for reading in Reading::step(step) {
                    let actual = match reading.condition {
                        Condition::ForecastMiss => format!(
                            "expected {} calls, observed {}",
                            step.expected_calls.unwrap(),
                            step.actual_calls.unwrap()
                        ),
                        _ => "expected verification to pass, check failed".into(),
                    };
                    add(
                        reading,
                        "todo",
                        format!(
                            "step {:?}, expectation {:?}, {actual}",
                            step.step,
                            step.expected.as_deref().unwrap_or("unspecified")
                        ),
                    );
                }
            }
        }
        (!names.is_empty()).then_some(Events {
            run_id,
            names,
            details,
        })
    }
}

pub(crate) fn arming(
    provider: &dyn Provider,
    session: &str,
    brief: Option<&SituationBrief>,
) -> Result<(), NotArmed> {
    if session.trim().is_empty() {
        return Err(NotArmed::NotRecorded);
    }
    if !provider.local() {
        return Err(NotArmed::NotLocal);
    }
    appraisal_run::no_call(brief.ok_or(NotArmed::NoBrief)?.voice.as_ref())
}

impl Controller {
    /// Only the starter may bind a transcript. The brief's voice reading
    /// matters even with a single slot, which the acting run already holds.
    pub fn for_run(
        agent: &Agent,
        session: Option<&Session>,
        anchor: Option<&GoalRef>,
        brief: Option<&SituationBrief>,
        server: Option<&LocalServer>,
        todo: Option<Arc<TodoTool>>,
    ) -> Result<Option<Arc<Self>>, NotArmed> {
        if !agent.config().control_call {
            return Ok(None);
        }
        let session = session.ok_or(NotArmed::NotRecorded)?;
        let provider = agent.provider_shared();
        arming(provider.as_ref(), &session.meta.id, brief)?;
        let server = server.ok_or(NotArmed::NotLocal)?;
        let home = crate::work::mecha_home().map_err(|e| NotArmed::NoStore(format!("{e:#}")))?;
        let store =
            AppraisalStore::open_default().map_err(|e| NotArmed::NoStore(format!("{e:#}")))?;
        let charter = crate::charter::Charter::default_path()
            .and_then(|p| crate::charter::Charter::load(&p))
            .map_err(|e| tracing::warn!("control call could not read the charter: {e:#}"))
            .ok();
        let (mut goals, _) = appraisal_run::goals_for(
            anchor,
            brief.and_then(|b| b.goal.as_ref()),
            charter.as_ref(),
        );
        goals.truncate(MAX_JUDGMENTS);
        let served = Served::new(
            crate::hold::Holds::new(crate::hold::dir_under(&home)),
            &server.base_url,
            "control call",
        );
        Ok(Some(Arc::new(Self {
            provider,
            model: agent.model().to_owned(),
            session_id: session.meta.id.clone(),
            store,
            goals,
            todo,
            served: Some(served),
            counts: Mutex::default(),
        })))
    }

    /// Scripted providers run in-process and have no server to hold.
    #[cfg(test)]
    pub(crate) fn new(
        provider: Arc<dyn Provider>,
        model: &str,
        session: &str,
        store: AppraisalStore,
    ) -> Self {
        Self {
            provider,
            model: model.into(),
            session_id: session.into(),
            store,
            goals: vec![],
            served: None,
            todo: None,
            counts: Mutex::default(),
        }
    }

    fn counts(&self) -> std::sync::MutexGuard<'_, Counts> {
        self.counts.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn stats(&self) -> Option<ControlStats> {
        self.counts().stats
    }

    pub fn line(&self) -> Option<String> {
        let counts = self.counts();
        let stats = counts.stats?;
        let mut line = format!("control calls: {} sent · {} ms", stats.calls, stats.wall_ms);
        for (outcome, n) in &counts.outcomes {
            let _ = write!(line, " · {n} {}", crate::appraisal::enum_name(outcome));
        }
        if counts.unwritten > 0 {
            let _ = write!(line, " · {} unwritten", counts.unwritten);
        }
        Some(line)
    }

    /// Capture the active step before a completion can move the plan on,
    /// and the model batch before any harness calls advance its index.
    pub(crate) fn begin(&self, cx: &RunContext, records: &[Option<Call>]) -> Option<Batch> {
        let index = records.iter().flatten().next()?.batch;
        let active = self
            .todo
            .iter()
            .flat_map(|t| t.items_in(&PlanKey::of(&cx.tools)))
            .filter(|item| item.status == Status::InProgress)
            .map(|item| item.content)
            .collect();
        Some(Batch { index, active })
    }

    fn render(&self, point: &Point<'_>, cx: &RunContext, agent: &Agent, events: &Events) -> String {
        let mut out = String::from("<events>\nGoals:\n");
        if self.goals.is_empty() {
            out.push_str("No recorded goals.\n");
        }
        appraisal_run::render_goals(&mut out, &self.goals);
        let items = self
            .todo
            .as_ref()
            .map(|t| t.items_in(&PlanKey::of(&cx.tools)))
            .unwrap_or_default();
        if items.is_empty() {
            out.push_str("no plan\n");
        } else {
            let _ = writeln!(out, "Plan now: {}", serde_json::json!(items));
        }
        let _ = writeln!(out, "Active steps entering batch: {:?}", point.batch.active);
        let cfg = agent.config();
        let _ = writeln!(
            out,
            "Turns used: {} of {}",
            point.turns,
            cx.budget.max_turns.unwrap_or(cfg.max_turns)
        );
        if let Some(max) = cx.budget.max_output_tokens.or(cfg.max_output_tokens) {
            let _ = writeln!(
                out,
                "Output tokens left: {}",
                max.saturating_sub(point.usage.output_tokens)
            );
        }
        if let Some(max) = cx.budget.max_cost_usd.or(cfg.max_cost_usd) {
            let left = point.cost.map_or_else(
                || "unknown".into(),
                |spent| (max - spent).max(0.).to_string(),
            );
            let _ = writeln!(out, "USD left: {left}");
        }
        let _ = writeln!(
            out,
            "Repeat readings so far: {}\nBatch {}:\n{}",
            serde_json::json!(point.repeats),
            point.batch.index,
            events.details
        );
        appraisal_run::render_events(&mut out, point.messages);
        out.push_str("</events>\n");
        out.push_str(ASK);
        out
    }

    pub(crate) async fn at(
        &self,
        agent: &Agent,
        cx: &RunContext,
        observer: &Option<UnboundedSender<AgentEvent>>,
        point: Point<'_>,
    ) {
        // Count model batches, even if one was clean or harness checks
        // advanced the session batch index between two of them.
        let events = point.events();
        let (events, skip) = {
            let mut counts = self.counts();
            let quiet = counts.last.as_mut().is_some_and(|(left, names)| {
                let in_window = *left > 0;
                *left = left.saturating_sub(1);
                in_window && events.as_ref().is_some_and(|e| *names == e.names)
            });
            let Some(events) = events else {
                return;
            };
            let skip = if counts.stats.is_some_and(|s| s.calls >= MAX_CALLS) {
                Some(Outcome::Capped)
            } else if quiet {
                Some(Outcome::Quiet)
            } else {
                None
            };
            (events, skip)
        };
        let mut row = ControlRow {
            id: uuid::Uuid::new_v4().to_string(),
            session_id: self.session_id.clone(),
            run_id: events.run_id.clone(),
            batch: point.batch.index,
            turn: point.turns,
            at: chrono::Utc::now(),
            conditions: events.names.clone(),
            outcome: Outcome::Failed,
            sent: false,
            control: None,
            reason: None,
            prediction: None,
            expectation_kind: None,
            model: self.model.clone(),
            wall_ms: 0,
            input_tokens: None,
            output_tokens: None,
            taint: point.taint,
        };
        if let Some(outcome) = skip {
            row.outcome = outcome;
        } else {
            let started = Instant::now();
            let token = cx.cancel.clone().unwrap_or_default();
            let pass = async {
                let _hold = match &self.served {
                    None => None,
                    Some(server) => match server.enter(&self.model).await {
                        Some(held) => Some(held),
                        None => return Outcome::Yielded,
                    },
                };
                let request = QuarantinedPass::new(&self.model, 1000)
                    .system(appraisal_run::SYSTEM)
                    .local_only()
                    .no_thinking()
                    .ask(self.render(&point, cx, agent, &events));
                row.sent = true;
                match self.provider.complete_primary(&request).await {
                    Ok(response) => answer(&mut row, response),
                    Err(e) => {
                        tracing::warn!("control call got no reply: {e:#}");
                        Outcome::Failed
                    }
                }
            };
            emit(observer, AgentEvent::ControlStart);
            row.outcome = tokio::select! {
                biased;
                _ = token.cancelled() => Outcome::Cancelled,
                result = tokio::time::timeout(DEADLINE,pass) => result.unwrap_or(Outcome::TimedOut),
            };
            row.wall_ms = started.elapsed().as_millis() as u64;
            emit(
                observer,
                AgentEvent::ControlEnd {
                    outcome: row.outcome,
                    wall_ms: row.wall_ms,
                },
            );
        }
        let written = self.store.record_control(&row);
        let mut counts = self.counts();
        if let Err(e) = written {
            tracing::warn!("control call could not be recorded: {e:#}");
            counts.unwritten += 1;
        }
        *counts.outcomes.entry(row.outcome).or_default() += 1;
        if row.sent {
            counts.last = Some((QUIET_BATCHES, row.conditions));
        }
        counts.stats.get_or_insert_default().merge(ControlStats {
            calls: usize::from(row.sent),
            answered: usize::from(row.outcome == Outcome::Answered),
            wall_ms: row.wall_ms,
            input_tokens: row.input_tokens,
            output_tokens: row.output_tokens,
        });
    }
}

#[derive(serde::Deserialize)]
struct Reply {
    reason: String,
    control: Control,
    prediction: String,
    expectation_kind: ExpectationKind,
}

fn parse(text: &str, stop: StopReason) -> Result<Reply, crate::distill::Malformed> {
    use crate::distill::Malformed;
    if stop == StopReason::Refusal {
        return Err(Malformed::Refused);
    }
    // Serde can also decode a struct from a positional array. A choice
    // must be labelled, so only a JSON object is an answer.
    if !text.trim_start().starts_with('{') {
        return Err(Malformed::NoJson);
    }
    let mut reply: Reply = serde_json::from_str(text).map_err(|e| {
        if stop == StopReason::MaxTokens {
            Malformed::CutOff
        } else if e.is_data() {
            Malformed::Unreadable
        } else {
            Malformed::NoJson
        }
    })?;
    if reply.control == Control::Unknown {
        return Err(Malformed::Shape("control"));
    }
    if reply.expectation_kind == ExpectationKind::Unknown {
        return Err(Malformed::Shape("expectation_kind"));
    }
    if reply.reason.trim().is_empty() {
        return Err(Malformed::Shape("reason"));
    }
    if reply.prediction.trim().is_empty() {
        return Err(Malformed::Shape("prediction"));
    }
    if reply.reason.chars().count() > 400 {
        reply.reason = appraisal_run::clip(&reply.reason, 396);
    }
    Ok(reply)
}

fn answer(row: &mut ControlRow, response: crate::message::CompletionResponse) -> Outcome {
    // The provider API defaults missing counters to zero. A real prompt
    // always spends input, and a readable reply always spends output.
    row.input_tokens = Some(response.usage.total_input()).filter(|&n| n > 0);
    row.output_tokens = Some(response.usage.output_tokens).filter(|&n| n > 0);
    match parse(&response.message.text(), response.stop_reason) {
        Ok(reply) => {
            row.control = Some(reply.control);
            row.reason = Some(reply.reason);
            row.prediction = Some(reply.prediction);
            row.expectation_kind = Some(reply.expectation_kind);
            Outcome::Answered
        }
        Err(why) => {
            row.reason = Some(why.wire());
            Outcome::Malformed
        }
    }
}
