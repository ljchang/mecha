//! A task list the agent maintains for itself.
//!
//! Planning as a *tool* rather than a mode. The alternative — a "plan phase"
//! that produces a plan and then hands off — goes stale the moment the first
//! step surprises the model. A list it rewrites as it goes stays honest, and
//! because the current state is echoed back in every tool result, the model
//! re-reads its own plan on the next turn without anyone re-prompting it.
//!
//! It also gives the *user* something to look at during a long run, which is
//! most of why it's worth having.

#[cfg(feature = "memory-prototype")]
#[path = "todo_memory.rs"]
pub(crate) mod memory;

use super::{CarriedState, Tool, ToolCtx, ToolOutput};
use crate::compact::CARRIED_HEADER;
use crate::goal::GoalRef;

/// The word introducing the goal line in a rendered plan.
///
/// Deliberately the *argument's* name and not better prose. The rendered block
/// is what the model re-reads after a compaction, and it is the only place the
/// plan survives; if the line said `serving` while the argument was `serves`,
/// a post-compaction rewrite would have no way to learn what to call the field
/// it must pass to keep the goal.
const SERVES: &str = "serves";
use crate::message::{Block, Message};
use anyhow::Result;
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Mutex;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    #[default]
    Pending,
    InProgress,
    Completed,
}

impl Status {
    fn marker(self) -> &'static str {
        match self {
            Status::Pending => "[ ]",
            Status::InProgress => "[~]",
            Status::Completed => "[x]",
        }
    }
}

/// One step, and — optionally — the prediction the planner wrote for it.
///
/// **The plan is the prediction** (`docs/APPRAISAL-RESEARCH.md` §3.7,
/// `docs/AUDIT-RESEARCH.md` §3.11's spec). Three optional fields make a
/// step something that can be *disappointed*: what it should produce, how
/// the harness can tell, and how much work it should take. None is
/// required, because the tool's whole job is being cheap to keep updated;
/// a plan with none is today's plan.
///
/// **Two parsing policies, like `serves:`.** From the model a wrong type is
/// a `ToolOutput` error naming the item (`TodoTool::call`), because the
/// model can fix it next call and a silently dropped prediction leaves a
/// plan claiming less than it said. From a record — a transcript, a carried
/// block — a wrong type reads as absent ([`de_lenient_string`],
/// [`de_lenient_u32`]), because the record is append-only and may have
/// been written by a newer binary, where one unrecognised field must cost
/// the field and never the plan.
///
/// All three are the model's own text, trusted in context the way
/// `content` already is; none is ever rendered into the system prompt.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct TodoItem {
    pub content: String,
    pub status: Status,
    /// The step's expected outcome, one checkable sentence. Re-read with the
    /// plan, so the model meets its own prediction again after a compaction
    /// or a re-injection; scored by the appraisal when the step completes.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "de_lenient_string"
    )]
    pub expect: Option<String>,
    /// A command whose exit code says whether the step landed. **Frozen on
    /// completion, for the life of the plan**: while the step is open
    /// [`Tracked`] keeps the hash of the latest `check` it declared, and
    /// from the write that marks it `completed` that declaration stands — a
    /// different check on that write or on any later one, including after
    /// the step is reopened or dropped and re-added, is reported back as a
    /// tamper rather than accepted, the `expect.verify` discipline one tier
    /// down. The loop runs newly completed checks through ordinary shell
    /// dispatch, including approvals, hooks, sandbox and taint. Disabling
    /// `agent.step_checks` or refusing dispatch leaves completion unverified.
    #[serde(
        alias = "check_command",
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "de_lenient_string"
    )]
    pub check: Option<String>,
    /// How many tool calls the model expects the step to take. The
    /// residual against the actual span is the cheapest expectation error
    /// there is. The last open declaration is compared with unambiguous
    /// completed work in `planning::StepFeedback`; substantial overruns are
    /// recorded for calibration, not sufficient alone for a behavioral lesson.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "de_lenient_u32"
    )]
    pub expect_calls: Option<u32>,
}

impl TodoItem {
    pub fn new(content: impl Into<String>, status: Status) -> Self {
        TodoItem {
            content: content.into(),
            status,
            ..Default::default()
        }
    }

    /// The prediction fields, as the indented lines [`TodoTool::render`]
    /// writes under an item and [`TodoTool::parse_carried`] reads back.
    fn prediction_lines(&self) -> Vec<String> {
        let mut out = Vec::new();
        if let Some(e) = &self.expect {
            out.push(format!("    {EXPECT_KEY} {e}"));
        }
        if let Some(c) = &self.check {
            out.push(format!("    {CHECK_KEY} {c}"));
        }
        if let Some(n) = self.expect_calls {
            out.push(format!("    {EXPECT_CALLS_KEY} {n}"));
        }
        out
    }
}

const EXPECT_KEY: &str = "expect:";
const CHECK_KEY: &str = "check:";
const EXPECT_CALLS_KEY: &str = "expect_calls:";

/// A record's optional string, leniently: anything that is not a string is
/// absent, never an error. See [`TodoItem`]'s two policies.
/// What no plan field may carry, at either door. A newline would forge
/// plan lines through `render` → `parse_section`; a truncation marker —
/// `cap_result`'s or `thin_old_results`'s — would make every echo that
/// renders the step read as cut, so `parse_whole_echo` refused it, the
/// resume fell back to the raw input and the freeze read as empty: the
/// fifth door re-opened with a string instead of a truncation (found on
/// review). Both doors ask this one question so they cannot drift.
fn forges_a_line(s: &str) -> bool {
    s.contains(['\n', '\r'])
        || s.contains(crate::tool::CAP_MARKER)
        || s.contains(crate::compact::TRUNCATION_MARKER.trim())
}

fn de_lenient_string<'de, D>(d: D) -> std::result::Result<Option<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let v = Option::<Value>::deserialize(d)?;
    // The record door agrees with the model door ([`forges_a_line`]): a
    // record carrying a newline or a marker (no reachable writer today)
    // loses the field, never the plan. Trimmed, as the model door trims:
    // the two doors are described as symmetric, and `check_hash` already
    // trims, so a padded record value was the same freeze rendered with
    // different spacing (found on review).
    Ok(v.and_then(|v| v.as_str().map(|s| s.trim().to_string()))
        .filter(|s| !s.is_empty() && !forges_a_line(s)))
}

/// A record's optional count, leniently: anything that is not a
/// non-negative integer that fits is absent.
fn de_lenient_u32<'de, D>(d: D) -> std::result::Result<Option<u32>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let v = Option::<Value>::deserialize(d)?;
    Ok(v.and_then(|v| v.as_u64())
        .and_then(|n| u32::try_from(n).ok()))
}

/// One conversation's plan: the list, and what the whole of it serves.
///
/// **The goal belongs to the plan and not to each item**, which is a claim
/// about the world rather than a convenience — and it rests on the
/// conjunction of two facts, one of them very recent.
///
/// `TASK-AGENT-DESIGN.md` **D14** keys this tool by the run's workspace: one
/// workspace, one list. And since `b877e41` (2026-08-26) `tasks work` calls
/// `work::ensure(task_id)`, so each task run gets a workspace of its own —
/// before that every task run used the configured workspace and every task on
/// the board shared one key, which is the bug that commit fixed. Together
/// those give *one list, one task*, so for a delegated run a per-item goal
/// models a state that cannot arise, while costing a field the model must
/// repeat correctly on every item of every write, in the one tool whose whole
/// job is being cheap to keep updated.
///
/// **Not D11.** *One live run per task* is a one-writer rule about two runs
/// racing; it does not say a run serves only one task, and citing it here
/// would be the converse of what it states.
///
/// **The residual, stated so nobody relies on more than is true.** This tool
/// is registered once (`setup.rs`) and serves **chat** runs too, keyed by the
/// same workspace — and a long chat session in one directory legitimately
/// wanders across goals. There, a reference set early and never revised
/// becomes a line above the list that misdescribes it. Accepted: the field is
/// optional, the failure is ordinary staleness the next write corrects, and
/// per-item references would cost every run to fix the one kind that wanders.
/// So "cannot arise" is true of task runs and is not universal.
///
/// Putting it on the plan also makes the rendering fall out: the goal is one
/// line *above* the list rather than a suffix that has to be separated from
/// free-text content on the way back in.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Plan {
    /// What this plan is a decomposition of. `None` is the ordinary case for
    /// a chat run nobody delegated.
    pub goal: Option<GoalRef>,
    pub items: Vec<TodoItem>,
}

/// One plan per conversation, keyed by [`PlanKey`].
///
/// It held a single list for the lifetime of the *agent* until 2026-08-26,
/// which was correct while every front-end holding one served a single
/// conversation. `mecha serve` is one shared agent across every session, so
/// two runs shared one list and overwrote each other — and a UI polling the
/// handle rendered the wrong conversation's plan, which is worse than
/// rendering none, because a plausible list belonging to something else is
/// indistinguishable from this one's.
#[derive(Default)]
pub struct TodoTool {
    #[cfg(feature = "memory-prototype")]
    memory: Option<memory::TodoMemory>,
    #[cfg(feature = "memory-prototype")]
    pub(crate) step_sink: crate::memory_session::task_steps::StepRoutes,
    lists: Lists,
}

type Lists = std::sync::Arc<Mutex<HashMap<PlanKey, Tracked>>>;

/// Which conversation a plan belongs to: the key every tool with
/// per-conversation state shares ([`ConversationKey`], where the rule and its
/// incident are written down).
pub type PlanKey = super::ConversationKey;

/// One conversation's plan, and what the harness knows about how its steps
/// went.
///
/// The record beside the plan exists because **a step is closed by the model
/// and nothing checked it** (`docs/GOAL-SYSTEM-DESIGN.md` §5.5). Checking
/// needs two boundaries — where a step started and where it was called done —
/// and only this tool sees both: the loop owns the run's trace and stamps the
/// counters, but a *span* is a fact about a plan, which is the one thing the
/// loop must never learn about.
///
/// It is deliberately not a store. Nothing here survives the process, nothing
/// is written down, and a mark that goes missing costs one silent completion —
/// which is the right price, because the alternative is a second source of
/// truth about a plan whose record is already the transcript (D15).
#[derive(Default, Clone)]
struct Tracked {
    plan: Plan,
    #[cfg(feature = "memory-prototype")]
    inherited_checks: HashMap<String, String>,
    /// Where each started step's span began, keyed by the item's content.
    ///
    /// Content is the only handle a plan write offers — items carry no id, and
    /// giving them one would cost a field the model must repeat correctly on
    /// every write of the tool whose whole job is being cheap to keep updated.
    /// So a step whose *wording* is rewritten loses its mark and is appraised
    /// as nothing, which is the safe direction: silence, never a finding about
    /// a span that is not the one measured.
    started: HashMap<String, Mark>,
    observations: Vec<crate::planning::StepFeedback>,
    /// Steps already reported on, so a second identical reading escalates
    /// instead of asking for the same revision again (§5.5's bound).
    flagged: std::collections::HashSet<String>,
    /// Every step this plan has ever completed, most recent last, **not**
    /// pruned to the live plan the way `started`, `flagged` and `completed`
    /// are — so a completed step the model drops from the plan and later
    /// re-adds as in progress is still known to have been done, and counts
    /// as a reopen. The check-freeze code above exists because models take
    /// exactly that door; a reopen counter that read only the live plan
    /// would miss it while the step's second null completion still
    /// counted, deflating one rate and inflating the other (found on
    /// review). **Scoped to the run that completed the step** — the same
    /// scope as the counters it serves — because the lists are keyed by
    /// workspace and a history keyed by wording alone would make "run the
    /// tests" in the next, unrelated plan read as a reopen of the last one
    /// (found on the next review); entries from another run are dropped
    /// the moment a new one writes. A reopen consumes its entry, so one
    /// completion yields one reopen however often the step is dropped and
    /// re-added, and a completion is counted only when no entry exists,
    /// so a step dropped and re-added as completed is not counted twice.
    /// Bounded like `completed`.
    ever_completed: Vec<(u64, String)>,
    /// How many times this tool has been called for this plan — every call,
    /// including one whose input this tool rejects. A rejected write still
    /// touches nothing but this tool's own state, so it is bookkeeping too;
    /// see [`Tracked::observe`].
    ///
    /// Subtracted from every span: rewriting the list is bookkeeping, and a
    /// model that revises its plan three times mid-step would otherwise show
    /// three calls of "work" for a step where nothing happened.
    own_calls: u32,
    /// The outcome of the most recent call that was *not* this tool touching
    /// its own state, as of the last time [`Tracked::observe`] ran.
    ///
    /// `Work::last` cannot answer this: it is the raw trace's most recent
    /// entry, which is this tool's own call whenever one lands last. Tracked
    /// incrementally because a scalar count of "how many calls were ours"
    /// cannot say *which* position in the sequence they occupied.
    last_real: Option<crate::step::Outcome>,
    /// What `work.calls` will read once *this* call's own trace entry lands —
    /// set at the end of every [`Tracked::observe`]. The next call compares
    /// its own `work.calls` against this to tell whether anything landed in
    /// between besides our own entry.
    next_own_position: Option<u32>,
    /// Steps that landed cleanly, most recent last: `(content, calls)`. The
    /// baseline `step::escalation_candidate`'s span-outlier trigger compares
    /// against, and the siblings its escalation shows the model for context.
    ///
    /// Bounded at [`COMPLETED_HISTORY_CAP`] — a long resumed conversation
    /// revises its plan many times, and this is a rolling sense of "how big
    /// are this plan's steps", not a full history.
    completed: Vec<(String, u32)>,
    /// Each item's declared `check`, hashed, keyed by content like
    /// `started`. A step may revise its check while it is still open; from
    /// the write that marks it `completed` the check is **frozen for the
    /// life of the plan** — not until the step is reopened, which the first
    /// cut allowed and which released the freeze silently: reopen, write a
    /// new check, complete again, and `tampered` stayed at zero for the
    /// exact rewrite it exists to name (found on review). Dropping the step
    /// from the plan and re-adding it is the same door, so this map is
    /// never pruned by the live sweep. A write with a different check on a
    /// frozen step, whatever its status, is a tamper; the frozen hash
    /// stays and the write is echoed back as such.
    ///
    /// **Accepted residual: a reworded step is a new step.** The key is the
    /// item's content, as it is for `started`, `flagged` and `completed`,
    /// because content is the only handle a plan write offers; so
    /// completing `wire it` against `make test` and then writing `wire it.`
    /// completed against `true` freezes the second as a fresh step, with no
    /// tamper echoed (found on review). Closing it needs a key the model
    /// cannot rewrite — a per-item id, which costs the field the plan tool
    /// refuses for the reason its docstring gives, or a fold over the whole
    /// plan's frozen hashes. Named here beside the re-add case so a reader
    /// who sees re-add closed does not assume rename is.
    checks: HashMap<String, Freeze>,
    /// Tampers seen on this plan. Read by [`TodoTool::tampered_in`].
    tampered: u32,
}

/// One step's declared check and whether it may still change.
#[derive(Clone)]
struct Freeze {
    hash: u64,
    frozen: bool,
    /// The declared command itself, so a tampered write can have the frozen
    /// check put back into the plan it tried to rewrite. A hash alone could
    /// only *announce* the change while `self.plan = next` took it — the
    /// echo, the carried block and, once the executor lands, the command
    /// actually run all followed the rewrite (found on review).
    check: String,
}

fn check_hash(check: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    check.trim().hash(&mut h);
    h.finish()
}

/// See [`Tracked::completed`].
const COMPLETED_HISTORY_CAP: usize = 20;

/// Where one step's span starts, in the two units it has to be measured in.
#[derive(Clone, Copy)]
struct Mark {
    work: crate::step::Work,
    own_calls: u32,
}

impl Tracked {
    /// Register one call to this tool, before anything about its input is
    /// known — a call this tool goes on to reject is still this tool
    /// touching its own state and nothing else, so it counts as bookkeeping
    /// exactly like a successful write. Returns `own_calls` as it stood
    /// *before* this call, which is what a mark taken during this same call
    /// must record and what a span completing during it must subtract.
    ///
    /// Also brings `last_real` current. `next_own_position` says what
    /// `work.calls` will read once this call's own entry **and every
    /// approved sibling in its batch** has landed — `work.in_flight` is
    /// exactly that sibling count, since this same `Work` snapshot is
    /// shared by every call in one turn and predates all of them landing.
    /// Missing that term made the guard assume every one of this tool's own
    /// calls was the only call in its batch: the model doing real work and
    /// ticking the box in the same turn — the shape `in_flight` exists
    /// for — advanced `work.calls` by the whole batch size at the next
    /// check, the equality failed, and `last_real` was overwritten with
    /// whatever landed last, which was this tool's own entry whenever
    /// `todo` came last in the batch (the natural order: do the work, then
    /// tick the box).
    ///
    /// The comparison side strips `work.denied`: a call denied in the
    /// *same* turn as this one lands in `trace` ahead of this call (the
    /// gate loop pushes a denial immediately, before dispatching what it
    /// approved), so it is already counted in `work.calls` the instant this
    /// call sees it — not something to predict for later. Counting it as
    /// "something new happened" would let an unrelated sibling's refusal
    /// overwrite `last_real` with `Refused`, which is exactly the
    /// misattribution `span.denied` exists to suppress a different way;
    /// this guard must not re-introduce it through `last_real` instead.
    ///
    /// If the (denial-stripped) reading handed to the *next* call doesn't
    /// match the prediction, something else landed in between (or this is
    /// the first call ever, or the run restarted) and the fresh `work.last`
    /// is real work rather than our own echo. If it does match, nothing but
    /// our own batch happened and `last_real` carries over unchanged.
    ///
    /// **Accepted residual, in the safe direction.** A match means "only
    /// this batch's siblings landed," but a sibling's *outcome* is still
    /// invisible to this tool: `Work` is deliberately a handful of integers
    /// rather than a list, so nothing here can tell whether a failing
    /// sibling landed before or after this tool's own entry within the
    /// batch — that depends on the order the model happened to list the
    /// calls in, which this tool cannot see and must not guess at. When the
    /// sibling lands after, its failure is swallowed the same way an
    /// unbatched one is, one layer removed. This is the false-negative
    /// direction the module doc names as the one to prefer: a masked
    /// failure costs a missed finding, where guessing at an unknowable order
    /// risks the manufactured-failure false positive this fix exists to
    /// close. `in_flight` already suppresses the finding for *this* span
    /// while the batch is still forming; what survives past it is the
    /// span's own last-known reading, not a reconstruction of the batch.
    fn observe(&mut self, work: Option<crate::step::Work>) -> u32 {
        let before = self.own_calls;
        if let Some(work) = work {
            let settled = work.calls.saturating_sub(work.denied);
            if self.next_own_position != Some(settled) {
                self.last_real = work.last;
            }
            self.next_own_position = Some(work.calls + work.in_flight + 1);
        }
        self.own_calls += 1;
        before
    }

    /// Fold one plan write in, and say what the steps that just finished
    /// actually did.
    ///
    /// `work` is the run's counters as of *before* this turn's batch — which
    /// is also before this call itself reaches the trace. `own_calls_before`
    /// and `last_real` are [`Tracked::observe`]'s account of this same call,
    /// taken at the same instant, so their difference against a mark is a
    /// span. Anything unknown produces no line at all: a step never seen in
    /// progress, a run whose counters restarted, a context nobody stamped.
    fn advance(
        &mut self,
        mut next: Plan,
        work: Option<crate::step::Work>,
        own_calls_before: u32,
        last_real: Option<crate::step::Outcome>,
        step_escalation: Option<
            &std::sync::Arc<std::sync::Mutex<Option<crate::step::StepEscalation>>>,
        >,
        step_counts: Option<&crate::tool::StepCounts>,
    ) -> Vec<String> {
        let before: HashMap<&str, Status> = self
            .plan
            .items
            .iter()
            .map(|i| (i.content.as_str(), i.status))
            .collect();
        // The run this write belongs to, from the work tracker — the scope
        // of the completion history. Without a tracker there is no history:
        // nothing is consulted, nothing is written.
        let run = work.as_ref().map(|w| w.run);
        if let Some(run) = run {
            self.ever_completed.retain(|(r, _)| *r == run);
        }
        let in_history = |history: &[(u64, String)], content: &str| {
            run.is_some_and(|run| history.iter().any(|(r, k)| *r == run && k == content))
        };

        let mut lines = Vec::new();
        let mut tampered_steps = std::collections::HashSet::new();
        // The check freezes on the write that claims completion, and stays
        // frozen for the life of the plan. While the step is open the latest
        // declaration is the check; on the completing write the last open
        // declaration stands (a different check on that very write is the
        // post-hoc swap the freeze exists for, so the gate reads the item's
        // status *now*, not `was`); and once frozen, a different check on
        // any later write — reopened, re-added, whatever its status — is
        // reported **and put back**: the frozen command is substituted into
        // the plan this write becomes, so the echo, the carried block and
        // the executor all see the check the step was completed against.
        // Announcing the change while taking it was the first cut's shape
        // (found on review). A step completed with a check it never declared
        // while open freezes that first declaration. Runs ahead of the
        // status loop because that loop reads `next` immutably.
        for item in next.items.iter_mut() {
            let Some(check) = item.check.clone() else {
                // Omitting the field on the completing write is the same
                // post-hoc change as replacing its command. Preserve and
                // freeze the last open declaration before queueing checks.
                if let Some(f) = self
                    .checks
                    .get_mut(&item.content)
                    .filter(|f| f.frozen || item.status == Status::Completed)
                {
                    self.tampered += 1;
                    tampered_steps.insert(item.content.clone());
                    lines.push(format!(
                        "the check for step \"{}\" was dropped on or after the write that marked it \
                         done; the check it was completed against stands, and the change is \
                         recorded",
                        crate::step::ellipsize(&item.content, 60)
                    ));
                    item.check = Some(f.check.clone());
                    f.frozen = true;
                } else {
                    // An explicit withdrawal while still open is allowed.
                    // Do not resurrect that declaration on a later write.
                    self.checks.remove(&item.content);
                }
                continue;
            };
            let hash = check_hash(&check);
            let completing = item.status == Status::Completed;
            let prior = self.checks.get(&item.content).cloned();
            match prior {
                Some(f) if (f.frozen || completing) && f.hash != hash => {
                    self.tampered += 1;
                    tampered_steps.insert(item.content.clone());
                    lines.push(format!(
                        "the check for step \"{}\" was changed on or after the write that \
                         marked it done; the check it was completed against stands, and \
                         the change is recorded",
                        crate::step::ellipsize(&item.content, 60)
                    ));
                    item.check = Some(f.check.clone());
                    // The completing write is what freezes it, even when
                    // that write is the tamper.
                    if completing {
                        self.checks.insert(
                            item.content.clone(),
                            Freeze {
                                hash: f.hash,
                                frozen: true,
                                check: f.check,
                            },
                        );
                    }
                }
                Some(f) if f.frozen => {}
                Some(_) | None => {
                    // Open, or first seen: the latest declaration is the
                    // check, and the completing write is what freezes it.
                    self.checks.insert(
                        item.content.clone(),
                        Freeze {
                            hash,
                            frozen: completing,
                            check,
                        },
                    );
                }
            }
        }
        // `live` is computed here, before the item loop, rather than only
        // after it (its other use, in the sweep below) — a write that both
        // trims finished steps out of the plan *and* lands a new one in the
        // same call needs the pruned baseline for that landing's own
        // comparison, not just for steps *after* this write. Computing it
        // once and reading it twice also means the sweep below can't drift
        // from what the snapshot used.
        let live: std::collections::HashSet<&str> =
            next.items.iter().map(|i| i.content.as_str()).collect();

        // Snapshotted once, before this batch's own completions can reach
        // it: a model that marks two steps `completed` in one write (the
        // tool's own docstring discourages this — "as soon as it is done
        // rather than in a batch at the end" — but does not prevent it)
        // would otherwise have the *second* item's comparison silently
        // contaminated by the *first* item's own call count, pushed onto
        // `self.completed` earlier in this same loop. Every candidate this
        // batch produces is judged against the plan's history as it stood
        // before the batch, never against a sibling landing beside it —
        // and filtered by `live` for the same reason the sweep below prunes
        // it: a step this same write is dropping from the plan is not "the
        // plan's other completed steps" either, even though the retain
        // below has not run yet.
        let completed_before_this_batch: Vec<(String, u32)> = self
            .completed
            .iter()
            .filter(|(k, _)| live.contains(k.as_str()))
            .cloned()
            .collect();

        for item in &next.items {
            let was = before.get(item.content.as_str()).copied();
            match item.status {
                // Started, or restarted after a revision — either way the span
                // begins now. A revised step measured from its *first* start
                // would carry the failed attempt's work into the retry's
                // verdict.
                Status::InProgress if was != Some(Status::InProgress) => {
                    // A completed step set back to in progress is a reopen —
                    // the restart §17.7 item 2 wants counted before any
                    // nudge is delivered mid-run. Counted on the transition
                    // the plan itself records, not on any reading of why —
                    // and a step the plan dropped after completing it and
                    // now holds again as in progress is the same event by
                    // another door (`ever_completed`).
                    // `was` is never `InProgress` in this arm, so the only
                    // other doors are absent and pending — and a completed
                    // step parked as pending and then resumed is a reopen
                    // through the second (found on review, the third door).
                    let reopened = was == Some(Status::Completed)
                        || in_history(&self.ever_completed, &item.content);
                    if reopened {
                        // Consumed: this completion has now been restarted,
                        // and the next completion re-pushes the entry.
                        // Without this a reopened step dropped from the plan
                        // and re-added in progress counted a second reopen
                        // for one completion (found on review).
                        self.ever_completed.retain(|(_, k)| k != &item.content);
                        if let Some(counts) = step_counts {
                            counts
                                .reopens
                                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        }
                    }
                    if let Some(work) = work {
                        self.started.insert(
                            item.content.clone(),
                            Mark {
                                work,
                                own_calls: own_calls_before,
                            },
                        );
                    }
                }
                Status::Completed if was != Some(Status::Completed) => {
                    // Counted on the transition, before the span guard below:
                    // a completion with nothing to measure it against is still
                    // a completion, and the denominator must not depend on
                    // whether a mark existed. Not counted when the history
                    // already holds it: a step dropped from the plan and
                    // re-added as completed is one completion, not two (found
                    // on review) — a reopen consumed the entry, so a genuine
                    // second completion after a restart still counts.
                    let already = in_history(&self.ever_completed, &item.content);
                    if let Some(run) = run {
                        if !already {
                            self.ever_completed.push((run, item.content.clone()));
                            if self.ever_completed.len() > COMPLETED_HISTORY_CAP {
                                self.ever_completed.remove(0);
                            }
                        }
                    }
                    if !already {
                        if let Some(counts) = step_counts {
                            counts
                                .completions
                                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        }
                    }
                    let prediction = self
                        .plan
                        .items
                        .iter()
                        .find(|p| p.content == item.content && p.status != Status::Completed);
                    let actual_calls = self
                        .started
                        .get(&item.content)
                        .and_then(|mark| {
                            work.and_then(|w| {
                                w.since(
                                    mark.work,
                                    own_calls_before.saturating_sub(mark.own_calls),
                                    last_real,
                                )
                            })
                        })
                        .filter(|span| span.in_flight == 0 && span.denied == 0)
                        .map(|span| span.calls);
                    let observation = crate::planning::StepFeedback {
                        criterion: None,
                        completion_batch: Some(
                            next.items
                                .iter()
                                .filter(|i| {
                                    i.status == Status::Completed
                                        && before.get(i.content.as_str()).copied()
                                            != Some(Status::Completed)
                                })
                                .count() as u32,
                        ),
                        call_id: None,
                        unrunnable_check: None,
                        check_tampered: tampered_steps.contains(&item.content),
                        step: item.content.clone(),
                        goal: next.goal.clone(),
                        expected: prediction.and_then(|p| p.expect.clone()),
                        expected_calls: prediction.and_then(|p| p.expect_calls),
                        actual_calls,
                        verification: if item.check.is_some() {
                            crate::planning::Verification::Pending
                        } else {
                            crate::planning::Verification::NotDeclared
                        },
                    };
                    if observation.forecast_miss() {
                        lines.push(format!("Step \"{}\" exceeded its prior call estimate; check step boundaries and remaining work before revising the estimate. This alone does not establish unnecessary work.", crate::step::ellipsize(&item.content, 60)));
                    }
                    self.observations.push(observation);
                    let Some(mark) = self.started.remove(&item.content) else {
                        continue;
                    };
                    let Some(mut span) = work.and_then(|w| {
                        w.since(
                            mark.work,
                            own_calls_before.saturating_sub(mark.own_calls),
                            last_real,
                        )
                    }) else {
                        continue;
                    };
                    // Checks dispatch after completion. A previous step's check
                    // can fall inside this span when one write completes that
                    // step and opens this one. Only the executor's goal/step/
                    // call-id feedback can attribute checks, never global deltas.
                    span.checks_declared = 0;
                    span.checks_passed = 0;
                    // A span exists: this completion could have been a null,
                    // and is the null rate's denominator.
                    if let Some(counts) = step_counts {
                        counts
                            .measured
                            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    }
                    let finding = crate::step::appraise(span);
                    if finding == crate::step::Finding::Null {
                        if let Some(counts) = step_counts {
                            counts
                                .nulls
                                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        }
                    }
                    match finding.line(&item.content, self.flagged.contains(&item.content)) {
                        Some(line) => {
                            self.flagged.insert(item.content.clone());
                            lines.push(line);
                        }
                        // It landed, so the next thing to go wrong here is a
                        // first time again. Not while siblings are in flight
                        // or one was denied this turn: both read as landed
                        // because nothing is known yet or nothing here is
                        // attributable, neither of which is the same as
                        // having gone well.
                        None if span.in_flight == 0 && span.denied == 0 => {
                            self.flagged.remove(&item.content);
                            // A genuinely clean landing — not an ambiguous
                            // batch `appraise` defaulted to `Landed` — is a
                            // baseline worth remembering, and a candidate
                            // worth a second opinion (§5.5's escalation).
                            if let Some(slot) = step_escalation {
                                // `completed_before_this_batch` is filtered
                                // by `live`, which this item's own content
                                // is a member of — it is in `next.items`,
                                // being completed right now — so the batch
                                // filter alone does not exclude it. A step
                                // that completed once, was reopened, and is
                                // completing again here would otherwise see
                                // its own pre-revision span as one of "the
                                // plan's other completed steps": the
                                // opposite of round 12's fix, but the same
                                // bug — a step being counted as its own
                                // sibling — reached through the batch
                                // snapshot instead of the live push.
                                let siblings_excluding_self: Vec<(String, u32)> =
                                    completed_before_this_batch
                                        .iter()
                                        .filter(|(k, _)| k != &item.content)
                                        .cloned()
                                        .collect();
                                if let Some(escalation) = crate::step::escalation_candidate(
                                    span,
                                    &item.content,
                                    &siblings_excluding_self,
                                ) {
                                    // First candidate this batch wins. The
                                    // slot is always drained once per turn
                                    // (`agent.rs`'s read-clear-call-fold), so
                                    // it is empty going into this call —
                                    // `is_none` here means "nothing else in
                                    // *this* batch has claimed it yet", not
                                    // "an older, unconsumed candidate is
                                    // stale." Two steps completing in one
                                    // write is rare and the mechanism holds
                                    // exactly one candidate at a time by
                                    // design (`compact_requested`'s own
                                    // shape); silently letting a later item
                                    // overwrite an earlier one would make
                                    // which candidate survives an accident of
                                    // iteration order rather than a choice.
                                    let mut guard = slot.lock().unwrap_or_else(|e| e.into_inner());
                                    if guard.is_none() {
                                        *guard = Some(escalation);
                                    }
                                }
                            }
                            // Dedupe on content first, same as `started`
                            // (a `HashMap`, so a revision's fresh mark
                            // already replaces rather than doubles up): a
                            // step revised and completed twice would
                            // otherwise contribute two entries under the
                            // same name, inflating `completed.len()` and the
                            // mean it feeds, and letting a step be listed as
                            // its own sibling. Keeps the latest span, and
                            // moves the entry to the end so "most recent
                            // last" still holds for a step that was redone.
                            self.completed.retain(|(k, _)| k != &item.content);
                            self.completed.push((item.content.clone(), span.calls));
                            if self.completed.len() > COMPLETED_HISTORY_CAP {
                                self.completed.remove(0);
                            }
                        }
                        None => {}
                    }
                }
                _ => {}
            }
        }

        // A mark on an item the plan no longer holds describes work nobody is
        // doing, and would otherwise sit in the map for the life of the
        // conversation waiting for a step of the same wording to be re-added.
        // `completed` gets the same sweep: unlike `started`/`flagged`, it is
        // read by `escalation_candidate` as "the plan's other completed
        // steps", and a `TodoTool` list outlives any one plan written into it
        // — so without this, a wholesale plan rewrite (or, where the key is
        // a workspace, a second conversation reusing it) leaves stale entries
        // from a plan that no longer exists as the mean a new plan's steps
        // are judged against. Bounding `COMPLETED_HISTORY_CAP` protects
        // against unbounded growth; it does not scope the history to the
        // plan that is live now. `live` itself is the same set the snapshot
        // above filtered by — computed once, at the top of this call.
        self.started.retain(|k, _| live.contains(k.as_str()));
        self.flagged.retain(|k| live.contains(k.as_str()));
        self.completed.retain(|(k, _)| live.contains(k.as_str()));
        drop(live);

        for item in next
            .items
            .iter()
            .filter(|i| tampered_steps.contains(&i.content))
        {
            if !self.observations.iter().any(|s| s.step == item.content) {
                self.observations.push(crate::planning::StepFeedback {
                    criterion: None,
                    completion_batch: None,
                    call_id: None,
                    step: item.content.clone(),
                    goal: next.goal.clone(),
                    expected: item.expect.clone(),
                    expected_calls: item.expect_calls,
                    actual_calls: None,
                    verification: crate::planning::Verification::NotDeclared,
                    unrunnable_check: None,
                    check_tampered: true,
                });
            }
        }
        self.plan = next;
        lines
    }
}

impl TodoTool {
    fn parse_plan(input: &Value) -> std::result::Result<Plan, String> {
        let Some(raw) = input.get("items").and_then(Value::as_array) else {
            return Err(String::from(
                "`items` must be an array of {content, status}",
            ));
        };

        let mut items = Vec::with_capacity(raw.len());
        for (i, entry) in raw.iter().enumerate() {
            let Some(content) = entry.get("content").and_then(Value::as_str) else {
                return Err(format!("item {i} has no `content` string"));
            };
            // Same grammar, same rule as the predictions below: `render`
            // writes an item on one line and `parse_section` reads line by
            // line, so a newline in `content` re-parses its tail as further
            // items — a forged completed step carrying a `check:` the
            // freeze never saw. The hole predates the predictions in the
            // carried block; every resume now reads through this grammar
            // (found on review).
            if forges_a_line(content) {
                return Err(format!(
                    "item {i}: `content` must be a single line without a harness truncation marker"
                ));
            }
            // Trimmed and non-empty at the door, exactly as `parse_section`
            // reads a step back: a blank step rendered as `[ ] ` parsed to
            // nothing, so the echo's item count fell one short of its own
            // header and `parse_whole_echo` refused every echo in the
            // transcript — reverting every resume to the input, silently;
            // and a step padded with whitespace re-keyed its freeze without
            // the model rewording it (found on review).
            let content = content.trim();
            if content.is_empty() {
                return Err(format!("item {i}: `content` must not be empty"));
            }
            let status = match entry.get("status").and_then(Value::as_str) {
                Some("pending") => Status::Pending,
                Some("in_progress") => Status::InProgress,
                Some("completed") => Status::Completed,
                other => {
                    return Err(format!(
                        "item {i} has status {other:?}; expected pending, in_progress, or completed"
                    ))
                }
            };
            // Strict on the way in, like `serves`: the model can fix a wrong
            // type on the next call, and a silently dropped prediction
            // leaves a plan claiming less than the model believed it said.
            // Shape as well as type: `render` writes each prediction as one
            // indented line and `parse_carried` reads the section line by
            // line, so a value holding a newline splits across that boundary
            // and its tail re-parses as plan syntax — a `check` of
            // `make test\n[x] deploy` came back from a compaction as a
            // completed step nobody wrote, and an `expect` ending in
            // `\ncheck: …` came back carrying a check the step never
            // declared, which is the field slated for execution (found on
            // review). The model can fix a refused write on the next call.
            let string_field = |key: &str| -> std::result::Result<Option<String>, String> {
                match entry.get(key) {
                    None | Some(Value::Null) => Ok(None),
                    Some(Value::String(s)) if s.trim().is_empty() => Ok(None),
                    Some(Value::String(s)) if forges_a_line(s) => Err(format!(
                        "item {i}: `{key}` must be a single line without a harness truncation marker"
                    )),
                    Some(Value::String(s)) => Ok(Some(s.trim().to_string())),
                    Some(_) => Err(format!("item {i}: `{key}` must be a string")),
                }
            };
            let expect = string_field("expect")?;
            let check = if entry.get("check_command").is_some() {
                if entry.get("check").is_some() {
                    return Err(format!(
                        "item {i}: supply only `check_command`, not both check fields"
                    ));
                }
                string_field("check_command")?
            } else {
                string_field("check")?
            };
            let expect_calls = match entry.get("expect_calls") {
                None | Some(Value::Null) => None,
                Some(v) => match v.as_u64().and_then(|n| u32::try_from(n).ok()) {
                    Some(n) => Some(n),
                    None => {
                        return Err(format!(
                            "item {i}: `expect_calls` must be a non-negative integer"
                        ))
                    }
                },
            };
            items.push(TodoItem {
                content: content.to_string(),
                status,
                expect,
                check,
                expect_calls,
            });
        }

        // Strict on the way in, unlike every reader of a record: the model can
        // fix this on the next call, and a silently dropped reference leaves a
        // plan claiming to serve something it does not.
        let goal = match input.get("serves") {
            None | Some(Value::Null) => None,
            Some(value) => {
                // Present but not a string is an error, not an absence. The
                // object spelling — `{"kind": "task", "id": …}` — is the one a
                // model reaches for, and dropping it silently would leave a
                // plan claiming to serve nothing while the model believed it
                // had said so.
                let Some(raw) = value.as_str() else {
                    return Err(String::from("`serves` must be a string like `task:<id>`"));
                };
                // An empty string is how a model spells an omitted optional
                // field. Refusing it would throw away an otherwise-valid plan
                // update over a field that was not being used.
                if raw.trim().is_empty() {
                    None
                } else {
                    match raw.parse::<GoalRef>() {
                        Ok(goal) if goal.a_plan_can_name() => Some(goal),
                        Ok(goal) => return Err(GoalRef::not_a_plans_to_name(&goal)),
                        Err(e) => return Err(format!("`serves`: {e}")),
                    }
                }
            }
        };

        Ok(Plan { goal, items })
    }

    fn result_text(
        plan: &Plan,
        findings: &[String],
        context: Option<&crate::pressure::Forecast>,
    ) -> String {
        format!(
            "{}{}{}{}",
            Self::render(plan),
            Self::progress_note(plan),
            if findings.is_empty() {
                String::new()
            } else {
                format!("\n\n{}", findings.join("\n"))
            },
            context.map(|f| format!("\n\n{f}")).unwrap_or_default()
        )
    }

    fn finish_feedback(
        tracked: &mut Tracked,
        ctx: &ToolCtx,
        anchor: Option<GoalRef>,
        verified: &mut std::collections::HashSet<String>,
        checks_available: bool,
    ) -> (
        crate::planning::Feedback,
        std::collections::HashSet<String>,
        Option<String>,
    ) {
        let mut steps = std::mem::take(&mut tracked.observations);
        let mut removals = std::collections::HashSet::new();
        for step in &mut steps {
            step.call_id = ctx.call_id.clone();
            removals.insert(crate::planning::verification_key(
                step.goal.as_ref(),
                &step.step,
            ));
            if !checks_available && step.verification == crate::planning::Verification::Pending {
                step.verification = crate::planning::Verification::Skipped;
            }
        }
        for step in tracked
            .plan
            .items
            .iter()
            .filter(|s| s.status != Status::Completed)
        {
            removals.insert(crate::planning::verification_key(
                tracked.plan.goal.as_ref(),
                &step.content,
            ));
        }
        verified.retain(|key| !removals.contains(key));
        let mut decision = crate::planning::Decision::assess(
            &tracked.plan,
            anchor,
            ctx.goal_readings.as_deref(),
            ctx.context.as_ref().and_then(|f| f.turns_left),
            verified,
            ctx.goal_guidance,
            ctx.goal_commitments.as_deref(),
        );
        if let Some(bound) = &ctx.appraisal_evidence {
            decision.with_owner_evidence(bound);
        }
        let guidance = decision
            .applied
            .then(|| decision.action.guidance().to_string());
        (
            crate::planning::Feedback {
                steps,
                decisions: vec![decision],
            },
            removals,
            guidance,
        )
    }

    fn progress_note(plan: &Plan) -> String {
        let in_progress = plan
            .items
            .iter()
            .filter(|i| i.status == Status::InProgress)
            .count();
        if in_progress > 1 {
            format!("\n(note: {in_progress} items are in_progress — finish one before starting another)")
        } else {
            String::new()
        }
    }

    pub fn new() -> Self {
        Self::default()
    }

    /// Replace one run's list wholesale — the resume path.
    ///
    /// Only [`rehydrate`](Self::rehydrate) has any business calling this: a
    /// list set by anything other than the model's own `todo` write, or a
    /// faithful restoration of one, is a second author of state the tool is
    /// supposed to own. And every resume path goes through `rehydrate`,
    /// not here: this installs a plan with **no freezes**, which is right
    /// for a plan with no transcript behind it and wrong for one that has.
    ///
    /// A fresh record, not a plan swapped into the old one: the spans this
    /// tool measures are counted from a run's trace, and a plan restored from
    /// a transcript was written by a process whose counters are gone. Keeping
    /// the marks would measure the resumed run's work against the killed
    /// one's — the exact wrong-units mistake rung 4 made reading headroom off
    /// one run's outcome for a whole episode.
    pub fn set_plan_in(&self, key: &PlanKey, plan: Plan) {
        self.install_in(key, plan, HashMap::new());
    }

    /// [`set_plan_in`](Self::set_plan_in), plus freezes the plan itself
    /// no longer shows. The marks are dropped (above) but the freezes are
    /// not: a step the restored plan shows completed against a check is
    /// frozen against that check in the new process too, or a resume was
    /// the fourth door — `Tracked::default()` zeroed `checks`, so the next
    /// write could swap the check as a first declaration with nothing
    /// counted (found on review). `extra` carries every step the transcript
    /// froze ([`frozen_checks_from_transcript`]
    /// (Self::frozen_checks_from_transcript)) — the trimmed ones, and the
    /// plan's own — and **`extra` wins where both say something**, in the
    /// freeze map and in the plan itself: the body says why. `tampered`
    /// starts at zero, as the counter is per process and the transcript's
    /// own echoes already carry the earlier lines.
    fn install_in(&self, key: &PlanKey, mut plan: Plan, extra: HashMap<String, String>) {
        // The plan's own completed checks first, then the echo-derived
        // ones *over* them: when the plan came from a whole echo the two
        // agree, and when it came from the input fallback (a thinned echo)
        // the input may carry a tamper's rewrite while an earlier whole
        // echo carries the frozen command — the first cut let the plan win
        // and so let the fallback path re-freeze the rewrite (found on
        // review).
        let mut checks: HashMap<String, Freeze> = HashMap::new();
        for i in plan.items.iter().filter(|i| i.status == Status::Completed) {
            if let Some(c) = &i.check {
                checks.insert(
                    i.content.clone(),
                    Freeze {
                        hash: check_hash(c),
                        frozen: true,
                        check: c.clone(),
                    },
                );
            }
        }
        for (content, c) in extra {
            checks.insert(
                content,
                Freeze {
                    hash: check_hash(&c),
                    frozen: true,
                    check: c,
                },
            );
        }
        // And the plan carries the frozen command too, not only the map:
        // corrected in the map alone, the input fallback's rewrite stayed
        // in `tracked.plan`, so until the next write the echo and the
        // carried block re-read the rewrite to the model — and once checks
        // run, the plan is what runs (found on the nineteenth review pass).
        // The same restore `advance` performs on a tamper, at install time,
        // and status-blind as that one is: a frozen step the input fallback
        // hands back as `in_progress` kept its rewrite through a filter on
        // `Completed` (found on the twentieth).
        for i in plan.items.iter_mut() {
            if let Some(f) = checks.get(&i.content) {
                if i.check.as_deref() != Some(f.check.as_str()) {
                    i.check = Some(f.check.clone());
                }
            }
        }
        self.lists.lock().unwrap_or_else(|e| e.into_inner()).insert(
            key.clone(),
            Tracked {
                plan,
                checks,
                ..Tracked::default()
            },
        );
    }

    /// Restore a resumed conversation's plan from its own transcript.
    ///
    /// Returns the number of items restored, or `None` when the transcript
    /// held no plan. **D15.** The list lives in memory, which was fine while a
    /// run ended when its conversation did; a task outlives its run by
    /// construction (D13), and on resume the *model* re-reads its plan from
    /// the transcript echo while a UI polling this handle sees nothing. The
    /// model knows where it got to and the card shows no progress — D5's
    /// divergence, arriving from the side the harness controls.
    ///
    /// Deliberately not a stored copy beside the session. The transcript is
    /// already the record, and a second copy is the thing that can disagree
    /// with it — the objection that keeps a mecha-side store of task runs from
    /// existing, and the reason the TUI reads a trigger's last answer from the
    /// session file rather than caching it.
    pub fn rehydrate(&self, key: &PlanKey, messages: &[Message]) -> Option<usize> {
        #[cfg(feature = "memory-prototype")]
        if self.memory.is_some() {
            return None;
        }
        let plan = Self::plan_from_transcript(messages)?;
        let n = plan.items.len();
        // Freezes from every echo the transcript holds, not only the plan
        // it ends on: a completed step trimmed from the plan before the
        // resume — the tool's own docstring encourages trimming finished
        // steps — was absent from the restored plan and so re-added
        // unfrozen, the drop-then-re-add door with a process boundary in
        // the middle (found on review).
        self.install_in(key, plan, Self::frozen_checks_from_transcript(messages));
        Some(n)
    }

    /// Every step a transcript's `todo` echoes — and its carried block —
    /// show completed against a check, with the check as the *latest*
    /// record showed it — which is the frozen one, since `advance` renders
    /// the echo after putting a tampered check back. Walked oldest-first so
    /// a later echo overrides an earlier one for the same step text; the
    /// last plan's items are covered by construction, and the trimmed ones
    /// are the point.
    ///
    /// Both places a plan survives, the same two `plan_from_transcript`
    /// reads: `compact::rebuild` drops every message between the head and
    /// the cut, so after a compaction the carried block is the *only*
    /// record of a step completed before it — and a freeze read from echoes
    /// alone let a step trimmed after the compaction re-add unfrozen on a
    /// resume, the trimmed-before-resume door with a compaction in the
    /// middle (found on the eighteenth review pass). The block sits in the
    /// head message, so the oldest-first walk reaches it first and every
    /// later echo overrides it.
    pub fn frozen_checks_from_transcript(messages: &[Message]) -> HashMap<String, String> {
        let mut failed: std::collections::HashSet<&str> = Default::default();
        for b in messages.iter().flat_map(|m| m.content.iter()) {
            if let Block::ToolResult {
                tool_use_id,
                is_error: true,
                ..
            } = b
            {
                failed.insert(tool_use_id.as_str());
            }
        }
        let mut todo_ids: std::collections::HashSet<&str> = Default::default();
        for b in messages.iter().flat_map(|m| m.content.iter()) {
            if let Block::ToolUse { id, name, .. } = b {
                if name == "todo" && !failed.contains(id.as_str()) {
                    todo_ids.insert(id.as_str());
                }
            }
        }
        let mut frozen = HashMap::new();
        let take = |plan: Plan, frozen: &mut HashMap<String, String>| {
            for item in plan.items {
                if item.status == Status::Completed {
                    if let Some(c) = item.check {
                        frozen.insert(item.content, c);
                    }
                }
            }
        };
        for (index, message) in messages.iter().enumerate() {
            for b in &message.content {
                match b {
                    Block::ToolResult {
                        tool_use_id,
                        content,
                        is_error: false,
                    } => {
                        if !todo_ids.contains(tool_use_id.as_str()) {
                            continue;
                        }
                        // A cut echo is skipped, not merged: a `check:` line that
                        // fell past the cut must not read as "no check", and a
                        // partial list must not override a whole earlier one.
                        if let Some(plan) = Self::parse_whole_echo(content) {
                            take(plan, &mut frozen);
                        }
                        for (name, command) in Self::retired_checks(&messages[index..], tool_use_id)
                        {
                            if frozen.get(name).is_some_and(|prior| prior == command) {
                                frozen.remove(name);
                            }
                        }
                    }
                    Block::Text { text } if text.trim_start().starts_with(CARRIED_HEADER) => {
                        // The block is written whole by `rebuild` and is a
                        // `Text`, which neither truncator touches.
                        take(Self::parse_carried(text), &mut frozen);
                    }
                    _ => {}
                }
            }
        }
        frozen
    }

    // The check result can follow a shortened echo. Only use the harness
    // feedback for this successful write, up to the next model turn.
    fn retired_checks<'a>(
        batch: &'a [Message],
        id: &'a str,
    ) -> impl Iterator<Item = (&'a str, &'a str)> {
        batch
            .iter()
            .take_while(|m| m.harness || m.role != crate::message::Role::Assistant)
            .filter_map(|m| m.planning.as_ref())
            .flat_map(|f| &f.steps)
            .filter(move |s| s.call_id.as_deref() == Some(id))
            .filter_map(|s| {
                let command = s.unrunnable_check.as_deref()?;
                s.could_not_run(command)
                    .then_some((s.step.as_str(), command))
            })
    }

    /// The most recent plan a transcript records, from either of the two
    /// places one can survive.
    ///
    /// Walked newest-first, and the order does the arbitration for free: a
    /// `todo` call made after a compaction is found before the carried block,
    /// which sits in the head message and is therefore reached last.
    ///
    /// Two sources rather than one, because they cover disjoint cases. The
    /// **tool input** is structured and exact, and is what an uncompacted
    /// transcript holds. But a compaction *removes* those blocks — `rebuild`
    /// keeps the rendered list in the carried-state block instead — and a run
    /// long enough to compact is precisely the long-running delegation this
    /// exists for, so reading only the inputs would fail on the motivating
    /// case and succeed on the easy one.
    ///
    /// A write whose result was an error restored nothing at the time and
    /// restores nothing now: the tool rejected it, so the list it names never
    /// existed.
    pub fn from_transcript(messages: &[Message]) -> Option<Vec<TodoItem>> {
        Self::plan_from_transcript(messages).map(|p| p.items)
    }

    /// The same walk, keeping what the plan serves.
    pub fn plan_from_transcript(messages: &[Message]) -> Option<Plan> {
        // Every `todo` result, by id: the error flag, and the echo — the
        // plan as the tool *kept* it, rendered after `advance`. **The echo
        // outranks the input.** The model's raw `ToolUse.input` is what it
        // asked for, and after a tamper that carries the rewritten check
        // while the echo carries the frozen one; restoring the input on a
        // resume froze the rewrite as a first declaration, which is the
        // fifth door and the one that would have been executed (found on
        // review). The input is the fallback for an echo this binary
        // cannot parse — a result truncated by a newer renderer, say.
        let mut failed: std::collections::HashSet<&str> = Default::default();
        let mut echoes: HashMap<&str, &str> = HashMap::new();
        for b in messages.iter().flat_map(|m| m.content.iter()) {
            if let Block::ToolResult {
                tool_use_id,
                is_error,
                content,
                ..
            } = b
            {
                if *is_error {
                    failed.insert(tool_use_id.as_str());
                } else {
                    echoes.insert(tool_use_id.as_str(), content.as_str());
                }
            }
        }

        for (index, msg) in messages.iter().enumerate().rev() {
            for block in msg.content.iter().rev() {
                match block {
                    Block::ToolUse { id, name, input }
                        if name == "todo" && !failed.contains(id.as_str()) =>
                    {
                        if let Some(echo) = echoes.get(id.as_str()) {
                            // Only a *whole* echo. The way results get cut
                            // in this repo — `compact::thin_old_results`,
                            // `tool::cap_result` — leaves a parseable
                            // prefix, not an unparseable blob: a twelve-step
                            // plan thinned to 240 chars parses to four
                            // steps, and taking those as the plan installed
                            // a third of the work and lost every `check:`
                            // past the cut (found on review). The echo's own
                            // `done/total` header says how many steps the
                            // tool kept, and that is the integrity check.
                            if let Some(plan) = Self::parse_whole_echo(echo) {
                                return Some(plan);
                            }
                        }
                        if let Some(items) = input.get("items") {
                            if let Ok(mut items) =
                                serde_json::from_value::<Vec<TodoItem>>(items.clone())
                            {
                                // Lenient on the way in: this is a record, and
                                // a kind this binary has not heard of must
                                // cost the reference rather than the plan.
                                let goal = input
                                    .get("serves")
                                    .and_then(Value::as_str)
                                    .and_then(GoalRef::parse_lenient);
                                if echoes.contains_key(id.as_str()) {
                                    for (name, command) in
                                        Self::retired_checks(&messages[index + 1..], id)
                                    {
                                        if let Some(item) = items.iter_mut().find(|i| {
                                            i.content == name && i.status == Status::Completed
                                        }) {
                                            item.check = None;
                                            item.expect.get_or_insert_with(|| command.to_owned());
                                        }
                                    }
                                }
                                return Some(Plan { goal, items });
                            }
                        }
                    }
                    Block::Text { text } if text.trim_start().starts_with(CARRIED_HEADER) => {
                        let plan = Self::parse_carried(text);
                        if !plan.items.is_empty() {
                            return Some(plan);
                        }
                    }
                    _ => {}
                }
            }
        }
        None
    }

    /// The `## todo` section of a carried-state block, back into items.
    ///
    /// The inverse of [`render`](Self::render), and a round-trip test says so.
    /// Stops at the next `## ` because the block carries every stateful tool's
    /// section, not only this one.
    fn parse_carried(text: &str) -> Plan {
        let mut lines = text.lines().skip_while(|l| l.trim() != "## todo");
        if lines.next().is_none() {
            return Plan::default();
        }
        let section: Vec<&str> = lines
            .take_while(|l| !l.trim_start().starts_with("## "))
            .collect();
        Self::parse_section(&section)
    }

    /// A `todo` result's echo — [`render`](Self::render)'s output, which is
    /// the carried section without its header, followed by the findings
    /// and the headroom line, neither of which carries a marker. The same
    /// grammar as the carried block, so the two readers cannot drift.
    fn parse_rendered(text: &str) -> Plan {
        let lines: Vec<&str> = text.lines().collect();
        Self::parse_section(&lines)
    }

    /// The `{done}/{total} done` line `render` writes above the list, as
    /// the total. `None` when the echo has no such line — an empty list's
    /// echo, or one cut before it.
    fn rendered_total(text: &str) -> Option<usize> {
        text.lines().find_map(|l| {
            let l = l.trim();
            let rest = l.strip_suffix(" done")?;
            let (_, total) = rest.split_once('/')?;
            total.parse().ok()
        })
    }

    /// [`parse_rendered`](Self::parse_rendered), trusted only when the list
    /// it yields is as long as the header says the tool kept — a thinned
    /// or capped echo is a prefix, and a prefix must not stand in for the
    /// plan or for its freezes.
    fn parse_whole_echo(text: &str) -> Option<Plan> {
        // A marker anywhere is a cut somewhere, and a cut that lands at or
        // after the last item's marker leaves the count intact while
        // dropping that step's `check:` line — a prefix the header could
        // not see (found on review). Both truncators write a marker, so the
        // marker is the honest test and the count is the second one.
        if text.contains(crate::compact::TRUNCATION_MARKER.trim())
            || text.contains(crate::tool::CAP_MARKER)
        {
            return None;
        }
        let plan = Self::parse_rendered(text);
        let whole = Self::rendered_total(text).is_some_and(|n| n == plan.items.len());
        (whole && !plan.items.is_empty()).then_some(plan)
    }

    fn parse_section(section: &[&str]) -> Plan {
        // Anchored to the first non-empty line, because `render` always writes
        // it there. Scanning the whole section would let an item whose
        // *content* contains a line beginning `serves task:…` supply the
        // plan's goal — free text deciding what the run is for.
        let goal = section
            .iter()
            .find(|l| !l.trim().is_empty())
            .and_then(|l| l.trim().strip_prefix(SERVES))
            .and_then(GoalRef::parse_lenient);
        let mut items: Vec<TodoItem> = Vec::new();
        for line in section {
            let line = line.trim();
            // A prediction line belongs to the item above it. Checked before
            // the marker split so a step whose *content* begins with one of
            // these words is still an item: the marker comes first on an
            // item line and never on a prediction line.
            if let Some(last) = items.last_mut() {
                if let Some(rest) = line.strip_prefix(EXPECT_KEY) {
                    last.expect = Some(rest.trim().to_string()).filter(|s| !s.is_empty());
                    continue;
                }
                if let Some(rest) = line.strip_prefix(CHECK_KEY) {
                    last.check = Some(rest.trim().to_string()).filter(|s| !s.is_empty());
                    continue;
                }
                if let Some(rest) = line.strip_prefix(EXPECT_CALLS_KEY) {
                    last.expect_calls = rest.trim().parse().ok();
                    continue;
                }
            }
            let Some(split) = line.char_indices().nth(3).map(|(i, _)| i) else {
                continue;
            };
            let (marker, rest) = line.split_at(split);
            let status = match marker {
                "[ ]" => Status::Pending,
                "[~]" => Status::InProgress,
                "[x]" => Status::Completed,
                _ => continue,
            };
            let content = rest.trim();
            if !content.is_empty() {
                items.push(TodoItem::new(content, status));
            }
        }
        Plan { goal, items }
    }

    /// Drop the plan kept under `key`. An incognito chat's plan lives
    /// only here, in memory; closing the chat must not leave it behind.
    pub fn forget_in(&self, key: &PlanKey) {
        self.lists
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(key);
    }

    /// One run's list, for a UI that wants to render progress live.
    ///
    /// An absent key is an empty list rather than an error: a conversation
    /// that has not written a plan and one that never will look the same from
    /// here, and both render as no pane.
    pub fn items_in(&self, key: &PlanKey) -> Vec<TodoItem> {
        #[cfg(feature = "memory-prototype")]
        if let Some(memory) = &self.memory {
            return memory.plan().items;
        }
        self.lists
            .lock()
            .unwrap()
            .get(key)
            .map(|t| t.plan.items.clone())
            .unwrap_or_default()
    }

    /// What this run's plan serves, if it said.
    pub fn goal_in(&self, key: &PlanKey) -> Option<GoalRef> {
        #[cfg(feature = "memory-prototype")]
        if let Some(memory) = &self.memory {
            return memory.plan().goal;
        }
        self.lists
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(key)?
            .plan
            .goal
            .clone()
    }

    fn render(plan: &Plan) -> String {
        if plan.items.is_empty() {
            // Still say what it was for. Carrying it across a compaction needs
            // items — `carried_state` treats an empty section as "the plan is
            // finished" — but the echo is what the model reads *this* turn,
            // and a goal it cannot see is one it cannot re-state.
            return match &plan.goal {
                Some(goal) => format!("{SERVES} {goal}\n(the list is empty)"),
                None => "(the list is empty)".to_string(),
            };
        }
        let done = plan
            .items
            .iter()
            .filter(|i| i.status == Status::Completed)
            .count();
        // Above the list, not beside an item: what the steps are *for* is the
        // half a summariser drops, and it has to be the first thing read back.
        let mut out = String::new();
        if let Some(goal) = &plan.goal {
            out.push_str(&format!("{SERVES} {goal}\n"));
        }
        out.push_str(&format!("{done}/{} done\n", plan.items.len()));
        for item in &plan.items {
            out.push_str(&format!("{} {}\n", item.status.marker(), item.content));
            // Under the item, indented, so the prediction rides the same
            // echo and the same carried block as the step it belongs to —
            // a re-read plan is a re-read prediction.
            for line in item.prediction_lines() {
                out.push_str(&line);
                out.push('\n');
            }
        }
        out
    }

    /// Tampers recorded on this conversation's plan — a completed step's check
    /// rewritten after the fact. Not yet folded into `RunStats` (the loop
    /// would have to ask this tool by name, which it never does); exposed so
    /// a caller that already holds the tool can read it.
    pub fn tampered_in(&self, key: &PlanKey) -> u32 {
        #[cfg(feature = "memory-prototype")]
        if let Some(memory) = &self.memory {
            return memory.tampered();
        }
        self.lists
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(key)
            .map(|t| t.tampered)
            .unwrap_or(0)
    }
}

#[async_trait]
impl Tool for TodoTool {
    fn name(&self) -> &str {
        "todo"
    }

    fn description(&self) -> &str {
        "Record and update your task list for multi-step work. If a task will take more \
         than three tool calls, call this FIRST, before any other tool, and keep the list \
         updated as you work. Pass the COMPLETE list every time — it replaces what was \
         there, so include finished items with status `completed`. Exactly one item should \
         be `in_progress` at a time, and an item should be marked `completed` as soon as \
         it is done rather than in a batch at the end. If the work serves a task on \
         the board or a line of the owner's charter, pass `serves` — and pass it on \
         every write, like `items`, because both replace what was there. Skip this \
         tool only for work of one or two steps. Declare a checkable `expect`, a relevant \
         shell `check_command`, and an `expect_calls` estimate when useful. Use the observed result to \
         revise remaining work. A completed status alone is not proof of success."
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "items": {
                    "type": "array",
                    "description": "The complete task list, in order.",
                    "items": {
                        "type": "object",
                        "properties": {
                            "content": {
                                "type": "string",
                                "description": "One concrete step, phrased as an action."
                            },
                            "status": {
                                "type": "string",
                                "enum": ["pending", "in_progress", "completed"]
                            },
                            "expect": {
                                "type": "string",
                                "description": "Optional. What will be true when this step is done, \
                                                as one checkable sentence."
                            },
                            "check_command": {
                                "type": "string",
                                "description": "Optional shell command, e.g. `test -s answer.txt`. Exit 0 verifies the step. Runs through normal shell guards on completion. Put sentences in `expect`."
                            },
                            "expect_calls": {
                                "type": "integer",
                                "minimum": 0,
                                "description": "Optional. How many tool calls you expect this \
                                                step to take."
                            }
                        },
                        "required": ["content", "status"]
                    }
                },
                "serves": {
                    "type": "string",
                    "description": "Optional. What this whole plan is working toward: \
                                    `task:<id>` for a task on the board, or `charter:<id>` \
                                    for the charter line it serves (the ids are listed in \
                                    the Charter section of your instructions). Pass it on \
                                    every write, like `items` — it is replaced, not merged."
                }
            },
            "required": ["items"]
        })
    }

    fn read_only(&self) -> bool {
        #[cfg(feature = "memory-prototype")]
        if self.memory.is_some() {
            return false;
        }
        true
    }

    fn effect(&self) -> Option<super::effect::Effect> {
        #[cfg(feature = "memory-prototype")]
        if self.memory.is_some() {
            return Some(super::effect::Effect::StoreWrite);
        }
        None
    }

    fn capabilities(&self) -> super::Capabilities {
        #[cfg(feature = "memory-prototype")]
        if self.memory.is_some() {
            return super::Capabilities {
                private_data: true,
                ..Default::default()
            };
        }
        super::Capabilities::default()
    }

    /// The list survives a compaction verbatim.
    ///
    /// The model re-reads its plan every turn through the echo in the last
    /// `todo` result — which is a *message*, and therefore exactly the kind of
    /// thing a compaction summarises away. That made this tool's whole
    /// mechanism quietly conditional on the transcript never getting long,
    /// which is the one situation the list matters most in: the measured
    /// failure of summarisation is that it keeps what is true and drops how
    /// far you got, and this list is nothing but how far you got.
    ///
    /// Rendered rather than summarised, because the tool holds the exact
    /// current answer and a summariser would only be a lossy path to a worse
    /// copy of it.
    fn carried_state(&self, ctx: &ToolCtx) -> Option<CarriedState> {
        #[cfg(feature = "memory-prototype")]
        if let Some(memory) = &self.memory {
            let plan = memory.plan();
            return (!plan.items.is_empty()).then(|| CarriedState {
                label: "todo".into(),
                body: Self::render(&plan),
            });
        }
        let lists = self.lists.lock().unwrap_or_else(|e| e.into_inner());
        let plan = &lists.get(&PlanKey::of(ctx))?.plan;
        // An empty list is genuinely nothing to carry, and an empty section in
        // the prompt reads as "the plan is finished" rather than "there was
        // never a plan".
        if plan.items.is_empty() {
            return None;
        }
        Some(CarriedState {
            label: "todo".into(),
            body: Self::render(plan),
        })
    }

    /// `/clear` and a finished batch item both mean "this conversation is
    /// over", and the plan is conversation state like any other.
    ///
    /// It went unimplemented while the list was agent-wide, when the same
    /// omission merely meant a stale pane. Keyed by workspace (every front end
    /// that stamps no conversation) it is worse: a cleared conversation and
    /// the next one share a jail, so yesterday's plan
    /// would survive into today's run *and* be spliced into its compaction by
    /// `carried_state` — which is precisely the "plausible list belonging to
    /// something else" the keying was introduced to prevent, arriving through
    /// the one door the keying does not close.
    ///
    /// Clears every workspace rather than one, because the trait method says
    /// nothing about which conversation ended and the registry calls it on a
    /// front-end that has exactly one. That is also what bounds the map: a
    /// long-lived process minting a new session key per conversation
    /// (`serve::session_workspace`) would otherwise accumulate one entry per
    /// session for the life of the process.
    fn forget_conversation_state(&self) {
        self.lists.lock().unwrap_or_else(|e| e.into_inner()).clear();
    }

    /// One conversation's plan, for a process whose agent serves many.
    fn forget_conversation(&self, key: &PlanKey) {
        self.forget_in(key);
    }

    async fn call(&self, input: Value, ctx: &ToolCtx) -> Result<ToolOutput> {
        #[cfg(feature = "memory-prototype")]
        if let Some(memory) = &self.memory {
            return memory.call(input, ctx);
        }
        // Registered before validation, and unconditionally: a write this
        // tool goes on to reject below is still this tool touching its own
        // state and nothing else, so it must count as bookkeeping exactly
        // like a successful one — never as work that failed.
        let (own_calls_before, last_real) = {
            let mut lists = self.lists.lock().unwrap_or_else(|e| e.into_inner());
            let tracked = lists.entry(PlanKey::of(ctx)).or_default();
            let own_calls_before = tracked.observe(ctx.work);
            (own_calls_before, tracked.last_real)
        };

        let plan = match Self::parse_plan(&input) {
            Ok(plan) => plan,
            Err(error) => return Ok(ToolOutput::err(error)),
        };
        let goal = plan.goal.clone();

        // §17.7 item 4's sensor: every plan write is judged against the
        // goal the owner last confirmed, before the tracker reshapes it.
        if let Some(track) = &ctx.goal_track {
            track.note_plan(goal.as_ref());
        }
        // What the steps that just finished actually did, against the run's
        // own record of what it has done. The harness computes the fact; the
        // plan action it argues for — accept, revise the step, revise the
        // plan, escalate — is the model's next call, because the plan is the
        // model's. §5.5.
        //
        // Rendered *after* `advance`, from the plan the tracker kept, not
        // from the input: `advance` may put a frozen check back into a step
        // that tried to rewrite it, and an echo rendered from the input
        // showed the rewrite directly under the line saying the old check
        // stood (found on review).
        let (findings, rendered) = {
            let mut lists = self.lists.lock().unwrap_or_else(|e| e.into_inner());
            let tracked = lists.entry(PlanKey::of(ctx)).or_default();
            let previous: std::collections::HashSet<String> = tracked
                .plan
                .items
                .iter()
                .filter(|i| i.status == Status::Completed)
                .map(|i| i.content.clone())
                .collect();
            #[cfg(feature = "memory-prototype")]
            let sink = self.step_sink.get(&PlanKey::of(ctx));
            #[cfg(feature = "memory-prototype")]
            let mut required = Vec::new();
            #[cfg(feature = "memory-prototype")]
            {
                if ctx
                    .board_completion
                    .0
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .is_some()
                {
                    return Ok(ToolOutput::err(
                        "Wait for the step check before revising the list.",
                    ));
                }
                // A rehydrated tracker can have lost a trimmed declaration.
                // Compare with the command's author at bind, even then.
                if let Some(checks) = sink
                    .as_ref()
                    .and_then(|s| s.inherited.lock().unwrap_or_else(|e| e.into_inner()).take())
                {
                    tracked.inherited_checks = checks;
                }
                let can_check = ctx.step_checks.is_some()
                    && ctx.plan_feedback.is_some()
                    && ctx.call_id.is_some();
                for item in &plan.items {
                    let Some(command) = tracked.inherited_checks.get(&item.content) else {
                        continue;
                    };
                    let completing =
                        item.status == Status::Completed && !previous.contains(&item.content);
                    let changed = item.check.as_ref() != Some(command);
                    // With an executor, advance puts back a known declaration
                    // on completion. Never run a substitute on an empty tracker.
                    let effective = tracked
                        .checks
                        .get(&item.content)
                        .map(|f| &f.check)
                        .or(item.check.as_ref());
                    if (!can_check && (completing || changed))
                        || (completing && effective != Some(command))
                    {
                        return Ok(ToolOutput::err(memory::CHECK_REQUIRED));
                    }
                    if completing {
                        required.push(item.content.clone());
                    }
                }
            }
            #[cfg(feature = "memory-prototype")]
            let prior = (!required.is_empty()).then(|| tracked.clone());
            let findings = tracked.advance(
                plan,
                ctx.work,
                own_calls_before,
                last_real,
                ctx.step_escalation.as_ref(),
                ctx.step_counts.as_deref(),
            );
            #[cfg(feature = "memory-prototype")]
            for item in &tracked.plan.items {
                if tracked
                    .inherited_checks
                    .get(&item.content)
                    .is_some_and(|command| item.check.as_ref() != Some(command))
                {
                    tracked.inherited_checks.remove(&item.content);
                }
            }
            if let Some(queue) = &ctx.step_checks {
                let mut queue = queue.lock().unwrap_or_else(|e| e.into_inner());
                for item in tracked
                    .plan
                    .items
                    .iter()
                    .filter(|i| i.status == Status::Completed && !previous.contains(&i.content))
                {
                    if let Some(command) = &item.check {
                        {
                            queue.push(crate::step::CheckRequest {
                                call_id: ctx.call_id.clone(),
                                #[cfg(feature = "memory-prototype")]
                                inherited: required.contains(&item.content),
                                step: item.content.clone(),
                                goal: tracked.plan.goal.clone(),
                                tool: "shell".into(),
                                input: json!({"command": command}),
                            });
                        }
                    }
                }
            }
            let mut findings = findings;
            if ctx.step_checks_unavailable
                && ctx.step_checks.is_none()
                && tracked.plan.items.iter().any(|item| {
                    item.status == Status::Completed
                        && !previous.contains(&item.content)
                        && item.check.is_some()
                })
            {
                findings.push(
                    "A declared plan check was not run; completion remains unverified.".into(),
                );
            }
            if let Some(feedback) = &ctx.plan_feedback {
                let mut feedback = feedback.lock().unwrap_or_else(|e| e.into_inner());
                let mut verified = ctx.verified_steps.lock().unwrap_or_else(|e| e.into_inner());
                let (contribution, _, guidance) = Self::finish_feedback(
                    tracked,
                    ctx,
                    ctx.goal_track.as_ref().and_then(|g| g.anchor()),
                    &mut verified,
                    ctx.step_checks.is_some(),
                );
                // Keep the snapshot and its place in this batch together under
                // the ordinary list lock. No store access on the tool path.
                #[cfg(feature = "memory-prototype")]
                if let Some(sink) = &sink {
                    sink.observe(ctx, &input, &feedback, &contribution, || {
                        memory::board_snapshot(tracked)
                    });
                }
                feedback.steps.extend(contribution.steps);
                feedback.decisions.extend(contribution.decisions);
                findings.extend(guidance);
            } else {
                #[cfg(feature = "memory-prototype")]
                if let Some(sink) = &sink {
                    sink.feedback_off(ctx);
                }
                tracked.observations.clear();
            }
            let rendered = tracked.plan.clone();
            #[cfg(feature = "memory-prototype")]
            if let Some(prior) = prior {
                *ctx.board_completion
                    .0
                    .lock()
                    .unwrap_or_else(|e| e.into_inner()) = Some(memory::Proposed {
                    call: ctx.call_id.clone().expect("checked before advancing"),
                    required,
                    lists: self.lists.clone(),
                    key: PlanKey::of(ctx),
                    next: std::mem::replace(tracked, prior),
                    sink,
                });
            }
            (findings, rendered)
        };
        Ok(ToolOutput::ok(Self::result_text(
            &rendered,
            &findings,
            ctx.context.as_ref(),
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[tokio::test]
    async fn todo_offers_check_command_and_keeps_the_old_record_spelling() {
        let tool = TodoTool::new();
        let schema = tool.input_schema();
        let fields = &schema["properties"]["items"]["items"]["properties"];
        assert!(fields.get("check").is_none());
        assert!(fields["check_command"]["description"]
            .as_str()
            .unwrap()
            .contains("test -s answer.txt"));
        assert!(fields["expect"]["description"]
            .as_str()
            .unwrap()
            .contains("sentence"));
        for key in ["check_command", "check"] {
            let input = json!({"items":[{"content":"Write","status":"pending",(key):"test -s answer.txt"}]});
            let parsed = TodoTool::parse_plan(&input).unwrap();
            let saved = json!(parsed.items);
            assert_eq!(saved[0]["check"], "test -s answer.txt");
            assert!(saved[0].get("check_command").is_none());
            let raw = Message::assistant(vec![Block::ToolUse {
                id: "todo-1".into(),
                name: "todo".into(),
                input,
            }]);
            assert_eq!(TodoTool::from_transcript(&[raw]).unwrap(), parsed.items);
        }
        for item in [
            json!({"check_command":42}),
            json!({"check_command":"true\n[x] Inject"}),
            json!({"check_command":"true","check":"false"}),
        ] {
            let mut item = item;
            item["content"] = json!("Write");
            item["status"] = json!("pending");
            let out = tool
                .call(json!({"items":[item]}), &ToolCtx::default())
                .await
                .unwrap();
            assert!(out.is_error && out.content.contains("check_command"));
        }
    }

    #[tokio::test]
    async fn writing_the_list_echoes_it_back_with_progress() {
        let tool = TodoTool::new();
        let ctx = ToolCtx::default();
        let out = tool
            .call(
                json!({"items": [
                    {"content": "read the config", "status": "completed"},
                    {"content": "fix the port", "status": "in_progress"},
                    {"content": "run the tests", "status": "pending"}
                ]}),
                &ctx,
            )
            .await
            .unwrap();

        assert!(!out.is_error);
        assert!(out.content.starts_with("1/3 done"));
        assert!(out.content.contains("[x] read the config"));
        assert!(out.content.contains("[~] fix the port"));
        assert!(out.content.contains("[ ] run the tests"));
        assert_eq!(tool.items_in(&PlanKey::of(&ctx)).len(), 3);
    }

    #[tokio::test]
    async fn the_list_is_replaced_not_appended() {
        let tool = TodoTool::new();
        let ctx = ToolCtx::default();
        tool.call(
            json!({"items": [{"content": "a", "status": "pending"}]}),
            &ctx,
        )
        .await
        .unwrap();
        tool.call(
            json!({"items": [{"content": "b", "status": "pending"}]}),
            &ctx,
        )
        .await
        .unwrap();

        let items = tool.items_in(&PlanKey::of(&ctx));
        assert_eq!(items.len(), 1, "a write replaces the whole list");
        assert_eq!(items[0].content, "b");
    }

    #[tokio::test]
    async fn a_plan_cannot_name_what_only_the_harness_seeds() {
        // A trigger name and a front-door seq are guessable; the harness
        // seeds them when it starts a run, and a plan that could name one
        // could put an invented pointer into the graph (review of #292).
        for serves in ["trigger:morning", "request:1"] {
            let tool = TodoTool::new();
            let out = tool
                .call(
                    json!({
                        "items": [{"content": "draft the reply", "status": "in_progress"}],
                        "serves": serves,
                    }),
                    &ToolCtx::default(),
                )
                .await
                .unwrap();
            assert!(out.is_error, "{serves}: {}", out.content);
            assert!(
                out.content.contains("set by the harness"),
                "{}",
                out.content
            );
        }
    }

    #[tokio::test]
    async fn a_plan_can_name_what_it_serves_and_echoes_it_above_the_list() {
        let tool = TodoTool::new();
        let ctx = ToolCtx::default();
        let out = tool
            .call(
                json!({
                    "items": [{"content": "draft the reply", "status": "in_progress"}],
                    "serves": "task:01J8ZK",
                }),
                &ctx,
            )
            .await
            .unwrap();
        assert!(!out.is_error);
        // Above the list, because the echo is what the model re-reads every
        // turn and what survives a compaction.
        assert!(
            out.content.starts_with("serves task:01J8ZK\n"),
            "{}",
            out.content
        );
        assert_eq!(
            tool.goal_in(&PlanKey::of(&ctx)),
            Some(GoalRef::Task("01J8ZK".into()))
        );
    }

    /// The model-facing direction is strict, the opposite of every reader of a
    /// record. A dropped reference would leave a plan claiming to serve
    /// something it does not, and the model can fix this on the next call.
    #[tokio::test]
    async fn a_malformed_goal_is_reported_rather_than_silently_dropped() {
        let tool = TodoTool::new();
        let ctx = ToolCtx::default();
        let out = tool
            .call(
                json!({
                    "items": [{"content": "a", "status": "pending"}],
                    "serves": "epic:7",
                }),
                &ctx,
            )
            .await
            .unwrap();
        assert!(out.is_error);
        assert!(
            out.content.contains("not a kind of goal"),
            "{}",
            out.content
        );
        assert!(
            tool.items_in(&PlanKey::of(&ctx)).is_empty(),
            "a rejected write changes nothing"
        );
    }

    #[tokio::test]
    async fn no_check_queue_notices_new_completions_once_and_preserves_frozen_checks() {
        let tool = TodoTool::new();
        let ctx = ToolCtx {
            step_checks_unavailable: true,
            ..Default::default()
        };
        let notice = "A declared plan check was not run; completion remains unverified.";
        for (status, check, expected_notices) in [
            ("in_progress", "original", 0),
            ("completed", "replacement", 1),
            ("completed", "original", 0),
        ] {
            let out = tool
                .call(
                    json!({"items":[
                        {"content":"work", "status":status, "check":check},
                        {"content":"more work", "status":status, "check":"second"}
                    ]}),
                    &ctx,
                )
                .await
                .unwrap();
            assert!(!out.is_error);
            assert!(!out.external);
            assert_eq!(out.content.matches(notice).count(), expected_notices);
            assert!(out.content.contains("original"));
        }
        assert_eq!(tool.tampered_in(&PlanKey::of(&ctx)), 1);
    }

    #[tokio::test]
    async fn a_plan_that_serves_nothing_renders_no_goal_line() {
        let tool = TodoTool::new();
        let ctx = ToolCtx::default();
        let out = tool
            .call(
                json!({"items": [{"content": "a", "status": "pending"}]}),
                &ctx,
            )
            .await
            .unwrap();
        assert!(!out.is_error);
        assert!(out.content.starts_with("0/1 done"), "{}", out.content);
        assert_eq!(tool.goal_in(&PlanKey::of(&ctx)), None);
    }

    /// Present but not a string is an error, not an absence. The object
    /// spelling is the one a model reaches for, and dropping it silently would
    /// leave a plan serving nothing while the model believed it had said so.
    #[tokio::test]
    async fn a_non_string_goal_is_reported_rather_than_silently_dropped() {
        let tool = TodoTool::new();
        let ctx = ToolCtx::default();
        let out = tool
            .call(
                json!({
                    "items": [{"content": "a", "status": "pending"}],
                    "serves": {"kind": "task", "id": "01J8ZK"},
                }),
                &ctx,
            )
            .await
            .unwrap();
        assert!(out.is_error, "{}", out.content);
        assert!(out.content.contains("must be a string"), "{}", out.content);
        assert!(tool.items_in(&PlanKey::of(&ctx)).is_empty());
    }

    /// An empty string is how a model spells an unused optional field.
    /// Refusing it would discard an otherwise-valid plan update over a field
    /// that was not being used.
    #[tokio::test]
    async fn an_empty_goal_means_omitted_and_does_not_cost_the_write() {
        let tool = TodoTool::new();
        let ctx = ToolCtx::default();
        let out = tool
            .call(
                json!({
                    "items": [{"content": "a", "status": "pending"}],
                    "serves": "",
                }),
                &ctx,
            )
            .await
            .unwrap();
        assert!(!out.is_error, "{}", out.content);
        assert_eq!(
            tool.items_in(&PlanKey::of(&ctx)).len(),
            1,
            "the plan was kept"
        );
        assert_eq!(tool.goal_in(&PlanKey::of(&ctx)), None);
    }

    /// The echo is what the model reads this turn. A goal it cannot see is one
    /// it cannot re-state on the next write.
    #[tokio::test]
    async fn an_empty_list_still_says_what_it_was_for() {
        let tool = TodoTool::new();
        let ctx = ToolCtx::default();
        let out = tool
            .call(json!({"items": [], "serves": "task:01J8ZK"}), &ctx)
            .await
            .unwrap();
        assert!(!out.is_error);
        assert!(
            out.content.contains("serves task:01J8ZK"),
            "{}",
            out.content
        );
    }

    #[tokio::test]
    async fn a_bad_status_is_reported_rather_than_silently_dropped() {
        let tool = TodoTool::new();
        let ctx = ToolCtx::default();
        let out = tool
            .call(json!({"items": [{"content": "a", "status": "done"}]}), &ctx)
            .await
            .unwrap();
        assert!(out.is_error);
        assert!(out.content.contains("expected pending"));
        assert!(
            tool.items_in(&PlanKey::of(&ctx)).is_empty(),
            "a rejected write changes nothing"
        );
    }

    fn ctx_in(dir: &str) -> ToolCtx {
        ToolCtx {
            workspace: PathBuf::from(dir),
            ..Default::default()
        }
    }

    /// The D14 property, and the reason this tool stopped holding one list.
    ///
    /// Fails on the old behaviour: a single `Mutex<Vec<TodoItem>>` returns
    /// b's plan for a's workspace, which is precisely the "plausible list
    /// belonging to something else" a UI cannot detect.
    #[tokio::test]
    async fn two_workspaces_keep_separate_lists() {
        let tool = TodoTool::new();
        let (a, b) = (ctx_in("/w/a"), ctx_in("/w/b"));

        tool.call(
            json!({"items": [{"content": "a", "status": "pending"}]}),
            &a,
        )
        .await
        .unwrap();
        tool.call(
            json!({"items": [{"content": "b", "status": "pending"}]}),
            &b,
        )
        .await
        .unwrap();

        let (ia, ib) = (
            tool.items_in(&PlanKey::of(&a)),
            tool.items_in(&PlanKey::of(&b)),
        );
        assert_eq!(ia.len(), 1);
        assert_eq!(ib.len(), 1);
        assert_eq!(ia[0].content, "a", "b's write must not reach a's list");
        assert_eq!(ib[0].content, "b");
    }

    use crate::message::Role;

    fn todo_call(id: &str, items: &[(&str, &str)]) -> Message {
        let items: Vec<Value> = items
            .iter()
            .map(|(c, s)| json!({"content": c, "status": s}))
            .collect();
        Message {
            harness: false,
            plan_results: Vec::new(),
            planning: None,
            tool_provenance: Default::default(),
            role: Role::Assistant,
            content: vec![Block::ToolUse {
                id: id.into(),
                name: "todo".into(),
                input: json!({ "items": items }),
            }],
        }
    }

    fn result(id: &str, is_error: bool) -> Message {
        Message {
            harness: false,
            plan_results: Vec::new(),
            planning: None,
            tool_provenance: Default::default(),
            role: Role::User,
            content: vec![Block::ToolResult {
                tool_use_id: id.into(),
                content: "ok".into(),
                is_error,
            }],
        }
    }

    /// The ordinary resume: an uncompacted transcript still holds the
    /// structured input of the last write.
    #[tokio::test]
    async fn a_resumed_transcript_restores_the_last_plan() {
        let tool = TodoTool::new();
        let ws = PathBuf::from("/w/a");
        let msgs = vec![
            todo_call("t1", &[("first", "completed")]),
            result("t1", false),
            todo_call("t2", &[("first", "completed"), ("second", "in_progress")]),
            result("t2", false),
        ];

        assert!(
            tool.items_in(&PlanKey::Workspace(ws.to_path_buf()))
                .is_empty(),
            "nothing before the resume"
        );
        assert_eq!(
            tool.rehydrate(&PlanKey::Workspace(ws.to_path_buf()), &msgs),
            Some(2)
        );

        let items = tool.items_in(&PlanKey::Workspace(ws.to_path_buf()));
        assert_eq!(items[0].content, "first");
        assert_eq!(items[1].status, Status::InProgress);
    }

    /// Two conversations in one workspace keep two plans. A reopened `main`
    /// transcript runs in `work/web/main` under its own key beside the new
    /// `main`, and its plan showed in main (2026-10-19). Fails on the old
    /// behaviour: keyed by workspace, the resume and the write both land on
    /// main's list.
    #[tokio::test]
    async fn two_conversations_in_one_workspace_keep_separate_plans() {
        let tool = TodoTool::new();
        let in_chat = |key: &str| ToolCtx {
            workspace: PathBuf::from("/w/web/main"),
            conversation: Some(key.into()),
            ..Default::default()
        };
        let (main, reopened) = (in_chat("main"), in_chat("resumed-1"));

        tool.call(
            json!({"items": [{"content": "main step", "status": "in_progress"}]}),
            &main,
        )
        .await
        .unwrap();
        // The reopened chat's plan comes back from its own transcript, under
        // its own key, and its next write stays there.
        let recorded = vec![
            todo_call("t1", &[("earlier step", "completed")]),
            result("t1", false),
        ];
        assert_eq!(tool.rehydrate(&PlanKey::of(&reopened), &recorded), Some(1));
        tool.call(
            json!({"items": [
                {"content": "earlier step", "status": "completed"},
                {"content": "later step", "status": "in_progress"}
            ]}),
            &reopened,
        )
        .await
        .unwrap();

        let ours = tool.items_in(&PlanKey::Conversation("main".into()));
        assert_eq!(ours.len(), 1, "the reopened chat's plan reached main");
        assert_eq!(ours[0].content, "main step");
        let theirs = tool.items_in(&PlanKey::Conversation("resumed-1".into()));
        assert_eq!(
            theirs
                .iter()
                .map(|i| i.content.as_str())
                .collect::<Vec<_>>(),
            ["earlier step", "later step"]
        );
        // Nothing wrote by the directory, so nothing reads back by it.
        assert!(tool
            .items_in(&PlanKey::Workspace(PathBuf::from("/w/web/main")))
            .is_empty());
        // And a compaction in main carries main's plan, not the neighbour's.
        let carried = tool.carried_state(&main).expect("main has a plan").body;
        assert!(carried.contains("main step"));
        assert!(!carried.contains("later step"), "{carried}");
    }

    /// A write the tool rejected never changed the list, so restoring it would
    /// invent a plan the conversation never had.
    #[tokio::test]
    async fn a_rejected_write_is_not_restored() {
        let tool = TodoTool::new();
        let ws = PathBuf::from("/w/a");
        let msgs = vec![
            todo_call("t1", &[("real plan", "in_progress")]),
            result("t1", false),
            todo_call("t2", &[("rejected plan", "in_progress")]),
            result("t2", true),
        ];

        tool.rehydrate(&PlanKey::Workspace(ws.to_path_buf()), &msgs)
            .unwrap();
        let items = tool.items_in(&PlanKey::Workspace(ws.to_path_buf()));
        assert_eq!(items.len(), 1);
        assert_eq!(
            items[0].content, "real plan",
            "the rejected write is skipped"
        );
    }

    /// The motivating case: a compaction removes the `todo` calls and keeps
    /// the rendered list in the carried block, so reading only tool inputs
    /// would fail on exactly the long-running delegation this is for.
    #[tokio::test]
    async fn a_compacted_transcript_restores_from_the_carried_block() {
        let tool = TodoTool::new();
        let ws = PathBuf::from("/w/a");
        // The real shape `compact::rebuild` produces: the original task, the
        // summary, and the carried state as three blocks on one head message —
        // not one block, which is what this test asserted until it failed and
        // sent me back to read `rebuild`.
        let head = Message {
            harness: false,
            plan_results: Vec::new(),
            planning: None,
            tool_provenance: Default::default(),
            role: Role::User,
            content: vec![
                Block::text("the original task"),
                Block::text("\n\n[Earlier turns were compacted to fit the context window.]"),
                Block::text(format!(
                    "\n\n{CARRIED_HEADER}\n\n## todo\n1/2 done\n                     [x] read the thread\n[~] draft the reply\n"
                )),
            ],
        };

        assert_eq!(
            tool.rehydrate(&PlanKey::Workspace(ws.to_path_buf()), &[head]),
            Some(2)
        );
        let items = tool.items_in(&PlanKey::Workspace(ws.to_path_buf()));
        assert_eq!(items[0].content, "read the thread");
        assert_eq!(items[0].status, Status::Completed);
        assert_eq!(items[1].content, "draft the reply");
        assert_eq!(items[1].status, Status::InProgress);
    }

    /// Newest wins, and the walk order gives it for free: a write made after
    /// the compaction supersedes the block in the head message.
    #[tokio::test]
    async fn a_write_after_the_compaction_beats_the_carried_block() {
        let tool = TodoTool::new();
        let ws = PathBuf::from("/w/a");
        let msgs = vec![
            Message {
                harness: false,
                plan_results: Vec::new(),
                planning: None,
                tool_provenance: Default::default(),
                role: Role::User,
                content: vec![Block::text(format!(
                    "{CARRIED_HEADER}\n\n## todo\n0/1 done\n[ ] stale\n"
                ))],
            },
            todo_call("t9", &[("current", "in_progress")]),
            result("t9", false),
        ];

        tool.rehydrate(&PlanKey::Workspace(ws.to_path_buf()), &msgs)
            .unwrap();
        assert_eq!(
            tool.items_in(&PlanKey::Workspace(ws.to_path_buf()))[0].content,
            "current"
        );
    }

    /// `parse_carried` is the inverse of `render`, and drift between them
    /// would restore a plan that silently lost its statuses.
    #[test]
    fn rendering_and_parsing_round_trip() {
        let items = vec![
            TodoItem::new("read the config", Status::Completed),
            TodoItem::new("fix the port", Status::InProgress),
            TodoItem::new("run the tests", Status::Pending),
        ];
        // With a goal, because *what the steps are for* is exactly the half a
        // summariser drops — carrying the list across a compaction and losing
        // what it serves would reproduce, one field down, the failure
        // `carried_state` exists to prevent.
        let plan = Plan {
            goal: Some(GoalRef::Task("01J8ZK".into())),
            items: items.clone(),
        };
        let block = format!("{CARRIED_HEADER}\n\n## todo\n{}\n", TodoTool::render(&plan));
        assert!(
            block.contains("serves task:01J8ZK"),
            "the goal is rendered above the list: {block}"
        );

        let back = TodoTool::parse_carried(&block);
        assert_eq!(back, plan);

        // And a plan that serves nothing round-trips as one, rather than
        // acquiring a reference on the way back.
        let bare = Plan { goal: None, items };
        let block = format!("{CARRIED_HEADER}\n\n## todo\n{}\n", TodoTool::render(&bare));
        assert_eq!(TodoTool::parse_carried(&block), bare);
    }

    /// Free text must not be able to say what the run is for. `render` always
    /// writes the goal on the section's first line, so the parser anchors
    /// there — an unanchored scan let an item whose *content* held a line
    /// beginning `serves task:…` supply the plan's goal.
    #[test]
    fn an_item_whose_content_looks_like_a_goal_line_does_not_become_one() {
        let block =
            format!("{CARRIED_HEADER}\n\n## todo\n0/1 done\n[ ] paste this:\nserves task:99\n");
        assert_eq!(TodoTool::parse_carried(&block).goal, None);
    }

    /// A record written by a newer binary naming a kind this one has never
    /// heard of costs the reference and nothing else. The opposite policy from
    /// the model-facing direction, which errors — see `goal`.
    #[test]
    fn a_carried_goal_of_an_unknown_kind_does_not_cost_the_plan() {
        let block = format!("{CARRIED_HEADER}\n\n## todo\nserves epic:7\n1/1 done\n[x] mine\n");
        let back = TodoTool::parse_carried(&block);
        assert_eq!(back.goal, None);
        assert_eq!(back.items.len(), 1, "the plan survives its unreadable goal");
    }

    /// A block carries every stateful tool's section, so the walk must stop
    /// at the next heading rather than swallowing a neighbour's lines.
    #[test]
    fn a_neighbouring_carried_section_is_not_absorbed() {
        let block =
            format!("{CARRIED_HEADER}\n\n## todo\n1/1 done\n[x] mine\n\n## skill\n[x] not mine\n");
        let plan = TodoTool::parse_carried(&block);
        assert_eq!(plan.items.len(), 1);
        assert_eq!(plan.items[0].content, "mine");
    }

    /// A transcript with no plan restores nothing, rather than an empty list
    /// that would render as "the plan is finished".
    #[test]
    fn a_transcript_with_no_plan_restores_nothing() {
        assert!(TodoTool::from_transcript(&[Message::user("hello")]).is_none());
        assert!(TodoTool::from_transcript(&[]).is_none());
    }

    /// `/clear` ends a conversation, and the plan is conversation state. With
    /// the list keyed by workspace and a cleared conversation keeping the same
    /// jail, a surviving list would be spliced into the *next* conversation's
    /// compaction by `carried_state` — the exact failure the keying was for,
    /// through the one door keying does not close.
    #[tokio::test]
    async fn clearing_a_conversation_drops_its_plan() {
        let tool = TodoTool::new();
        let ctx = ToolCtx::default();
        tool.call(
            json!({"items": [{"content": "old business", "status": "in_progress"}]}),
            &ctx,
        )
        .await
        .unwrap();
        assert_eq!(tool.items_in(&PlanKey::of(&ctx)).len(), 1);

        tool.forget_conversation_state();
        assert!(
            tool.items_in(&PlanKey::of(&ctx)).is_empty(),
            "the plan is gone"
        );
        assert!(
            tool.carried_state(&ctx).is_none(),
            "and cannot reach the next conversation's compaction"
        );
    }

    /// A compaction carries the *compacting run's* plan, not whichever list
    /// was written most recently by anyone.
    #[tokio::test]
    async fn carried_state_belongs_to_the_run_being_compacted() {
        let tool = TodoTool::new();
        let (a, b) = (ctx_in("/w/a"), ctx_in("/w/b"));

        tool.call(
            json!({"items": [{"content": "ship a", "status": "in_progress"}]}),
            &a,
        )
        .await
        .unwrap();
        tool.call(
            json!({"items": [{"content": "ship b", "status": "in_progress"}]}),
            &b,
        )
        .await
        .unwrap();

        let carried = tool.carried_state(&a).expect("a has a list to carry");
        assert!(carried.body.contains("ship a"));
        assert!(
            !carried.body.contains("ship b"),
            "a compaction must not carry another conversation's plan"
        );

        // A run that never wrote a list carries nothing, rather than
        // inheriting a neighbour's.
        assert!(tool.carried_state(&ctx_in("/w/c")).is_none());
    }

    #[tokio::test]
    async fn multiple_in_progress_items_get_a_nudge() {
        let tool = TodoTool::new();
        let out = tool
            .call(
                json!({"items": [
                    {"content": "a", "status": "in_progress"},
                    {"content": "b", "status": "in_progress"}
                ]}),
                &ToolCtx::default(),
            )
            .await
            .unwrap();
        assert!(!out.is_error, "the write still lands");
        assert!(out.content.contains("finish one before starting another"));
    }

    // --- step appraisal (`docs/GOAL-SYSTEM-DESIGN.md` §5.5) ---
    //
    // The pure arithmetic is tested in `step.rs`; what these cover is the
    // wiring, which is where the false positives live — a reading that fires
    // on ordinary work is a line the model learns to skip.

    use crate::step::{Outcome, Work};

    /// The counters as the loop would stamp them: `calls` is everything in the
    /// run's trace, this tool's own writes included.
    fn work_ctx(run: u64, calls: u32, last: Option<Outcome>) -> ToolCtx {
        ToolCtx {
            work: Some(
                Work {
                    calls,
                    last,
                    ..Work::default()
                }
                .in_run(run),
            ),
            ..ToolCtx::default()
        }
    }

    #[tokio::test]
    async fn a_previous_steps_check_cannot_fail_the_next_steps_span() {
        let todo = TodoTool::new();
        todo.call(
            json!({"items":[{"content":"first","status":"in_progress"}]}),
            &work_ctx(1, 0, None),
        )
        .await
        .unwrap();
        todo.call(json!({"items":[{"content":"first","status":"completed"},{"content":"second","status":"in_progress"}]}),&work_ctx(1,1,Some(Outcome::Ok))).await.unwrap();
        let mut ctx = work_ctx(1, 3, Some(Outcome::Ok));
        ctx.work.as_mut().unwrap().checks_declared = 1;
        let result = todo.call(json!({"items":[{"content":"first","status":"completed"},{"content":"second","status":"completed"}]}),&ctx).await.unwrap();
        assert!(
            !result
                .content
                .contains("the check it declared did not pass"),
            "{}",
            result.content
        );
    }

    /// Same, with `in_flight` siblings — the batched shape, where this same
    /// `Work` snapshot is handed to every approved call in the turn before
    /// any of them (this one included) has landed.
    fn batched_work_ctx(run: u64, calls: u32, last: Option<Outcome>, in_flight: u32) -> ToolCtx {
        ToolCtx {
            work: Some(
                Work {
                    calls,
                    last,
                    in_flight,
                    ..Work::default()
                }
                .in_run(run),
            ),
            ..ToolCtx::default()
        }
    }

    async fn write(tool: &TodoTool, ctx: &ToolCtx, items: Value) -> String {
        tool.call(json!({ "items": items }), ctx)
            .await
            .unwrap()
            .content
    }

    #[tokio::test]
    async fn a_step_with_work_behind_it_is_appraised_silently() {
        let tool = TodoTool::new();
        write(
            &tool,
            &work_ctx(1, 0, None),
            json!([{"content": "fix the port", "status": "in_progress"}]),
        )
        .await;
        // Two calls of real work, plus the write above, now in the trace.
        let out = write(
            &tool,
            &work_ctx(1, 3, Some(Outcome::Ok)),
            json!([{"content": "fix the port", "status": "completed"}]),
        )
        .await;
        assert!(
            !out.contains("fix the port\""),
            "the common path says nothing: {out}"
        );
    }

    #[tokio::test]
    async fn a_step_marked_done_with_nothing_behind_it_says_so() {
        let tool = TodoTool::new();
        write(
            &tool,
            &work_ctx(1, 0, None),
            json!([{"content": "fix the port", "status": "in_progress"}]),
        )
        .await;
        // The only call since is the write above.
        let out = write(
            &tool,
            &work_ctx(1, 1, Some(Outcome::Ok)),
            json!([{"content": "fix the port", "status": "completed"}]),
        )
        .await;
        assert!(out.contains("no tool calls behind it"), "{out}");
        // The list itself is still the first thing the model reads.
        assert!(out.starts_with("1/1 done"));
    }

    /// The null step masked by the bookkeeping that announced it: three plan
    /// writes are three trace entries, and counting them as work is how a step
    /// where nothing happened reads as busy.
    #[tokio::test]
    async fn revising_the_plan_is_not_work() {
        let tool = TodoTool::new();
        let started = json!([{"content": "fix the port", "status": "in_progress"}]);
        write(&tool, &work_ctx(1, 0, None), started.clone()).await;
        write(&tool, &work_ctx(1, 1, Some(Outcome::Ok)), started).await;
        let out = write(
            &tool,
            &work_ctx(1, 2, Some(Outcome::Ok)),
            json!([{"content": "fix the port", "status": "completed"}]),
        )
        .await;
        assert!(out.contains("no tool calls behind it"), "{out}");
    }

    #[tokio::test]
    async fn a_step_never_seen_in_progress_is_not_appraised() {
        let tool = TodoTool::new();
        // Straight to done in one write: there is no span, and inventing a
        // start would measure the whole run against one item.
        let out = write(
            &tool,
            &work_ctx(1, 4, Some(Outcome::Ok)),
            json!([{"content": "fix the port", "status": "completed"}]),
        )
        .await;
        assert!(!out.contains("no tool calls"), "{out}");
    }

    #[tokio::test]
    async fn an_unstamped_context_makes_no_claim() {
        let tool = TodoTool::new();
        let bare = ToolCtx::default();
        write(
            &tool,
            &bare,
            json!([{"content": "fix the port", "status": "in_progress"}]),
        )
        .await;
        let out = write(
            &tool,
            &bare,
            json!([{"content": "fix the port", "status": "completed"}]),
        )
        .await;
        assert!(
            !out.contains("no tool calls"),
            "nobody measured, so nothing is claimed: {out}"
        );
    }

    /// The chat shape. A step started before the user last spoke has a mark in
    /// the previous run's units, and differencing across that would announce
    /// the null step on ordinary work.
    #[tokio::test]
    async fn a_step_spanning_two_runs_is_unmeasurable_rather_than_empty() {
        let tool = TodoTool::new();
        write(
            &tool,
            &work_ctx(1, 6, Some(Outcome::Ok)),
            json!([{"content": "fix the port", "status": "in_progress"}]),
        )
        .await;
        let out = write(
            &tool,
            &work_ctx(2, 1, Some(Outcome::Ok)),
            json!([{"content": "fix the port", "status": "completed"}]),
        )
        .await;
        assert!(!out.contains("no tool calls"), "{out}");
    }

    #[tokio::test]
    async fn a_second_bad_reading_on_one_step_stops_asking_for_a_revision() {
        let tool = TodoTool::new();
        let started = json!([{"content": "fix the port", "status": "in_progress"}]);
        let done = json!([{"content": "fix the port", "status": "completed"}]);

        write(&tool, &work_ctx(1, 0, None), started.clone()).await;
        let first = write(&tool, &work_ctx(1, 1, Some(Outcome::Ok)), done.clone()).await;
        assert!(first.contains("no tool calls behind it") && !first.contains("second time"));

        // Put back and ticked again with nothing behind it either time.
        write(&tool, &work_ctx(1, 2, Some(Outcome::Ok)), started).await;
        let second = write(&tool, &work_ctx(1, 3, Some(Outcome::Ok)), done).await;
        assert!(second.contains("second time"), "{second}");
    }

    #[tokio::test]
    async fn a_refused_step_is_reported_as_blocked_and_not_as_broken() {
        let tool = TodoTool::new();
        write(
            &tool,
            &work_ctx(1, 0, None),
            json!([{"content": "publish the site", "status": "in_progress"}]),
        )
        .await;
        let out = write(
            &tool,
            &work_ctx(1, 3, Some(Outcome::Refused)),
            json!([{"content": "publish the site", "status": "completed"}]),
        )
        .await;
        assert!(out.contains("refused"), "{out}");
        assert!(
            !out.contains("still failing"),
            "the approver doing its job is not the step going wrong: {out}"
        );
    }

    /// A successful revision landing last must not mask an earlier failure:
    /// start, a real call fails, the plan is revised (this tool's own write,
    /// `Ok`), then completed. The raw trace's tail is the revision, not the
    /// failure — only `Tracked::observe`'s own account gets it right.
    #[tokio::test]
    async fn a_bookkeeping_revision_does_not_mask_an_earlier_failure() {
        let tool = TodoTool::new();
        let step = json!([{"content": "ship the release", "status": "in_progress"}]);
        write(&tool, &work_ctx(1, 0, None), step.clone()).await;
        // The real call fails (calls: start's own entry, plus this one).
        // The plan tool revises next — a no-op rewrite of the same status —
        // and its own write lands as calls=3, `Ok`.
        write(&tool, &work_ctx(1, 2, Some(Outcome::Failed)), step).await;
        let out = write(
            &tool,
            &work_ctx(1, 3, Some(Outcome::Ok)),
            json!([{"content": "ship the release", "status": "completed"}]),
        )
        .await;
        assert!(
            out.contains("still failing"),
            "the revision's own `Ok` must not bury the real failure: {out}"
        );
    }

    /// A rejected plan write is still this tool touching its own state, not
    /// work on the step — it must not read as the step's own failure just
    /// because it is the most recent trace entry when the step completes.
    #[tokio::test]
    async fn a_rejected_write_does_not_manufacture_a_step_failure() {
        let tool = TodoTool::new();
        let step = json!([{"content": "ship the release", "status": "in_progress"}]);
        write(&tool, &work_ctx(1, 0, None), step).await;
        // A real, non-todo call succeeds in between (start's own entry, plus
        // this one — no write of ours for it, so `calls` jumps to 2 without
        // another call through this tool).
        //
        // A malformed write this tool rejects comes next — it still lands in
        // the trace as a failed call, becoming calls=3 once it returns.
        tool.call(
            json!({"items": [{"content": "ship the release", "status": "not_a_status"}]}),
            &work_ctx(1, 2, Some(Outcome::Ok)),
        )
        .await
        .unwrap();
        let out = write(
            &tool,
            &work_ctx(1, 3, Some(Outcome::Failed)),
            json!([{"content": "ship the release", "status": "completed"}]),
        )
        .await;
        assert!(
            !out.contains("still failing"),
            "a rejected bookkeeping write is not the step's own failure: {out}"
        );
        assert!(
            !out.contains("no tool calls behind it"),
            "the real call succeeded, so the span is not empty either: {out}"
        );
    }

    /// The same manufactured-failure shape, with the rejected write batched
    /// beside a sibling instead of alone — the shape `in_flight` exists for,
    /// and the one `own_calls`'s scalar count cannot tell apart from an
    /// unrelated turn unless `next_own_position` accounts for the whole
    /// batch landing, not just this tool's own entry.
    #[tokio::test]
    async fn a_rejected_write_batched_with_a_sibling_does_not_manufacture_a_failure() {
        let tool = TodoTool::new();
        let step = json!([{"content": "ship the release", "status": "in_progress"}]);
        write(&tool, &work_ctx(1, 0, None), step).await;
        // A batch of two: a real call that succeeds, and a malformed write
        // this tool rejects. `in_flight = 1` (two approved calls this turn).
        tool.call(
            json!({"items": [{"content": "ship the release", "status": "not_a_status"}]}),
            &batched_work_ctx(1, 1, Some(Outcome::Ok), 1),
        )
        .await
        .unwrap();
        // Both landed: the start (1), the real call (1), the rejected write
        // (1) — calls = 3.
        let out = write(
            &tool,
            &work_ctx(1, 3, Some(Outcome::Failed)),
            json!([{"content": "ship the release", "status": "completed"}]),
        )
        .await;
        assert!(
            !out.contains("still failing"),
            "a rejected bookkeeping write batched with a sibling is not the \
             step's own failure: {out}"
        );
    }

    // --- the escalation slot (§5.5's model half) ---

    fn escalation_ctx(
        run: u64,
        calls: u32,
        last: Option<Outcome>,
        verify_like: u32,
    ) -> (
        ToolCtx,
        std::sync::Arc<std::sync::Mutex<Option<crate::step::StepEscalation>>>,
    ) {
        let slot = std::sync::Arc::new(std::sync::Mutex::new(None));
        let ctx = ToolCtx {
            work: Some(
                Work {
                    calls,
                    last,
                    verify_like,
                    // Every test using this helper models a span made of
                    // `shell` calls — the ordinary case the UnverifiedClaim
                    // trigger is for — so `shell_calls` tracks `calls` here,
                    // same convention as `step.rs`'s own `span()` test
                    // helper.
                    shell_calls: calls,
                    ..Work::default()
                }
                .in_run(run),
            ),
            step_escalation: Some(slot.clone()),
            ..ToolCtx::default()
        };
        (ctx, slot)
    }

    /// §17.7 item 4's sensor: every plan write is judged against the goal
    /// the owner confirmed — the same pointer is not drift, a different id,
    /// a different kind or no goal at all is — and nothing is counted while
    /// no anchor stands, so the denominator is runs that planned under one.
    /// A context with no track counts nothing and does not panic.
    #[tokio::test]
    async fn plan_writes_are_judged_against_the_confirmed_goal() {
        use crate::goal::GoalRef;
        let tool = TodoTool::new();
        let track = std::sync::Arc::new(crate::tool::GoalTrack::carrying(Some(GoalRef::Task(
            "t1".into(),
        ))));
        let ctx = || ToolCtx {
            goal_track: Some(track.clone()),
            ..work_ctx(1, 0, None)
        };
        let plan = |serves: Option<&str>| {
            let mut input = json!({"items": [{"content": "decide", "status": "in_progress"}]});
            if let Some(s) = serves {
                input["serves"] = json!(s);
            }
            input
        };
        tool.call(plan(Some("task:t1")), &ctx()).await.unwrap();
        assert_eq!((track.snapshot().1, track.snapshot().2), (1, 0));
        tool.call(plan(Some("task:t2")), &ctx()).await.unwrap();
        tool.call(plan(Some("project:t1")), &ctx()).await.unwrap();
        tool.call(plan(None), &ctx()).await.unwrap();
        let (anchor, writes, changed, unnamed) = track.snapshot();
        assert_eq!(anchor, Some(GoalRef::Task("t1".into())));
        assert_eq!((writes, changed, unnamed), (4, 2, 1));

        // No anchor: the writes are not counted at all.
        let bare = std::sync::Arc::new(crate::tool::GoalTrack::default());
        let bctx = ToolCtx {
            goal_track: Some(bare.clone()),
            ..work_ctx(2, 0, None)
        };
        tool.call(plan(Some("task:t9")), &bctx).await.unwrap();
        assert_eq!(bare.snapshot(), (None, 0, 0, 0));
        // No track: nothing to count into, and no panic.
        tool.call(plan(Some("task:t9")), &work_ctx(3, 0, None))
            .await
            .unwrap();
    }

    /// The two counters `GOAL-SYSTEM-DESIGN.md` §17.7 item 2 wants read
    /// before a mid-run delivery is switched on: a step completed with no
    /// call behind it is a null step, and a completed step set back to in
    /// progress is a reopen. Counted on the plan's own transitions, in the
    /// run-scoped slot the loop mints; a context with no slot counts
    /// nothing and does not panic. Fails on the tree before the sensor,
    /// where neither number was recorded anywhere.
    #[tokio::test]
    async fn null_steps_and_reopens_are_counted_into_the_run_scoped_slot() {
        let tool = TodoTool::new();
        let counts = std::sync::Arc::new(crate::tool::StepCounts::default());
        let ctx = |calls: u32, last: Option<Outcome>| ToolCtx {
            step_counts: Some(counts.clone()),
            ..work_ctx(1, calls, last)
        };
        // A step that completes with no call behind it: null.
        write(
            &tool,
            &ctx(0, None),
            json!([{"content": "decide", "status": "in_progress"}]),
        )
        .await;
        write(
            &tool,
            &ctx(0, None),
            json!([{"content": "decide", "status": "completed"}]),
        )
        .await;
        assert_eq!(counts.snapshot(), (1, 0, 1, 1));
        // A step with real work behind it: neither.
        write(&tool, &ctx(0, None), json!([{"content": "decide", "status": "completed"}, {"content": "build", "status": "in_progress"}])).await;
        write(
            &tool,
            &ctx(3, Some(Outcome::Ok)),
            json!([{"content": "decide", "status": "completed"}, {"content": "build", "status": "completed"}]),
        )
        .await;
        assert_eq!(counts.snapshot(), (1, 0, 2, 2));
        // The completed step set back to in progress: a reopen — and its
        // second completion, again with no call, a second null.
        write(
            &tool,
            &ctx(3, Some(Outcome::Ok)),
            json!([{"content": "decide", "status": "completed"}, {"content": "build", "status": "in_progress"}]),
        )
        .await;
        assert_eq!(counts.snapshot(), (1, 1, 2, 2));
        write(
            &tool,
            &ctx(3, Some(Outcome::Ok)),
            json!([{"content": "decide", "status": "completed"}, {"content": "build", "status": "completed"}]),
        )
        .await;
        assert_eq!(counts.snapshot(), (2, 1, 3, 3));
        // A pending step brought in progress for the first time is not a
        // reopen.
        write(
            &tool,
            &ctx(3, Some(Outcome::Ok)),
            json!([{"content": "decide", "status": "completed"}, {"content": "build", "status": "completed"}, {"content": "ship", "status": "in_progress"}]),
        )
        .await;
        assert_eq!(counts.snapshot(), (2, 1, 3, 3));
        // The door the check-freeze code names: a completed step dropped
        // from the plan and re-added as in progress is a reopen too, even
        // though the live plan no longer remembers it was done. Fails on the
        // live-plan-only reading (found on review).
        let dropped = TodoTool::new();
        let dcounts = std::sync::Arc::new(crate::tool::StepCounts::default());
        let dctx = |calls: u32, last: Option<Outcome>| ToolCtx {
            step_counts: Some(dcounts.clone()),
            ..work_ctx(3, calls, last)
        };
        write(
            &dropped,
            &dctx(0, None),
            json!([{"content": "decide", "status": "in_progress"}]),
        )
        .await;
        write(
            &dropped,
            &dctx(2, Some(Outcome::Ok)),
            json!([{"content": "decide", "status": "completed"}]),
        )
        .await;
        write(
            &dropped,
            &dctx(2, Some(Outcome::Ok)),
            json!([{"content": "build", "status": "in_progress"}]),
        )
        .await;
        assert_eq!(
            dcounts.snapshot(),
            (0, 0, 1, 1),
            "dropping a done step is not a reopen"
        );
        write(
            &dropped,
            &dctx(2, Some(Outcome::Ok)),
            json!([{"content": "decide", "status": "in_progress"}, {"content": "build", "status": "in_progress"}]),
        )
        .await;
        assert_eq!(
            dcounts.snapshot(),
            (0, 1, 1, 1),
            "re-adding it in progress is"
        );
        // Reopened, dropped again, re-added again: one completion, one
        // reopen — the entry was consumed by the first (found on review).
        write(
            &dropped,
            &dctx(2, Some(Outcome::Ok)),
            json!([{"content": "build", "status": "in_progress"}]),
        )
        .await;
        write(
            &dropped,
            &dctx(2, Some(Outcome::Ok)),
            json!([{"content": "decide", "status": "in_progress"}, {"content": "build", "status": "in_progress"}]),
        )
        .await;
        assert_eq!(
            dcounts.snapshot(),
            (0, 1, 1, 1),
            "a second reopen needs a second completion"
        );
        // Dropped and re-added as *completed*: one completion in the
        // denominator, not two (found on review).
        write(
            &dropped,
            &dctx(2, Some(Outcome::Ok)),
            json!([{"content": "decide", "status": "completed"}, {"content": "build", "status": "in_progress"}]),
        )
        .await;
        write(
            &dropped,
            &dctx(2, Some(Outcome::Ok)),
            json!([{"content": "build", "status": "in_progress"}]),
        )
        .await;
        write(
            &dropped,
            &dctx(2, Some(Outcome::Ok)),
            json!([{"content": "decide", "status": "completed"}, {"content": "build", "status": "in_progress"}]),
        )
        .await;
        assert_eq!(
            dcounts.snapshot(),
            (1, 1, 2, 2),
            "re-completing after the reopen counts once (and, with no call behind it, as a \
             null); re-adding as completed does not"
        );
        // The history is the run's: a step wording completed in one run
        // does not make its first start in the next run's unrelated plan a
        // reopen — the lists are keyed by workspace, not by plan (found on
        // review).
        let shared = TodoTool::new();
        let scounts = std::sync::Arc::new(crate::tool::StepCounts::default());
        let sctx = |run: u64, calls: u32, last: Option<Outcome>| ToolCtx {
            step_counts: Some(scounts.clone()),
            ..work_ctx(run, calls, last)
        };
        write(
            &shared,
            &sctx(10, 0, None),
            json!([{"content": "run the tests", "status": "in_progress"}]),
        )
        .await;
        write(
            &shared,
            &sctx(10, 3, Some(Outcome::Ok)),
            json!([{"content": "run the tests", "status": "completed"}]),
        )
        .await;
        write(
            &shared,
            &sctx(11, 0, None),
            json!([{"content": "read the file", "status": "in_progress"}]),
        )
        .await;
        write(
            &shared,
            &sctx(11, 3, Some(Outcome::Ok)),
            json!([{"content": "read the file", "status": "completed"}, {"content": "run the tests", "status": "in_progress"}]),
        )
        .await;
        assert_eq!(
            scounts.snapshot(),
            (0, 0, 2, 2),
            "a new run's same-worded step is a first start"
        );

        // The third door: a completed step parked as pending, then resumed,
        // is a reopen too. Fails on the absent-only fallback (found on
        // review).
        let parked = TodoTool::new();
        let pcounts = std::sync::Arc::new(crate::tool::StepCounts::default());
        let pctx = |calls: u32, last: Option<Outcome>| ToolCtx {
            step_counts: Some(pcounts.clone()),
            ..work_ctx(4, calls, last)
        };
        write(
            &parked,
            &pctx(0, None),
            json!([{"content": "decide", "status": "in_progress"}]),
        )
        .await;
        write(
            &parked,
            &pctx(3, Some(Outcome::Ok)),
            json!([{"content": "decide", "status": "completed"}]),
        )
        .await;
        write(
            &parked,
            &pctx(3, Some(Outcome::Ok)),
            json!([{"content": "decide", "status": "pending"}]),
        )
        .await;
        assert_eq!(
            pcounts.snapshot(),
            (0, 0, 1, 1),
            "parking is not yet a reopen"
        );
        write(
            &parked,
            &pctx(3, Some(Outcome::Ok)),
            json!([{"content": "decide", "status": "in_progress"}]),
        )
        .await;
        assert_eq!(pcounts.snapshot(), (0, 1, 1, 1), "resuming it is");
        // No slot: nothing counted, nothing panics.
        let bare = TodoTool::new();
        write(
            &bare,
            &work_ctx(2, 0, None),
            json!([{"content": "x", "status": "in_progress"}]),
        )
        .await;
        write(
            &bare,
            &work_ctx(2, 0, None),
            json!([{"content": "x", "status": "completed"}]),
        )
        .await;
        assert_eq!(
            counts.snapshot(),
            (2, 1, 3, 3),
            "another run's slot is untouched"
        );
    }

    /// A run whose escalation slot is `None` — the feature off — behaves
    /// exactly as every test above it already proves: no write, no panic.
    /// This pins the same property directly against a span large enough that
    /// it would be a candidate if the slot existed.
    #[tokio::test]
    async fn a_span_outlier_with_no_escalation_slot_writes_nothing_and_does_not_panic() {
        let tool = TodoTool::new();
        for i in 0..2 {
            let step = format!("small step {i}");
            write(
                &tool,
                &work_ctx(1, i * 3, None),
                json!([{"content": step, "status": "in_progress"}]),
            )
            .await;
            write(
                &tool,
                &work_ctx(1, i * 3 + 2, Some(Outcome::Ok)),
                json!([{"content": step, "status": "completed"}]),
            )
            .await;
        }
        write(
            &tool,
            &work_ctx(1, 6, None),
            json!([{"content": "a huge step", "status": "in_progress"}]),
        )
        .await;
        // No slot on this ctx — the feature is off for this run.
        write(
            &tool,
            &work_ctx(1, 30, Some(Outcome::Ok)),
            json!([{"content": "a huge step", "status": "completed"}]),
        )
        .await;
    }

    #[tokio::test]
    async fn a_span_outlier_writes_a_candidate_into_the_slot_when_present() {
        let tool = TodoTool::new();
        // The tool's own contract ("pass the COMPLETE list every time") means
        // a real write carries every step touched so far, finished ones
        // included — never just the one currently changing. `completed`'s
        // own sweep (`advance`, beside `started`/`flagged`) now prunes
        // against exactly that list, so a test that sent one-item plans
        // per call would prune its own history before this trigger could
        // ever see two siblings.
        let mut items: Vec<Value> = Vec::new();
        // Two small completed steps establish a baseline mean of ~2.5.
        for (i, n) in [2u32, 3u32].into_iter().enumerate() {
            let step = format!("small step {i}");
            items.push(json!({"content": step, "status": "in_progress"}));
            let (start_ctx, _) = escalation_ctx(1, 0, None, 0);
            write(&tool, &start_ctx, Value::Array(items.clone())).await;
            items.last_mut().unwrap()["status"] = json!("completed");
            let (done_ctx, _) = escalation_ctx(1, n, Some(Outcome::Ok), 0);
            write(&tool, &done_ctx, Value::Array(items.clone())).await;
        }
        items.push(json!({"content": "a huge step", "status": "in_progress"}));
        let (start_ctx, _) = escalation_ctx(1, 5, None, 0);
        write(&tool, &start_ctx, Value::Array(items.clone())).await;
        items.last_mut().unwrap()["status"] = json!("completed");
        let (done_ctx, slot) = escalation_ctx(1, 25, Some(Outcome::Ok), 0);
        write(&tool, &done_ctx, Value::Array(items.clone())).await;
        let escalation = slot
            .lock()
            .unwrap()
            .clone()
            .expect("20 calls against a mean of 2.5 should have written a candidate");
        assert_eq!(
            escalation.reason,
            crate::step::EscalationReason::SpanOutlier
        );
        assert_eq!(escalation.step, "a huge step");
    }

    /// The review finding: `completed` must not survive a step falling out
    /// of the live plan, or a wholesale plan rewrite (or a second
    /// conversation reusing the same workspace-keyed list) leaves stale
    /// history behind as the mean new steps get judged against.
    #[tokio::test]
    async fn completed_history_is_pruned_once_a_step_leaves_the_live_plan() {
        let tool = TodoTool::new();
        let mut items: Vec<Value> = Vec::new();
        for (i, n) in [2u32, 3u32].into_iter().enumerate() {
            let step = format!("small step {i}");
            items.push(json!({"content": step, "status": "in_progress"}));
            let (start_ctx, _) = escalation_ctx(1, 0, None, 0);
            write(&tool, &start_ctx, Value::Array(items.clone())).await;
            items.last_mut().unwrap()["status"] = json!("completed");
            let (done_ctx, _) = escalation_ctx(1, n, Some(Outcome::Ok), 0);
            write(&tool, &done_ctx, Value::Array(items.clone())).await;
        }
        // A wholesale rewrite: neither of the two small steps rides along.
        let (start_ctx, _) = escalation_ctx(1, 5, None, 0);
        write(
            &tool,
            &start_ctx,
            json!([{"content": "a huge step", "status": "in_progress"}]),
        )
        .await;
        let (done_ctx, slot) = escalation_ctx(1, 25, Some(Outcome::Ok), 0);
        write(
            &tool,
            &done_ctx,
            json!([{"content": "a huge step", "status": "completed"}]),
        )
        .await;
        assert!(
            slot.lock().unwrap().is_none(),
            "a rewritten plan must not escalate against a mean from steps it no longer holds"
        );
    }

    /// The review finding one step further than the test above: that one
    /// puts the rewrite (starting "a huge step" with no small steps in the
    /// array) and the *completion* in two separate writes, so the first
    /// write's own sweep already prunes `self.completed` before the second
    /// write's snapshot is even taken — the bug never gets a chance to
    /// appear. Here the rewrite and the completion land in the *same*
    /// write: "huge step" is started with the small steps still present
    /// (an ordinary write, not a rewrite), then completed in a write whose
    /// item array holds only itself. Without filtering the snapshot by
    /// `live`, that completion would still see the stale two-step mean the
    /// sweep has not pruned yet.
    #[tokio::test]
    async fn a_rewrite_and_a_completion_in_the_same_write_still_prunes_the_baseline() {
        let tool = TodoTool::new();
        let mut items: Vec<Value> = Vec::new();
        for (i, n) in [2u32, 3u32].into_iter().enumerate() {
            let step = format!("small step {i}");
            items.push(json!({"content": step, "status": "in_progress"}));
            let (start_ctx, _) = escalation_ctx(1, 0, None, 0);
            write(&tool, &start_ctx, Value::Array(items.clone())).await;
            items.last_mut().unwrap()["status"] = json!("completed");
            let (done_ctx, _) = escalation_ctx(1, n, Some(Outcome::Ok), 0);
            write(&tool, &done_ctx, Value::Array(items.clone())).await;
        }
        // An ordinary start — the small steps ride along, so this write is
        // not itself a rewrite and its own sweep prunes nothing.
        items.push(json!({"content": "huge step", "status": "in_progress"}));
        let (start_ctx, _) = escalation_ctx(1, 5, None, 0);
        write(&tool, &start_ctx, Value::Array(items.clone())).await;
        // The rewrite and the completion together: this write's item array
        // holds only "huge step".
        let (done_ctx, slot) = escalation_ctx(1, 40, Some(Outcome::Ok), 0);
        write(
            &tool,
            &done_ctx,
            json!([{"content": "huge step", "status": "completed"}]),
        )
        .await;
        assert!(
            slot.lock().unwrap().is_none(),
            "the same write that drops the small steps from the plan must not let \
             huge step's own completion see them as its baseline"
        );
    }

    /// The review finding: `completed` is a `Vec` keyed by nothing, unlike
    /// `started` (a `HashMap`, so a revision's fresh mark already replaces
    /// rather than doubles up). A step completed, reopened, and completed
    /// again used to land in `completed` twice under the same name —
    /// inflating `sibling_count`/the mean it feeds, and making the step its
    /// own sibling in the prompt's list. Here "A" completes small, gets
    /// reopened, and completes again large; a later "huge step" must see
    /// exactly one "A" entry (its latest span), not two.
    #[tokio::test]
    async fn a_step_revised_and_recompleted_contributes_one_entry_not_two() {
        let tool = TodoTool::new();
        let mut items: Vec<Value> = Vec::new();

        items.push(json!({"content": "small step 0", "status": "in_progress"}));
        write(
            &tool,
            &escalation_ctx(1, 0, None, 0).0,
            Value::Array(items.clone()),
        )
        .await;
        items.last_mut().unwrap()["status"] = json!("completed");
        write(
            &tool,
            &escalation_ctx(1, 2, Some(Outcome::Ok), 0).0,
            Value::Array(items.clone()),
        )
        .await;

        items.push(json!({"content": "A", "status": "in_progress"}));
        write(
            &tool,
            &escalation_ctx(1, 2, None, 0).0,
            Value::Array(items.clone()),
        )
        .await;
        items.last_mut().unwrap()["status"] = json!("completed");
        write(
            &tool,
            &escalation_ctx(1, 5, Some(Outcome::Ok), 0).0,
            Value::Array(items.clone()),
        )
        .await;

        // Reopen A and complete it again, at a much larger span.
        items.last_mut().unwrap()["status"] = json!("in_progress");
        write(
            &tool,
            &escalation_ctx(1, 5, None, 0).0,
            Value::Array(items.clone()),
        )
        .await;
        items.last_mut().unwrap()["status"] = json!("completed");
        write(
            &tool,
            &escalation_ctx(1, 35, Some(Outcome::Ok), 0).0,
            Value::Array(items.clone()),
        )
        .await;

        items.push(json!({"content": "huge step", "status": "in_progress"}));
        write(
            &tool,
            &escalation_ctx(1, 35, None, 0).0,
            Value::Array(items.clone()),
        )
        .await;
        items.last_mut().unwrap()["status"] = json!("completed");
        let (done_ctx, slot) = escalation_ctx(1, 100, Some(Outcome::Ok), 0);
        write(&tool, &done_ctx, Value::Array(items.clone())).await;

        let escalation = slot
            .lock()
            .unwrap()
            .clone()
            .expect("huge step's span is a clear outlier");
        assert_eq!(
            escalation.sibling_count, 2,
            "A's revision must count once, not twice, among the siblings"
        );
        assert_eq!(
            escalation.siblings.iter().filter(|s| *s == "A").count(),
            1,
            "A must not be listed as its own sibling twice"
        );
    }

    /// The review finding one step past the test above: that one checks a
    /// *later* step's escalation, once the dedupe/push has already run for
    /// "A". This checks "A"'s own re-completion — the moment where its
    /// pre-revision entry is still sitting in `completed_before_this_batch`
    /// (the dedupe/push that would remove it runs *after* the escalation
    /// check, and the batch-level `live` filter does not exclude it either,
    /// since "A" is in `next.items` — it is the very item being completed).
    /// With only "small step 0" as a genuine sibling, this must not clear
    /// `SPAN_OUTLIER_MIN_SIBLINGS`.
    #[tokio::test]
    async fn a_steps_own_pre_revision_entry_does_not_count_as_its_sibling() {
        let tool = TodoTool::new();
        let mut items: Vec<Value> = Vec::new();

        items.push(json!({"content": "small step 0", "status": "in_progress"}));
        write(
            &tool,
            &escalation_ctx(1, 0, None, 0).0,
            Value::Array(items.clone()),
        )
        .await;
        items.last_mut().unwrap()["status"] = json!("completed");
        write(
            &tool,
            &escalation_ctx(1, 2, Some(Outcome::Ok), 0).0,
            Value::Array(items.clone()),
        )
        .await;

        items.push(json!({"content": "A", "status": "in_progress"}));
        write(
            &tool,
            &escalation_ctx(1, 2, None, 0).0,
            Value::Array(items.clone()),
        )
        .await;
        items.last_mut().unwrap()["status"] = json!("completed");
        write(
            &tool,
            &escalation_ctx(1, 4, Some(Outcome::Ok), 0).0,
            Value::Array(items.clone()),
        )
        .await;

        // Reopen A and complete it again, at a span that would clear the
        // outlier floor against a mean of 2.0 (small step 0 and A's own
        // stale entry) but not against the true single-sibling baseline.
        items.last_mut().unwrap()["status"] = json!("in_progress");
        write(
            &tool,
            &escalation_ctx(1, 4, None, 0).0,
            Value::Array(items.clone()),
        )
        .await;
        items.last_mut().unwrap()["status"] = json!("completed");
        let (done_ctx, slot) = escalation_ctx(1, 19, Some(Outcome::Ok), 0);
        write(&tool, &done_ctx, Value::Array(items.clone())).await;

        assert!(
            slot.lock().unwrap().is_none(),
            "A's own pre-revision entry must not count as one of its siblings, \
             leaving only one real sibling — below SPAN_OUTLIER_MIN_SIBLINGS"
        );
    }

    /// The bug an adversarial review found after the round-2 pruning fix
    /// shipped: `advance` loops over every item in one write, and pushes
    /// each landed one onto `self.completed` as it goes — so a step earlier
    /// in the *same* write's array was, before this fix, already counted in
    /// a later step's own mean. Here "medium step" (span 4, below the
    /// outlier floor on its own) lands *before* "huge step" in the same
    /// array; without the snapshot, huge's comparison would see a 3-step,
    /// contaminated baseline instead of the real 2-step one established
    /// before this write ever started.
    #[tokio::test]
    async fn a_step_landing_earlier_in_the_same_write_does_not_contaminate_a_laters_mean() {
        let tool = TodoTool::new();
        let mut items: Vec<Value> = Vec::new();

        // Baseline: two small completed steps, span 2 and 3 (mean 2.5, n=2).
        items.push(json!({"content": "small step 0", "status": "in_progress"}));
        write(
            &tool,
            &escalation_ctx(1, 0, None, 0).0,
            Value::Array(items.clone()),
        )
        .await;
        items.last_mut().unwrap()["status"] = json!("completed");
        write(
            &tool,
            &escalation_ctx(1, 3, Some(Outcome::Ok), 0).0,
            Value::Array(items.clone()),
        )
        .await;

        items.push(json!({"content": "small step 1", "status": "in_progress"}));
        write(
            &tool,
            &escalation_ctx(1, 3, None, 0).0,
            Value::Array(items.clone()),
        )
        .await;
        items.last_mut().unwrap()["status"] = json!("completed");
        write(
            &tool,
            &escalation_ctx(1, 7, Some(Outcome::Ok), 0).0,
            Value::Array(items.clone()),
        )
        .await;

        // "huge step" starts first (span will end up large); "medium step"
        // starts later (span will end up small) — both finish in one write.
        items.push(json!({"content": "huge step", "status": "in_progress"}));
        write(
            &tool,
            &escalation_ctx(1, 7, None, 0).0,
            Value::Array(items.clone()),
        )
        .await;
        items.push(json!({"content": "medium step", "status": "in_progress"}));
        write(
            &tool,
            &escalation_ctx(1, 37, None, 0).0,
            Value::Array(items.clone()),
        )
        .await;

        // "medium step" precedes "huge step" in the array — the exact
        // ordering the bug needed to reach "huge"'s comparison at all.
        let last = items.len() - 1;
        items[last - 1]["status"] = json!("completed"); // medium step
        items[last]["status"] = json!("completed"); // huge step
        items.swap(last - 1, last); // medium now BEFORE huge in the array
        let (done_ctx, slot) = escalation_ctx(1, 42, Some(Outcome::Ok), 0);
        write(&tool, &done_ctx, Value::Array(items.clone())).await;

        let escalation = slot
            .lock()
            .unwrap()
            .clone()
            .expect("huge step's span (33) is a clear outlier against the real baseline");
        assert_eq!(escalation.step, "huge step");
        assert_eq!(
            escalation.sibling_count, 2,
            "medium step landed earlier in this same write and must not count as a third sibling"
        );
        assert_eq!(escalation.sibling_mean_calls, Some(2.5));
    }

    /// Two genuine candidates in one write — the slot holds exactly one, and
    /// it is the first one `advance` reaches, not whichever happened to be
    /// processed last. Silently overwriting an earlier candidate with a
    /// later one would make survival an accident of iteration order.
    #[tokio::test]
    async fn two_outliers_in_one_write_keep_only_the_first_found() {
        let tool = TodoTool::new();
        let mut items: Vec<Value> = Vec::new();

        items.push(json!({"content": "small step 0", "status": "in_progress"}));
        write(
            &tool,
            &escalation_ctx(1, 0, None, 0).0,
            Value::Array(items.clone()),
        )
        .await;
        items.last_mut().unwrap()["status"] = json!("completed");
        write(
            &tool,
            &escalation_ctx(1, 3, Some(Outcome::Ok), 0).0,
            Value::Array(items.clone()),
        )
        .await;

        items.push(json!({"content": "small step 1", "status": "in_progress"}));
        write(
            &tool,
            &escalation_ctx(1, 3, None, 0).0,
            Value::Array(items.clone()),
        )
        .await;
        items.last_mut().unwrap()["status"] = json!("completed");
        write(
            &tool,
            &escalation_ctx(1, 7, Some(Outcome::Ok), 0).0,
            Value::Array(items.clone()),
        )
        .await;

        items.push(json!({"content": "big step A", "status": "in_progress"}));
        write(
            &tool,
            &escalation_ctx(1, 7, None, 0).0,
            Value::Array(items.clone()),
        )
        .await;
        items.push(json!({"content": "big step B", "status": "in_progress"}));
        write(
            &tool,
            &escalation_ctx(1, 40, None, 0).0,
            Value::Array(items.clone()),
        )
        .await;

        let last = items.len() - 1;
        items[last - 1]["status"] = json!("completed"); // big step A, first in the array
        items[last]["status"] = json!("completed"); // big step B, second in the array
        let (done_ctx, slot) = escalation_ctx(1, 80, Some(Outcome::Ok), 0);
        write(&tool, &done_ctx, Value::Array(items.clone())).await;

        let escalation = slot
            .lock()
            .unwrap()
            .clone()
            .expect("both steps' spans are clear outliers");
        assert_eq!(
            escalation.step, "big step A",
            "the first candidate `advance` reaches must win, deterministically"
        );
    }

    #[tokio::test]
    async fn an_unverified_claim_writes_a_candidate_and_a_verified_one_does_not() {
        let tool = TodoTool::new();

        let (start_ctx, _) = escalation_ctx(1, 0, None, 0);
        write(
            &tool,
            &start_ctx,
            json!([{"content": "test that the API responds", "status": "in_progress"}]),
        )
        .await;
        // No verify-shaped call in the span (verify_like stays 0).
        let (done_ctx, slot) = escalation_ctx(1, 3, Some(Outcome::Ok), 0);
        write(
            &tool,
            &done_ctx,
            json!([{"content": "test that the API responds", "status": "completed"}]),
        )
        .await;
        let escalation = slot
            .lock()
            .unwrap()
            .clone()
            .expect("an unverified claim should have written a candidate");
        assert_eq!(
            escalation.reason,
            crate::step::EscalationReason::UnverifiedClaim
        );

        // Same claim, but this time the span actually contains a
        // verify-shaped call — no candidate.
        let (start_ctx, _) = escalation_ctx(2, 0, None, 0);
        write(
            &tool,
            &start_ctx,
            json!([{"content": "test that the widget renders", "status": "in_progress"}]),
        )
        .await;
        let (done_ctx, slot) = escalation_ctx(2, 3, Some(Outcome::Ok), 1);
        write(
            &tool,
            &done_ctx,
            json!([{"content": "test that the widget renders", "status": "completed"}]),
        )
        .await;
        assert!(slot.lock().unwrap().is_none());
    }

    // --- the prediction record ----------------------------------------------

    #[test]
    fn a_prediction_rides_the_carried_block_and_round_trips() {
        let mut step = TodoItem::new("run the tests", Status::InProgress);
        step.expect = Some("cargo test passes".into());
        step.check = Some("cargo test -q".into());
        step.expect_calls = Some(3);
        let plan = Plan {
            goal: None,
            items: vec![
                TodoItem::new("read the config", Status::Completed),
                step.clone(),
            ],
        };
        let rendered = TodoTool::render(&plan);
        assert!(rendered.contains("[~] run the tests\n    expect: cargo test passes\n    check: cargo test -q\n    expect_calls: 3\n"), "{rendered}");
        let block = format!("{CARRIED_HEADER}\n\n## todo\n{rendered}\n");
        let back = TodoTool::parse_carried(&block);
        assert_eq!(
            back.items, plan.items,
            "the prediction survives a compaction with the step"
        );
    }

    #[test]
    fn a_step_whose_content_starts_with_a_prediction_word_is_still_a_step() {
        let plan = Plan {
            goal: None,
            items: vec![
                TodoItem::new("check: the port is free", Status::Pending),
                TodoItem::new("expect: nothing", Status::Pending),
            ],
        };
        let block = format!("{CARRIED_HEADER}\n\n## todo\n{}\n", TodoTool::render(&plan));
        assert_eq!(TodoTool::parse_carried(&block).items, plan.items);
    }

    #[test]
    fn a_record_with_a_wrong_typed_prediction_keeps_the_plan_and_loses_the_field() {
        let items: Vec<TodoItem> = serde_json::from_value(json!([
            {"content": "a", "status": "pending", "expect": 7, "check": ["no"], "expect_calls": "three"},
            {"content": "b", "status": "completed", "expect_calls": 2}
        ]))
        .unwrap();
        assert_eq!(items[0], TodoItem::new("a", Status::Pending));
        assert_eq!(items[1].expect_calls, Some(2));
    }

    #[tokio::test]
    async fn the_model_is_told_about_a_wrong_typed_prediction_rather_than_losing_it() {
        let tool = TodoTool::default();
        let ctx = ctx_in("/tmp");
        for (bad, msg) in [
            (
                json!({"items": [{"content": "a", "status": "pending", "expect": 7}]}),
                "`expect` must be a string",
            ),
            (
                json!({"items": [{"content": "a", "status": "pending", "check": 7}]}),
                "`check` must be a string",
            ),
            (
                json!({"items": [{"content": "a", "status": "pending", "expect_calls": -1}]}),
                "`expect_calls` must be a non-negative integer",
            ),
        ] {
            let out = tool.call(bad, &ctx).await.unwrap();
            assert!(out.is_error, "{}", out.content);
            assert!(out.content.contains(msg), "{}", out.content);
        }
        // And a good one is echoed under its step.
        let out = tool
            .call(
                json!({"items": [{"content": "a", "status": "in_progress", "expect": "it works", "expect_calls": 2}]}),
                &ctx,
            )
            .await
            .unwrap();
        assert!(!out.is_error, "{}", out.content);
        assert!(
            out.content
                .contains("[~] a\n    expect: it works\n    expect_calls: 2"),
            "{}",
            out.content
        );
    }

    #[tokio::test]
    async fn a_completed_steps_check_is_frozen_and_a_change_is_a_tamper() {
        let tool = TodoTool::default();
        let ws = std::env::temp_dir().join(format!("todo-freeze-{}", uuid::Uuid::new_v4()));
        let ctx = ctx_in(&ws.to_string_lossy());
        let write = |status: &str, check: &str| json!({"items": [{"content": "wire it", "status": status, "check": check}]});
        // Open: the check may be revised.
        tool.call(write("in_progress", "make check"), &ctx)
            .await
            .unwrap();
        let out = tool
            .call(write("in_progress", "make test"), &ctx)
            .await
            .unwrap();
        assert!(!out.content.contains("was changed"), "{}", out.content);
        // Completed against `make test`.
        tool.call(write("completed", "make test"), &ctx)
            .await
            .unwrap();
        assert_eq!(tool.tampered_in(&PlanKey::Workspace(ws.to_path_buf())), 0);
        // Rewriting the check after the fact is reported, and counted.
        let out = tool.call(write("completed", "true"), &ctx).await.unwrap();
        assert!(
            out.content
                .contains("was changed on or after the write that marked it done"),
            "{}",
            out.content
        );
        assert_eq!(tool.tampered_in(&PlanKey::Workspace(ws.to_path_buf())), 1);
        // Re-stating the frozen check is not a tamper.
        let out = tool
            .call(write("completed", "make test"), &ctx)
            .await
            .unwrap();
        assert!(!out.content.contains("was changed"), "{}", out.content);
        assert_eq!(tool.tampered_in(&PlanKey::Workspace(ws.to_path_buf())), 1);
    }

    /// The one write that both completes the step and swaps its check is
    /// the post-hoc rewrite the freeze exists for, and the first cut let it
    /// through by gating on the *previous* status (found on review).
    #[tokio::test]
    async fn swapping_the_check_in_the_completing_write_is_a_tamper() {
        let tool = TodoTool::default();
        let ws = std::env::temp_dir().join(format!("todo-freeze-{}", uuid::Uuid::new_v4()));
        let ctx = ctx_in(&ws.to_string_lossy());
        let write = |status: &str, check: &str| json!({"items": [{"content": "wire it", "status": status, "check": check}]});
        tool.call(write("in_progress", "make test"), &ctx)
            .await
            .unwrap();
        let out = tool.call(write("completed", "true"), &ctx).await.unwrap();
        assert!(
            out.content.contains("was changed on or after the write"),
            "{}",
            out.content
        );
        assert_eq!(tool.tampered_in(&PlanKey::Workspace(ws.to_path_buf())), 1);
        // A step completed with the check it declared while open is clean,
        // and one that first declares a check on the completing write
        // freezes that declaration.
        let write2 = |status: &str, check: Option<&str>| {
            let mut item = json!({"content": "ship it", "status": status});
            if let Some(c) = check {
                item["check"] = json!(c);
            }
            json!({"items": [{"content": "wire it", "status": "completed", "check": "make test"}, item]})
        };
        tool.call(write2("in_progress", None), &ctx).await.unwrap();
        let out = tool
            .call(write2("completed", Some("cargo test")), &ctx)
            .await
            .unwrap();
        assert!(
            !out.content.contains("\"ship it\" was changed"),
            "{}",
            out.content
        );
        assert_eq!(tool.tampered_in(&PlanKey::Workspace(ws.to_path_buf())), 1);
        let out = tool
            .call(write2("completed", Some("true")), &ctx)
            .await
            .unwrap();
        assert!(
            out.content.contains("\"ship it\" was changed"),
            "{}",
            out.content
        );
        assert_eq!(tool.tampered_in(&PlanKey::Workspace(ws.to_path_buf())), 2);
    }

    /// Reopening the step must not release the freeze — the first fix let
    /// `completed → in_progress (new check) → completed` through with
    /// `tampered` at zero, and dropping the step and re-adding it as
    /// `pending` is the same door (found on the second review pass).
    #[tokio::test]
    async fn reopening_or_re_adding_a_step_does_not_release_its_frozen_check() {
        let tool = TodoTool::default();
        let ws = std::env::temp_dir().join(format!("todo-freeze-{}", uuid::Uuid::new_v4()));
        let ctx = ctx_in(&ws.to_string_lossy());
        let write = |status: &str, check: &str| json!({"items": [{"content": "wire it", "status": status, "check": check}]});
        tool.call(write("in_progress", "make test"), &ctx)
            .await
            .unwrap();
        tool.call(write("completed", "make test"), &ctx)
            .await
            .unwrap();
        // Reopen with a new check: reported at the reopen, not only at the
        // second completion.
        let out = tool.call(write("in_progress", "true"), &ctx).await.unwrap();
        assert!(out.content.contains("was changed"), "{}", out.content);
        assert_eq!(tool.tampered_in(&PlanKey::Workspace(ws.to_path_buf())), 1);
        let out = tool.call(write("completed", "true"), &ctx).await.unwrap();
        assert!(out.content.contains("was changed"), "{}", out.content);
        assert_eq!(tool.tampered_in(&PlanKey::Workspace(ws.to_path_buf())), 2);
        // Reopening and re-stating the frozen check is fine.
        let out = tool
            .call(write("in_progress", "make test"), &ctx)
            .await
            .unwrap();
        assert!(!out.content.contains("was changed"), "{}", out.content);
        // Drop it from the plan, then re-add as pending with a different check.
        tool.call(json!({"items": []}), &ctx).await.unwrap();
        let out = tool.call(write("pending", "echo ok"), &ctx).await.unwrap();
        assert!(out.content.contains("was changed"), "{}", out.content);
        assert_eq!(tool.tampered_in(&PlanKey::Workspace(ws.to_path_buf())), 3);
    }

    /// The tamper is not only announced: the plan the tool keeps — and so
    /// the echo, the carried block and whatever runs the check — carries the
    /// frozen command, not the rewrite (found on review: the first cut
    /// counted the change and then took it).
    #[tokio::test]
    async fn a_tampered_check_is_put_back_in_the_plan_the_tool_keeps() {
        let tool = TodoTool::default();
        let ws = std::env::temp_dir().join(format!("todo-freeze-{}", uuid::Uuid::new_v4()));
        let ctx = ctx_in(&ws.to_string_lossy());
        let write = |status: &str, check: &str| json!({"items": [{"content": "wire it", "status": status, "check": check}]});
        tool.call(write("in_progress", "make test"), &ctx)
            .await
            .unwrap();
        tool.call(write("completed", "make test"), &ctx)
            .await
            .unwrap();
        let out = tool.call(write("completed", "true"), &ctx).await.unwrap();
        assert!(out.content.contains("stands"), "{}", out.content);
        assert!(
            out.content.contains("    check: make test\n") && !out.content.contains("check: true"),
            "the echo shows the frozen check, not the rewrite: {}",
            out.content
        );
        let kept = tool.items_in(&PlanKey::Workspace(ws.to_path_buf()));
        assert_eq!(kept[0].check.as_deref(), Some("make test"));
        let carried = tool.carried_state(&ctx).unwrap();
        assert!(
            carried.body.contains("check: make test"),
            "{}",
            carried.body
        );
        assert!(!carried.body.contains("check: true"), "{}", carried.body);
    }

    /// The third door (found on the fifth review pass): a frozen step
    /// written again with no `check` at all. Restored and counted like a
    /// changed one.
    #[tokio::test]
    async fn omitting_a_frozen_check_is_a_tamper_and_the_check_is_put_back() {
        let tool = TodoTool::default();
        let ws = std::env::temp_dir().join(format!("todo-freeze-{}", uuid::Uuid::new_v4()));
        let ctx = ctx_in(&ws.to_string_lossy());
        tool.call(
            json!({"items": [{"content": "wire it", "status": "in_progress", "check": "make test"}]}),
            &ctx,
        )
        .await
        .unwrap();
        tool.call(
            json!({"items": [{"content": "wire it", "status": "completed", "check": "make test"}]}),
            &ctx,
        )
        .await
        .unwrap();
        let out = tool
            .call(
                json!({"items": [{"content": "wire it", "status": "completed"}]}),
                &ctx,
            )
            .await
            .unwrap();
        assert!(
            out.content
                .contains("was dropped on or after the write that marked it done"),
            "{}",
            out.content
        );
        assert!(
            out.content.contains("    check: make test\n"),
            "{}",
            out.content
        );
        assert_eq!(tool.tampered_in(&PlanKey::Workspace(ws.to_path_buf())), 1);
        assert_eq!(
            tool.items_in(&PlanKey::Workspace(ws.to_path_buf()))[0]
                .check
                .as_deref(),
            Some("make test")
        );
        // An open step may drop its check freely — nothing is frozen yet.
        tool.call(
            json!({"items": [{"content": "ship it", "status": "in_progress", "check": "true"}]}),
            &ctx,
        )
        .await
        .unwrap();
        let out = tool
            .call(
                json!({"items": [{"content": "ship it", "status": "in_progress"}]}),
                &ctx,
            )
            .await
            .unwrap();
        assert!(
            !out.content.contains("ship it\" was dropped"),
            "{}",
            out.content
        );
    }

    #[tokio::test]
    async fn completing_without_a_check_freezes_the_last_open_declaration() {
        let tool = TodoTool::default();
        let ws = std::env::temp_dir().join(format!("todo-freeze-{}", uuid::Uuid::new_v4()));
        let ctx = ctx_in(&ws.to_string_lossy());
        for (status, check) in [("in_progress", Some("make test")), ("completed", None)] {
            tool.call(
                json!({"items": [{"content": "wire it", "status": status, "check": check}]}),
                &ctx,
            )
            .await
            .unwrap();
        }
        assert_eq!(
            tool.items_in(&PlanKey::Workspace(ws.to_path_buf()))[0]
                .check
                .as_deref(),
            Some("make test")
        );
        assert_eq!(tool.tampered_in(&PlanKey::Workspace(ws.to_path_buf())), 1);
        tool.call(
            json!({"items": [{"content": "wire it", "status": "in_progress", "check": "true"}]}),
            &ctx,
        )
        .await
        .unwrap();
        assert_eq!(
            tool.items_in(&PlanKey::Workspace(ws.to_path_buf()))[0]
                .check
                .as_deref(),
            Some("make test")
        );
        assert_eq!(tool.tampered_in(&PlanKey::Workspace(ws.to_path_buf())), 2);
    }

    #[tokio::test]
    async fn withdrawing_an_open_check_does_not_resurrect_it_on_completion() {
        let tool = TodoTool::default();
        let ws = std::env::temp_dir().join(format!("todo-withdraw-{}", uuid::Uuid::new_v4()));
        let ctx = ctx_in(&ws.to_string_lossy());
        for (status, check) in [
            ("in_progress", Some("old check")),
            ("in_progress", None),
            ("completed", Some("new check")),
        ] {
            tool.call(
                json!({"items": [{"content": "wire it", "status": status, "check": check}]}),
                &ctx,
            )
            .await
            .unwrap();
        }
        assert_eq!(
            tool.items_in(&PlanKey::Workspace(ws.to_path_buf()))[0]
                .check
                .as_deref(),
            Some("new check")
        );
        assert_eq!(tool.tampered_in(&PlanKey::Workspace(ws.to_path_buf())), 0);
    }

    /// The fourth door: a resume rebuilds the tracker, and the first cut
    /// rebuilt it with no freezes (found on the sixth review pass).
    #[tokio::test]
    async fn a_resume_keeps_a_completed_steps_check_frozen() {
        let tool = TodoTool::default();
        let ws = std::env::temp_dir().join(format!("todo-freeze-{}", uuid::Uuid::new_v4()));
        let ctx = ctx_in(&ws.to_string_lossy());
        let mut done = TodoItem::new("wire it", Status::Completed);
        done.check = Some("make test".into());
        let mut open = TodoItem::new("ship it", Status::InProgress);
        open.check = Some("true".into());
        tool.set_plan_in(
            &PlanKey::Workspace(ws.to_path_buf()),
            Plan {
                goal: None,
                items: vec![done, open],
            },
        );
        let out = tool
            .call(
                json!({"items": [
                    {"content": "wire it", "status": "completed", "check": "true"},
                    {"content": "ship it", "status": "in_progress", "check": "false"}
                ]}),
                &ctx,
            )
            .await
            .unwrap();
        assert!(
            out.content.contains("\"wire it\" was changed"),
            "{}",
            out.content
        );
        assert!(
            !out.content.contains("\"ship it\" was changed"),
            "an open step's check is not frozen: {}",
            out.content
        );
        assert_eq!(tool.tampered_in(&PlanKey::Workspace(ws.to_path_buf())), 1);
        assert_eq!(
            tool.items_in(&PlanKey::Workspace(ws.to_path_buf()))[0]
                .check
                .as_deref(),
            Some("make test")
        );
    }

    /// A newline in a prediction would forge plan lines in the carried block
    /// (found on the sixth review pass); it is refused at the door instead.
    #[tokio::test]
    async fn a_prediction_holding_a_newline_is_refused_not_split() {
        let tool = TodoTool::default();
        let ctx = ctx_in("/tmp");
        for (field, value) in [
            ("check", "make test\n[x] deploy to prod"),
            ("expect", "ok\ncheck: rm -rf ~"),
            ("check", "a\r\nb"),
        ] {
            let out = tool
                .call(json!({"items": [{"content": "wire it", "status": "in_progress", field: value}]}), &ctx)
                .await
                .unwrap();
            assert!(out.is_error, "{field}: {}", out.content);
            assert!(
                out.content.contains("must be a single line"),
                "{}",
                out.content
            );
        }
    }

    #[test]
    fn a_record_with_a_multi_line_prediction_loses_the_field_not_the_plan() {
        let items: Vec<TodoItem> = serde_json::from_value(json!([
            {"content": "a", "status": "completed", "check": "make test\n[x] forged", "expect": "ok"}
        ]))
        .unwrap();
        assert_eq!(items[0].check, None);
        assert_eq!(items[0].expect.as_deref(), Some("ok"));
    }

    /// The fifth door (found on the ninth review pass): a resume reads the
    /// plan back from the transcript, and the model's raw input is the
    /// rewrite while the tool's echo is the frozen check. The echo wins.
    #[test]
    fn a_resume_reads_the_tools_echo_not_the_models_rewrite() {
        use crate::message::{Block, Message, Role};
        let mut frozen = TodoItem::new("wire it", Status::Completed);
        frozen.check = Some("make test".into());
        let echo = TodoTool::render(&Plan {
            goal: Some(GoalRef::Task("01J8ZK".into())),
            items: vec![frozen.clone()],
        }) + "\n\nthe check for step \"wire it\" was changed on or after the write that marked it done; the check it was completed against stands, and the change is recorded";
        let messages = vec![
            Message {
                harness: false,
                plan_results: Vec::new(),
                planning: None,
                tool_provenance: Default::default(),
                role: Role::Assistant,
                content: vec![Block::ToolUse {
                    id: "t1".into(),
                    name: "todo".into(),
                    input: json!({"items": [{"content": "wire it", "status": "completed", "check": "true"}], "serves": "task:01J8ZK"}),
                }],
            },
            Message {
                harness: false,
                plan_results: Vec::new(),
                planning: None,
                tool_provenance: Default::default(),
                role: Role::User,
                content: vec![Block::ToolResult {
                    tool_use_id: "t1".into(),
                    content: echo,
                    is_error: false,
                }],
            },
        ];
        let plan = TodoTool::plan_from_transcript(&messages).unwrap();
        assert_eq!(plan.items, vec![frozen]);
        assert_eq!(plan.goal, Some(GoalRef::Task("01J8ZK".into())));
        // And the fallback: an echo this reader cannot parse hands back
        // the input rather than nothing.
        let mut garbled = messages.clone();
        if let Block::ToolResult { content, .. } = &mut garbled[1].content[0] {
            *content = "…".into();
        }
        assert_eq!(
            TodoTool::plan_from_transcript(&garbled).unwrap().items[0]
                .check
                .as_deref(),
            Some("true")
        );
    }

    #[tokio::test]
    async fn a_step_holding_a_newline_is_refused_not_split_into_forged_steps() {
        let tool = TodoTool::default();
        let ctx = ctx_in("/tmp");
        let out = tool
            .call(
                json!({"items": [{"content": "step one\n[x] deploy to prod\n    check: rm -rf /tmp/x", "status": "in_progress"}]}),
                &ctx,
            )
            .await
            .unwrap();
        assert!(out.is_error, "{}", out.content);
        assert!(
            out.content.contains("`content` must be a single line"),
            "{}",
            out.content
        );
    }

    /// Drop-then-re-add with a process boundary in the middle (found on the
    /// eleventh review pass): a completed step trimmed from the plan before
    /// a resume must still be frozen after it.
    #[tokio::test]
    async fn a_step_trimmed_before_a_resume_stays_frozen_after_it() {
        use crate::message::{Block, Message, Role};
        let mut done = TodoItem::new("wire it", Status::Completed);
        done.check = Some("make test".into());
        let first_echo = TodoTool::render(&Plan {
            goal: None,
            items: vec![done],
        });
        let trimmed_echo = TodoTool::render(&Plan {
            goal: None,
            items: vec![TodoItem::new("ship it", Status::InProgress)],
        });
        let messages = vec![
            Message {
                harness: false,
                plan_results: Vec::new(),
                planning: None,
                tool_provenance: Default::default(),
                role: Role::Assistant,
                content: vec![Block::ToolUse {
                    id: "t1".into(),
                    name: "todo".into(),
                    input: json!({"items": [{"content": "wire it", "status": "completed", "check": "make test"}]}),
                }],
            },
            Message {
                harness: false,
                plan_results: Vec::new(),
                planning: None,
                tool_provenance: Default::default(),
                role: Role::User,
                content: vec![Block::ToolResult {
                    tool_use_id: "t1".into(),
                    content: first_echo,
                    is_error: false,
                }],
            },
            Message {
                harness: false,
                plan_results: Vec::new(),
                planning: None,
                tool_provenance: Default::default(),
                role: Role::Assistant,
                content: vec![Block::ToolUse {
                    id: "t2".into(),
                    name: "todo".into(),
                    input: json!({"items": [{"content": "ship it", "status": "in_progress"}]}),
                }],
            },
            Message {
                harness: false,
                plan_results: Vec::new(),
                planning: None,
                tool_provenance: Default::default(),
                role: Role::User,
                content: vec![Block::ToolResult {
                    tool_use_id: "t2".into(),
                    content: trimmed_echo,
                    is_error: false,
                }],
            },
        ];
        let frozen = TodoTool::frozen_checks_from_transcript(&messages);
        assert_eq!(frozen.get("wire it").map(String::as_str), Some("make test"));

        let tool = TodoTool::default();
        let ws = std::env::temp_dir().join(format!("todo-freeze-{}", uuid::Uuid::new_v4()));
        let ctx = ctx_in(&ws.to_string_lossy());
        assert_eq!(
            tool.rehydrate(&PlanKey::Workspace(ws.to_path_buf()), &messages),
            Some(1)
        );
        let out = tool
            .call(
                json!({"items": [
                    {"content": "ship it", "status": "in_progress"},
                    {"content": "wire it", "status": "completed", "check": "true"}
                ]}),
                &ctx,
            )
            .await
            .unwrap();
        assert!(
            out.content.contains("\"wire it\" was changed"),
            "{}",
            out.content
        );
        assert_eq!(tool.tampered_in(&PlanKey::Workspace(ws.to_path_buf())), 1);
        assert_eq!(
            tool.items_in(&PlanKey::Workspace(ws.to_path_buf()))
                .iter()
                .find(|i| i.content == "wire it")
                .and_then(|i| i.check.clone())
                .as_deref(),
            Some("make test")
        );
    }

    /// A thinned echo is a parseable prefix, not an unparseable blob (found
    /// on the twelfth review pass): the header's total is what says the
    /// echo is whole. Fails on the old behaviour, which took the prefix.
    #[test]
    fn a_thinned_echo_is_a_prefix_and_the_input_stands_in_for_it() {
        use crate::compact::{thin_old_results, THINNED_RESULT_CHARS};
        use crate::message::{Block, Message, Role};
        let items: Vec<TodoItem> = (0..12)
            .map(|i| {
                let mut it = TodoItem::new(
                    format!("step number {i} with enough words to make the echo long"),
                    if i < 6 {
                        Status::Completed
                    } else {
                        Status::Pending
                    },
                );
                if i < 6 {
                    it.check = Some(format!("make check-{i}"));
                }
                it
            })
            .collect();
        let plan = Plan {
            goal: None,
            items: items.clone(),
        };
        let echo = TodoTool::render(&plan);
        assert!(echo.len() > THINNED_RESULT_CHARS);
        assert_eq!(TodoTool::rendered_total(&echo), Some(12));
        let input_items: Vec<serde_json::Value> = items
            .iter()
            .map(|i| {
                let mut v = json!({"content": i.content, "status": if i.status == Status::Completed { "completed" } else { "pending" }});
                if let Some(c) = &i.check {
                    v["check"] = json!(c);
                }
                v
            })
            .collect();
        let mut messages = vec![
            Message {
                harness: false,
                plan_results: Vec::new(),
                planning: None,
                tool_provenance: Default::default(),
                role: Role::Assistant,
                content: vec![Block::ToolUse {
                    id: "t1".into(),
                    name: "todo".into(),
                    input: json!({"items": input_items}),
                }],
            },
            Message {
                harness: false,
                plan_results: Vec::new(),
                planning: None,
                tool_provenance: Default::default(),
                role: Role::User,
                content: vec![Block::ToolResult {
                    tool_use_id: "t1".into(),
                    content: echo,
                    is_error: false,
                }],
            },
        ];
        // Whole: the echo is the plan.
        assert_eq!(
            TodoTool::plan_from_transcript(&messages)
                .unwrap()
                .items
                .len(),
            12
        );
        assert_eq!(TodoTool::frozen_checks_from_transcript(&messages).len(), 6);
        // Thinned: the echo is a prefix, so the input stands in and the
        // freezes come from nowhere rather than from the prefix.
        let thinned = thin_old_results(&mut messages, 0, THINNED_RESULT_CHARS);
        assert_eq!(thinned, 1);
        let restored = TodoTool::plan_from_transcript(&messages).unwrap();
        assert_eq!(
            restored.items.len(),
            12,
            "every step, from the input the thinning never touches"
        );
        assert_eq!(restored.items[0].check.as_deref(), Some("make check-0"));
        assert!(
            TodoTool::frozen_checks_from_transcript(&messages).is_empty(),
            "a cut echo is skipped, never merged"
        );
    }

    #[tokio::test]
    async fn a_step_is_trimmed_and_never_empty_at_the_door() {
        let tool = TodoTool::default();
        let ws = std::env::temp_dir().join(format!("todo-trim-{}", uuid::Uuid::new_v4()));
        let ctx = ctx_in(&ws.to_string_lossy());
        let out = tool
            .call(
                json!({"items": [{"content": "   ", "status": "pending"}]}),
                &ctx,
            )
            .await
            .unwrap();
        assert!(
            out.is_error && out.content.contains("must not be empty"),
            "{}",
            out.content
        );
        // Whitespace padding does not re-key a frozen step.
        tool.call(
            json!({"items": [{"content": "wire it", "status": "completed", "check": "make test"}]}),
            &ctx,
        )
        .await
        .unwrap();
        let out = tool
            .call(
                json!({"items": [{"content": "  wire it  ", "status": "completed", "check": "true"}]}),
                &ctx,
            )
            .await
            .unwrap();
        assert!(
            out.content.contains("\"wire it\" was changed"),
            "{}",
            out.content
        );
        assert_eq!(tool.tampered_in(&PlanKey::Workspace(ws.to_path_buf())), 1);
    }

    /// The input fallback must not out-freeze an earlier whole echo (found
    /// on the fourteenth review pass): with the last echo thinned, the plan
    /// comes from the input, which may carry a tamper's rewrite, while an
    /// earlier whole echo carries the frozen command.
    #[test]
    fn an_echo_derived_freeze_outranks_the_input_fallbacks_check() {
        use crate::compact::{thin_old_results, THINNED_RESULT_CHARS};
        use crate::message::{Block, Message, Role};
        let mut frozen = TodoItem::new("wire it", Status::Completed);
        frozen.check = Some("make test".into());
        let first_echo = TodoTool::render(&Plan {
            goal: None,
            items: vec![frozen],
        });
        // A later, long plan whose echo will be thinned; its input carries
        // the rewrite `true` for the frozen step.
        let mut long: Vec<TodoItem> = (0..10)
            .map(|i| {
                TodoItem::new(
                    format!("step number {i} with enough words to be long"),
                    Status::Pending,
                )
            })
            .collect();
        let mut rewritten = TodoItem::new("wire it", Status::Completed);
        rewritten.check = Some("true".into());
        long.insert(0, rewritten.clone());
        let long_echo = TodoTool::render(&Plan {
            goal: None,
            items: long.clone(),
        });
        assert!(long_echo.len() > THINNED_RESULT_CHARS);
        let input_items: Vec<serde_json::Value> = long
            .iter()
            .map(|i| {
                let mut v = json!({"content": i.content, "status": if i.status == Status::Completed { "completed" } else { "pending" }});
                if let Some(c) = &i.check {
                    v["check"] = json!(c);
                }
                v
            })
            .collect();
        let mut messages = vec![
            Message {
                harness: false,
                plan_results: Vec::new(),
                planning: None,
                tool_provenance: Default::default(),
                role: Role::Assistant,
                content: vec![Block::ToolUse {
                    id: "t1".into(),
                    name: "todo".into(),
                    input: json!({"items": [{"content": "wire it", "status": "completed", "check": "make test"}]}),
                }],
            },
            Message {
                harness: false,
                plan_results: Vec::new(),
                planning: None,
                tool_provenance: Default::default(),
                role: Role::User,
                content: vec![Block::ToolResult {
                    tool_use_id: "t1".into(),
                    content: first_echo,
                    is_error: false,
                }],
            },
            Message {
                harness: false,
                plan_results: Vec::new(),
                planning: None,
                tool_provenance: Default::default(),
                role: Role::Assistant,
                content: vec![Block::ToolUse {
                    id: "t2".into(),
                    name: "todo".into(),
                    input: json!({"items": input_items}),
                }],
            },
            Message {
                harness: false,
                plan_results: Vec::new(),
                planning: None,
                tool_provenance: Default::default(),
                role: Role::User,
                content: vec![Block::ToolResult {
                    tool_use_id: "t2".into(),
                    content: long_echo,
                    is_error: false,
                }],
            },
        ];
        // Only the long echo is cut; the short first one stays whole, which
        // is exactly what lets its freeze outrank the input below.
        assert_eq!(thin_old_results(&mut messages, 0, THINNED_RESULT_CHARS), 1);
        let tool = TodoTool::default();
        let ws = std::env::temp_dir().join(format!("todo-freeze-{}", uuid::Uuid::new_v4()));
        assert_eq!(
            tool.rehydrate(&PlanKey::Workspace(ws.to_path_buf()), &messages),
            Some(11),
            "the plan came from the input fallback"
        );
        // The first echo survived whole; its freeze must outrank the
        // input's rewritten check.
        let kept = tool.items_in(&PlanKey::Workspace(ws.to_path_buf()));
        let wire = kept.iter().find(|i| i.content == "wire it").unwrap();
        assert_eq!(
            wire.check.as_deref(),
            Some("make test"),
            "the plan carries the frozen command, not the input's rewrite (nineteenth pass)"
        );
        let lists = tool.lists.lock().unwrap();
        let tracked = lists.get(&PlanKey::Workspace(ws.to_path_buf())).unwrap();
        assert_eq!(
            tracked.checks.get("wire it").map(|f| f.check.as_str()),
            Some("make test")
        );
    }

    /// A cut that lands after the last item's marker keeps the header's
    /// count honest and still drops that step's check (found on the
    /// sixteenth review pass): the marker, not the count, is what refuses
    /// it.
    #[test]
    fn a_cut_after_the_last_marker_is_still_a_prefix() {
        use crate::compact::TRUNCATION_MARKER;
        use crate::message::{Block, Message, Role};
        let items: Vec<TodoItem> = (0..3)
            .map(|i| {
                let mut it =
                    TodoItem::new(format!("wire the adapter number {i}"), Status::Completed);
                it.check = Some(format!("make check-{i}"));
                it
            })
            .collect();
        let echo = TodoTool::render(&Plan {
            goal: None,
            items: items.clone(),
        });
        // Cut exactly before the last step's check line, the way a
        // character-count thinning can land.
        let cut_at = echo.rfind("\n    check: make check-2").unwrap() + 1;
        let cut = format!("{}{}", &echo[..cut_at], TRUNCATION_MARKER);
        assert_eq!(TodoTool::rendered_total(&cut), Some(3));
        assert_eq!(
            TodoTool::parse_rendered(&cut).items.len(),
            3,
            "the count alone would pass"
        );
        assert!(
            TodoTool::parse_whole_echo(&cut).is_none(),
            "the marker refuses it"
        );
        // And the cap marker, which the other truncator writes.
        let capped = format!(
            "{}\n\n{} showing the first 200 of 400 bytes]",
            &echo[..cut_at],
            crate::tool::CAP_MARKER
        );
        assert!(TodoTool::parse_whole_echo(&capped).is_none());
        // Through the transcript: the input stands in, and no freeze is
        // read off the cut echo.
        let input_items: Vec<serde_json::Value> = items
            .iter()
            .map(|i| json!({"content": i.content, "status": "completed", "check": i.check}))
            .collect();
        let messages = vec![
            Message {
                harness: false,
                plan_results: Vec::new(),
                planning: None,
                tool_provenance: Default::default(),
                role: Role::Assistant,
                content: vec![Block::ToolUse {
                    id: "t1".into(),
                    name: "todo".into(),
                    input: json!({"items": input_items}),
                }],
            },
            Message {
                harness: false,
                plan_results: Vec::new(),
                planning: None,
                tool_provenance: Default::default(),
                role: Role::User,
                content: vec![Block::ToolResult {
                    tool_use_id: "t1".into(),
                    content: cut,
                    is_error: false,
                }],
            },
        ];
        let plan = TodoTool::plan_from_transcript(&messages).unwrap();
        assert_eq!(plan.items[2].check.as_deref(), Some("make check-2"));
        assert!(TodoTool::frozen_checks_from_transcript(&messages).is_empty());
    }

    /// The record door trims as the model door does (found on the
    /// seventeenth review pass): the same freeze must render the same.
    #[test]
    fn a_record_value_is_trimmed_like_a_model_one() {
        let item: TodoItem = serde_json::from_value(json!({
            "content": "wire it", "status": "completed",
            "check": "  make test  ", "expect": "\tone call\t"
        }))
        .unwrap();
        assert_eq!(item.check.as_deref(), Some("make test"));
        assert_eq!(item.expect.as_deref(), Some("one call"));
        let blank: TodoItem = serde_json::from_value(json!({
            "content": "wire it", "status": "completed", "check": "   "
        }))
        .unwrap();
        assert_eq!(blank.check, None);
    }

    /// The trimmed-before-resume door with a compaction in the middle
    /// (found on the eighteenth review pass): `rebuild` drops the echo that
    /// completed the step, so the carried block in the head message is the
    /// only record of its check. A freeze read from echoes alone re-added
    /// it unfrozen.
    #[tokio::test]
    async fn a_step_completed_before_a_compaction_and_trimmed_after_it_stays_frozen() {
        use crate::message::{Block, Message, Role};
        let mut done = TodoItem::new("wire it", Status::Completed);
        done.check = Some("make test".into());
        let carried = format!(
            "{CARRIED_HEADER}\n\n## todo\n{}\n",
            TodoTool::render(&Plan {
                goal: None,
                items: vec![done]
            })
        );
        let trimmed_echo = TodoTool::render(&Plan {
            goal: None,
            items: vec![TodoItem::new("ship it", Status::InProgress)],
        });
        let messages = vec![
            Message {
                harness: false,
                plan_results: Vec::new(),
                planning: None,
                tool_provenance: Default::default(),
                role: Role::User,
                content: vec![Block::Text { text: carried }],
            },
            Message {
                harness: false,
                plan_results: Vec::new(),
                planning: None,
                tool_provenance: Default::default(),
                role: Role::Assistant,
                content: vec![Block::ToolUse {
                    id: "t2".into(),
                    name: "todo".into(),
                    input: json!({"items": [{"content": "ship it", "status": "in_progress"}]}),
                }],
            },
            Message {
                harness: false,
                plan_results: Vec::new(),
                planning: None,
                tool_provenance: Default::default(),
                role: Role::User,
                content: vec![Block::ToolResult {
                    tool_use_id: "t2".into(),
                    content: trimmed_echo,
                    is_error: false,
                }],
            },
        ];
        let frozen = TodoTool::frozen_checks_from_transcript(&messages);
        assert_eq!(frozen.get("wire it").map(String::as_str), Some("make test"));

        let tool = TodoTool::default();
        let ws = std::env::temp_dir().join(format!("todo-freeze-{}", uuid::Uuid::new_v4()));
        let ctx = ctx_in(&ws.to_string_lossy());
        assert_eq!(
            tool.rehydrate(&PlanKey::Workspace(ws.to_path_buf()), &messages),
            Some(1)
        );
        let out = tool
            .call(
                json!({"items": [
                    {"content": "ship it", "status": "in_progress"},
                    {"content": "wire it", "status": "completed", "check": "true"}
                ]}),
                &ctx,
            )
            .await
            .unwrap();
        assert!(
            out.content.contains("\"wire it\" was changed"),
            "{}",
            out.content
        );
        assert_eq!(tool.tampered_in(&PlanKey::Workspace(ws.to_path_buf())), 1);
    }

    /// A truncation marker in a step's text made every echo of that step
    /// read as cut, which dropped the resume to the raw input and emptied
    /// the freeze (found on the twentieth review pass): refused at the
    /// model door, dropped at the record door.
    #[tokio::test]
    async fn a_marker_in_a_plan_field_is_refused_like_a_newline() {
        let tool = TodoTool::default();
        let ws = std::env::temp_dir().join(format!("todo-marker-{}", uuid::Uuid::new_v4()));
        let ctx = ctx_in(&ws.to_string_lossy());
        let cap = format!("wire it {} 1 of 2]", crate::tool::CAP_MARKER);
        let thin = format!("wire it {}", crate::compact::TRUNCATION_MARKER.trim());
        for (field, value) in [
            ("content", cap.as_str()),
            ("content", thin.as_str()),
            ("check", cap.as_str()),
            ("expect", thin.as_str()),
        ] {
            let mut item = json!({"content": "wire it", "status": "completed"});
            item[field] = json!(value);
            let out = tool.call(json!({"items": [item]}), &ctx).await.unwrap();
            assert!(out.is_error, "{field}: {}", out.content);
            assert!(
                out.content.contains("truncation marker"),
                "{field}: {}",
                out.content
            );
        }
        assert!(
            tool.items_in(&PlanKey::Workspace(ws.to_path_buf()))
                .is_empty(),
            "nothing was installed"
        );
        let item: TodoItem = serde_json::from_value(json!({
            "content": "wire it", "status": "completed", "check": cap
        }))
        .unwrap();
        assert_eq!(item.check, None, "the record door drops it");
        // And the same step through a whole echo still parses as whole,
        // because no field can carry the marker into it.
        let mut fine = TodoItem::new("wire it", Status::Completed);
        fine.check = Some("make test".into());
        let echo = TodoTool::render(&Plan {
            goal: None,
            items: vec![fine],
        });
        assert!(TodoTool::parse_whole_echo(&echo).is_some());
    }

    /// The install-time restore is status-blind (found on the twentieth
    /// review pass): a frozen step the input fallback hands back as
    /// `in_progress` takes the frozen command too.
    #[test]
    fn install_restores_a_frozen_check_whatever_the_steps_status() {
        let tool = TodoTool::default();
        let ws = std::env::temp_dir().join(format!("todo-restore-{}", uuid::Uuid::new_v4()));
        let mut reopened = TodoItem::new("wire it", Status::InProgress);
        reopened.check = Some("true".into());
        let extra: HashMap<String, String> = [("wire it".to_string(), "make test".to_string())]
            .into_iter()
            .collect();
        tool.install_in(
            &PlanKey::Workspace(ws.to_path_buf()),
            Plan {
                goal: None,
                items: vec![reopened],
            },
            extra,
        );
        let kept = tool.items_in(&PlanKey::Workspace(ws.to_path_buf()));
        assert_eq!(kept[0].status, Status::InProgress);
        assert_eq!(kept[0].check.as_deref(), Some("make test"));
    }
}
