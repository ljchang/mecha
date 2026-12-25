//! How a run went against what it was for — `docs/GOAL-SYSTEM-DESIGN.md` §5
//! and §6.
//!
//! **Every evaluative signal mecha had was a cost or a correction.**
//! `learning::Trigger` is four ways of saying a person stepped in, and
//! `candidate::Metric` is six costs whose docstring makes lower-is-better an
//! invariant. So a run could be recorded as having gone *badly* and never as
//! having gone *well*, and nothing could prioritise between two runs that both
//! avoided harm. This is the record that can hold a sign.
//!
//! Build errors from recorded events and keep their pointers. Replay priority
//! and tenure need the individual goals, agency and provenance of those events.

use crate::goal::GoalRef;
use anyhow::Result;
use serde::{Deserialize, Serialize};

/// Which of the six signal paths an error arrived on.
///
/// Named rather than merged, on §1's finding: five loops converged on one word
/// for "what this was decided from" without converging on the concept. The
/// channel is how a reader tells a measured fact from a model's opinion
/// without having to know which store it came out of.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Channel {
    /// A human steered, denied, or came back to correct.
    Intervention,
    /// An outbox draft was edited before it went — or **sent unchanged**,
    /// which is the one channel in this system that says something went well
    /// and was recorded for the whole life of the outbox with nothing reading
    /// it.
    Edit,
    /// A counter on the run's own record.
    Counter,
    /// A homeostatic variable outside the range it is kept in.
    Setpoint,
    /// The agent's own, from the counts-only quarantined pass (§5.1) —
    /// **retired in row 2a-3** (`APPRAISAL-WIRING-DESIGN.md` R25): the
    /// session's text appraisal (`appraisal_store`, written by `mecha
    /// distill`) replaced it, and nothing produces this channel now. Kept
    /// so older records still load and count toward channel totals.
    Appraisal,
    /// A recorded commitment kept, dropped, or cleared — a question the
    /// owner answered or abandoned, a front-door request closed with
    /// nothing sent, a run that left the owner's queue shorter than it
    /// found it. §5.2 named these beside the draft channel and nothing
    /// built them; `docs/APPRAISAL-RESEARCH.md` §3.5/§3.6. Read only from
    /// stores mecha itself writes, on §7.4's rule: a sentence in a fetched
    /// page cannot write a row into any of them.
    Commitment,
}

impl Channel {
    /// Every variant, for a reader that partitions by channel. The
    /// appraiser's evidence brief used to carry a hand-typed five-entry
    /// list and `filter(n > 0)` over it, so the sixth channel vanished from
    /// the brief silently — a session whose only signed errors were
    /// commitments told the quarantined pass "negative errors: 1, by
    /// channel: none" (found on review). The exhaustive `match` in the test
    /// makes a seventh a compile error.
    pub const ALL: [Channel; 6] = [
        Channel::Intervention,
        Channel::Edit,
        Channel::Counter,
        Channel::Setpoint,
        Channel::Appraisal,
        Channel::Commitment,
    ];
}

/// Who caused it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Agency {
    /// A failed call, a wrong answer, an approach that went nowhere.
    #[serde(rename = "self")]
    Own,
    /// The owner denied, edited, or corrected.
    Owner,
    /// A 429, an MCP server, a subagent.
    Other,
    /// Nothing with an address: a full disk, a machine under load.
    World,
}

/// One signed error against one goal.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GoalError {
    /// What it was an error *against*.
    ///
    /// `None` where the run named no goal, which is the ordinary case for a
    /// chat run nobody delegated. Recorded rather than dropped: §3's rule is
    /// that every record cites the tier above it, and a run that has no tier
    /// above it is a fact about the run, not a reason to lose the error.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::goal::de_lenient"
    )]
    pub goal: Option<GoalRef>,
    /// Resolved higher-tier relationships for this event, not additional rewards.
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "crate::goal::de_lenient_vec"
    )]
    pub related: Vec<GoalRef>,
    pub channel: Channel,
    /// Negative is worse. **Signed, which is the whole point of the record** —
    /// `candidate::Metric` is monotone cost by deliberate constraint, so
    /// nothing there can represent a run that went well.
    pub sign: f32,
    pub agency: Agency,
    /// Did the outcome reach anyone — a sent draft, a front-door reply, a
    /// Slack message.
    ///
    /// A computed fact about exposure, never a feeling the model announces.
    /// That is what stops this becoming *the agent optimises to feel good*.
    pub visible: bool,
    /// Could it have gone otherwise?
    ///
    /// `None` until a counterfactual probe establishes a verdict.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub controllable: Option<bool>,
    /// What this was read off. **A pointer, never prose.**
    ///
    /// `frontdoor::Record::for_privileged_run` in a fourth setting, after
    /// `diagnose::Evidence`: a paraphrase of an injection is the injection
    /// rearranged, and an appraisal is read by later rungs that act. Every
    /// variant is a name or an id the harness minted, so there is nothing here
    /// a model could have written.
    #[serde(deserialize_with = "de_cite_lenient")]
    pub cite: Cite,
}

/// A cite this build cannot read loads as [`Cite::Unknown`] rather than
/// failing the error it rides on. `#[serde(other)]` alone cannot do it for
/// an adjacently tagged enum: it matches an unknown tag only when there is
/// no content beside it, and every pointer carries an id.
fn de_cite_lenient<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Cite, D::Error> {
    let v = serde_json::Value::deserialize(d)?;
    Ok(serde_json::from_value(v).unwrap_or(Cite::Unknown))
}

/// Where an error was read off, as a reference the harness owns.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind", content = "id")]
pub enum Cite {
    /// A position in the transcript — an intervention, or a step.
    Turn(usize),
    /// Original plan call id plus step, for a measured prediction residual.
    Step(String),
    /// Owner-recorded task closure; completion is a verdict, not self-credit.
    TaskClosure { task: String, status: String },
    /// An outbox item, by id.
    Draft(String),
    /// An owner's post-delivery observation; evidence prose stays in the outbox.
    Outcome {
        draft: String,
        event: String,
        verdict: crate::anticipation::Verdict,
    },
    /// A field of `RunStats`, by its name.
    Counter(String),
    /// A homeostatic variable, by name.
    Setpoint(String),
    /// A reflection in the learning store, by id — a follow-up the reflector
    /// judged to be a correction (`docs/APPRAISAL-RESEARCH.md` §3.4).
    Reflexion(String),
    /// A parked question, by id.
    Question(String),
    /// A front-door request, by sequence number.
    Request(i64),
    /// The whole run, from the counts-only quarantined appraiser (§5.1) —
    /// **retired in row 2a-3**; nothing writes this cite now. Not a pointer
    /// into one transcript position, draft or counter: the model's own
    /// account of the run, read off numbers only, so there was no single
    /// record to point at. Kept so an old record still loads and counts.
    Appraiser,
    /// A reopen of a task this session's closure had accepted, by the
    /// reopen's own closure-record id (`closure::Transition::id`) — R16's
    /// reopen, read from the closure store.
    TaskReopen { task: String, reopen: String },
    /// An owner act on a workflow that tracked this session, by the
    /// workflow's id (R16b–e).
    Workflow { workflow: String, act: WorkflowAct },
    /// A cite kind from a newer build. The enum rides on distilled episodes
    /// (`meta.goal_errors`), so it is a wire format: an unknown kind loads
    /// as this rather than failing the record.
    #[serde(other)]
    Unknown,
}

/// Which owner act on a workflow a [`Cite::Workflow`] points at.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkflowAct {
    /// `workflow close`: the owner accepted the work (R16b).
    Closed,
    /// `workflow cancel`: the owner abandoned it (R16c).
    Cancelled,
    /// `workflow reopen` after a close: the acceptance was wrong (R16d).
    Reopened,
    /// `workflow verify` found an artifact check failing (R16e).
    VerifyFailed,
    /// An act from a newer build.
    #[serde(other)]
    Unknown,
}

impl Cite {
    /// The owner act this pointer records, for a readout that counts owner
    /// verdicts by what the owner did — `None` for a pointer that is not an
    /// owner act on a closure or a workflow. A name, never prose.
    pub fn owner_act(&self) -> Option<&'static str> {
        match self {
            Cite::TaskClosure { status, .. } if status == "done" => Some("task_closed"),
            Cite::TaskClosure { .. } => Some("task_dropped"),
            Cite::TaskReopen { .. } => Some("task_reopened"),
            Cite::Workflow { act, .. } => Some(match act {
                WorkflowAct::Closed => "workflow_closed",
                WorkflowAct::Cancelled => "workflow_cancelled",
                WorkflowAct::Reopened => "workflow_reopened",
                WorkflowAct::VerifyFailed => "workflow_verify_failed",
                WorkflowAct::Unknown => "workflow_unknown",
            }),
            _ => None,
        }
    }
}

/// How one run went, against what it was for.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Appraisal {
    pub id: String,
    pub session_id: String,
    /// What the run *named*: the plan's `serves:`, or the goal a caller
    /// already knew (the closure appraisal's task). Never filled by the
    /// harness — that is `attributed`'s — so "how many sessions named a
    /// goal" stays the `serves:` coverage number it was.
    #[serde(default, deserialize_with = "crate::goal::de_lenient_vec")]
    pub goals: Vec<GoalRef>,
    /// Charter lines the sensored-line attribution in [`of_session`] gave
    /// this run's errors (§11.1) — a store the run's own trace touched,
    /// joined by id to the line whose sensor watches it, with no plan and
    /// no `serves:`. Kept apart from `goals` on purpose (found on review):
    /// folding them together made the corpus readout unable to tell the
    /// `serves:` ask from the attribution it ships beside, so item 1's own
    /// exit criterion could go green on attribution alone. Absent on the
    /// wire when empty; an older record reads as nothing attributed.
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "crate::goal::de_lenient_vec"
    )]
    pub attributed: Vec<GoalRef>,
    /// Conditions at the time. An outcome is not interpretable without the
    /// state it happened in — a run that failed under a saturated machine and
    /// one that failed on an idle one are the same row otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<crate::homeostat::Homeostat>,
    pub errors: Vec<GoalError>,
    /// Reused unchanged from the learning store. An appraisal is not a rule
    /// and does not ride in a future prompt, but it is read by things that
    /// act, and provenance that stops at the boundary of one store is not
    /// provenance.
    pub origin: crate::learning::Origin,
    #[serde(default)]
    pub taint: crate::agent::Taint,
    pub created_at: String,
    /// A contributing store was unreadable or incomplete. Keep this on the
    /// record because a task's closure appraisal cannot be rerun.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub partial: bool,
}

impl Appraisal {
    /// Did the run stop before it was done? A negative counter error whose
    /// pointer is the stop cause (a ceiling, a loop, no output), the silent
    /// failure (`ended_on_failed_call`), or a declared check that did not
    /// pass (`checks_passed`). A rejected draft or steer alone leaves no
    /// unfinished work for a task follow-up.
    pub fn cut_short(&self) -> bool {
        self.errors.iter().any(|e| {
            e.sign < 0.0
                && e.channel == Channel::Counter
                && (matches!(&e.cite, Cite::Counter(name) if name == "stop_cause" || name == "ended_on_failed_call" || name == "checks_passed")
                    || matches!(&e.cite, Cite::Step(id) if id.starts_with("check:")))
        })
    }
}

/// The stores one session's appraisal reads beside its transcript. Every
/// slice may be empty; a caller that could not read a store passes nothing
/// and says so on its own surface, on `sessions appraise`'s
/// `outbox_unreadable` rule. `drafts` is the session's own items,
/// pre-filtered by the caller as it always was; the other three carry a
/// session id and are filtered here, so a caller can hand over a whole
/// store once.
#[derive(Debug, Clone, Copy, Default)]
pub struct SessionRecords<'a> {
    pub drafts: &'a [&'a crate::outbox::OutboxItem],
    /// The outbox could not be read, so `drafts` is unknown rather than
    /// empty. Every reader that can tell the two apart must say so here:
    /// with an empty `drafts` standing in for an unreadable store, the
    /// request arm found "nothing drafted" for every closed request and
    /// signed each one `-0.5` — an unreadable store manufacturing errors in
    /// a different channel, which inverts the rule this surface is built on
    /// (found on review). The request arm is skipped when this is set.
    /// Only the outbox carries such a flag, and the asymmetry is
    /// load-bearing: the question, request and reflection arms only ever
    /// *add* a sign, so a short read of those stores under-signs, where a
    /// short read of the outbox inverted the request arm's answer.
    pub outbox_unreadable: bool,
    pub questions: &'a [crate::questions::Question],
    /// `questions` is short: the store could not be read, or a row was
    /// skipped. The arm still runs on what was read (it only ever adds a
    /// sign), but the reading is marked partial — a channel switched off
    /// or thinned must say so on the record, not beside it.
    pub questions_unreadable: bool,
    pub requests: &'a [crate::frontdoor::Record],
    pub frontdoor_unreadable: bool,
    pub reflexions: &'a [crate::learning::Reflexion],
    pub learning_unreadable: bool,
    /// The runs a person stopped, placed among the messages — see [`Stop`]
    /// and [`stops_of`]. From the transcript, not a store, but it rides
    /// here because it is session-scoped the way the drafts are: a stop is
    /// attributed to the session, and `of_session` is a function that does
    /// not walk transcripts.
    pub stops: &'a [Stop],
    /// The owner's charter, for the sensored-line attribution
    /// (`docs/GOAL-SYSTEM-DESIGN.md` §11.1): an error whose pointer is an
    /// item a sensored line watches is attributed to that line when the run
    /// named no goal of its own. Without a charter nothing is attributed.
    pub charter: Option<&'a crate::charter::Charter>,
    /// The charter exists and did not load, so `charter` is unknown rather
    /// than absent: every error that could have been attributed stays
    /// goal-less and the reading is marked partial, on the rule every other
    /// store here follows. Not set for a missing file — that loads as an
    /// empty charter and attributes nothing, truthfully.
    pub charter_unreadable: bool,
    /// The closure store's standing transitions
    /// (`closure::ClosureStore::transitions` — an `aborted` line has already
    /// withdrawn its transition), for the owner's task closures and reopens
    /// (R16). Filtered by session inside, like the question store.
    pub closures: &'a [crate::closure::Transition],
    pub closures_unreadable: bool,
    /// Every workflow, for the owner's close / cancel / reopen / verify
    /// (R16b–e). Filtered by session inside.
    pub workflows: &'a [crate::workflow::Workflow],
    pub workflows_unreadable: bool,
}

impl SessionRecords<'_> {
    /// Any store an arm reads was not fully read — the reading is partial.
    pub fn short(&self) -> bool {
        self.outbox_unreadable
            || self.questions_unreadable
            || self.frontdoor_unreadable
            || self.learning_unreadable
            || self.charter_unreadable
            || self.closures_unreadable
            || self.workflows_unreadable
    }
}

/// The highest charter rank a session's signed errors name — §11.1's
/// *consumer for rank*, and §8's priority function's first tiebreak: a
/// signed error against the top line replays before one against the fifth.
///
/// Zero is the top line. `None` when no signed error names a line the
/// loaded charter contains: a run that named nothing, a task or setpoint
/// goal, or a `serves: charter:<id>` for a line since removed — the
/// charter's order is the only rank there is, so a line not in it has none.
/// Only errors with a sign count: a zero-magnitude error against the top
/// line is not a moment that carried information, which is what the
/// priority is for. Pure — a function of the record and the charter, so it
/// replays over the corpus and no model authors the *rank*.
///
/// **Only a clean-origin record ranks.** The goal on an error has two
/// sources, and one is the model's own `serves: charter:<id>` string from
/// the replayed session's plan; the charter is in that session's prompt,
/// so its line ids are known to the model, and the draw truncates *after*
/// the sort, so the tiebreak decides membership of the slice the gate
/// reads, not only its order. A session that carried untrusted content
/// and named the top line would buy itself into that slice. So the same
/// gate `mecha learn` applies to a reflection applies here: an appraisal
/// whose `origin` is not clean ranks nothing — the sensored-line
/// attribution on it is harness-minted and is dropped with the rest,
/// fail-closed, unknown never clean (found on review).
pub fn charter_rank(appraisal: &Appraisal, charter: &crate::charter::Charter) -> Option<usize> {
    if appraisal.origin != crate::learning::Origin::Clean {
        return None;
    }
    appraisal
        .errors
        .iter()
        .filter(|e| e.sign != 0.0)
        .flat_map(|e| e.goal.iter().chain(&e.related))
        .filter_map(|g| match g {
            GoalRef::Charter(id) => charter.rank_of(id),
            _ => None,
        })
        .min()
}

impl GoalError {
    /// Whether this error records an act the owner performed — the
    /// owner-verdict channels (R16 and §17.2's "channels immune to reward
    /// hacking by construction"): a steer, a denial or a stop
    /// (`Intervention` at a turn), what the owner did with a draft (`Edit`),
    /// and on the commitment channel an outcome the owner recorded, a
    /// question answered or abandoned, a front-door request closed, a board
    /// task closed or reopened, and a workflow closed, cancelled, reopened
    /// or failing the owner's `verify` (R16b–e).
    ///
    /// **Never a counter, a sensor or a model's reading**: a ceiling is
    /// `Agency::Owner` on the counter channel and still not a verdict, a
    /// follow-up the reflector *judged* a correction (`Cite::Reflexion`) is
    /// a model's call, and the retired appraiser's error is the model's own
    /// account. Decided by the pointer, not by `agency`, because R16e's
    /// failed verify is mecha's agency and still the owner's act.
    pub fn is_owner_verdict(&self) -> bool {
        matches!(
            (self.channel, &self.cite),
            (Channel::Intervention, Cite::Turn(_))
                | (Channel::Edit, Cite::Draft(_))
                | (
                    Channel::Commitment,
                    Cite::Outcome { .. }
                        | Cite::Question(_)
                        | Cite::Request(_)
                        | Cite::TaskClosure { .. }
                        | Cite::TaskReopen { .. }
                        | Cite::Workflow { .. },
                )
        )
    }
}

/// The charter weight of a signed error: `1 + 1/(1 + rank)` for the
/// highest-ranked line it names — the top line doubles it, the second
/// weighs 1.5, the fifth 1.2 — and 1 for an error naming no line the
/// charter holds. Never below 1, so a rank only ever raises a priority and
/// an unranked owner verdict still counts in full.
pub fn charter_weight(e: &GoalError, charter: &crate::charter::Charter) -> f64 {
    e.goal
        .iter()
        .chain(&e.related)
        .filter_map(|g| match g {
            GoalRef::Charter(id) => charter.rank_of(id),
            _ => None,
        })
        .min()
        .map_or(1.0, |rank| 1.0 + 1.0 / (1.0 + rank as f64))
}

/// L1's *gain* from the owner's verdicts (row 2e-6): Σ |sign| over the
/// errors that record an owner act ([`GoalError::is_owner_verdict`]), each
/// weighted by the charter line it names ([`charter_weight`]).
///
/// **Only a clean-origin record is weighted**, on [`charter_rank`]'s
/// reasoning: the goal on an error may be the session's own `serves:`
/// string, the charter's ids are in that session's prompt, and this gain
/// decides membership of the slice the gate reads. A tainted record's owner
/// verdicts still count, unweighted — the owner's act is the owner's
/// whatever the run read — and `charter: None` weighs everything 1.
pub fn owner_verdict_gain(appraisal: &Appraisal, charter: Option<&crate::charter::Charter>) -> f64 {
    let clean = appraisal.origin == crate::learning::Origin::Clean;
    appraisal
        .errors
        .iter()
        .filter(|e| e.sign != 0.0 && e.is_owner_verdict())
        .map(|e| {
            let w = match charter {
                Some(c) if clean => charter_weight(e, c),
                _ => 1.0,
            };
            f64::from(e.sign.abs()) * w
        })
        .sum()
}

/// What [`Stores::load_if_chartered`] found, three ways: the charter could
/// not be read (the tiebreak cannot run — unknown, never zero); it has no
/// line to rank against (the tiebreak has nothing to decide — a true zero,
/// and no store is read); or it has lines, and the stores are loaded.
pub enum Chartered {
    Unreadable,
    Empty,
    Stores(Stores),
}

impl Chartered {
    /// The classification, pure over what `load_charter` returned, with the
    /// store load handed in so a test can prove it is not paid for the
    /// first two.
    fn classify(
        charter: Option<crate::charter::Charter>,
        unreadable: bool,
        load: impl FnOnce() -> Stores,
    ) -> Chartered {
        if unreadable {
            return Chartered::Unreadable;
        }
        let Some(charter) = charter.filter(|c| !c.is_empty()) else {
            return Chartered::Empty;
        };
        let mut stores = load();
        stores.charter = Some(charter);
        Chartered::Stores(stores)
    }

    /// The stores, where there are any to read.
    pub fn stores(&self) -> Option<&Stores> {
        match self {
            Chartered::Stores(s) => Some(s),
            Chartered::Unreadable | Chartered::Empty => None,
        }
    }
}

/// Every store an appraisal reads, loaded once — for a caller that will
/// appraise many sessions in one pass and must not re-read four stores per
/// session. The same best-effort terms as `mecha sessions appraise`'s own
/// assembly: a store that has never existed is empty, one that could not be
/// read is empty *and marked*, so the appraisal built from it reads as
/// partial rather than as a run nothing touched.
///
/// **Only the replay draw reads through this today.** `sessions appraise`,
/// `distill` and `tasks set` each carry their own copy of the assembly; they
/// could migrate, and the reason they have not is scope, not a difference.
#[derive(Default)]
pub struct Stores {
    pub drafts: Vec<crate::outbox::OutboxItem>,
    pub outbox_unreadable: bool,
    pub questions: Vec<crate::questions::Question>,
    pub questions_unreadable: bool,
    pub requests: Vec<crate::frontdoor::Record>,
    pub frontdoor_unreadable: bool,
    pub reflexions: Vec<crate::learning::Reflexion>,
    pub learning_unreadable: bool,
    pub charter: Option<crate::charter::Charter>,
    pub charter_unreadable: bool,
    pub closures: Vec<crate::closure::Transition>,
    pub closures_unreadable: bool,
    pub workflows: Vec<crate::workflow::Workflow>,
    pub workflows_unreadable: bool,
}

/// The closure store's standing transitions, on the terms every appraisal
/// store gets: a store never created is empty; one that cannot be read, or
/// holds a line that cannot be, is marked (`true`) so the reading says it
/// is partial rather than reading a reopen that did not parse as a closure
/// that stood.
pub fn load_closures() -> (Vec<crate::closure::Transition>, bool) {
    match crate::closure::ClosureStore::open_existing_default() {
        None => (Vec::new(), false),
        Some(store) => match store.transitions_counting() {
            Ok((ts, skipped)) => (ts, skipped > 0),
            Err(_) => (Vec::new(), true),
        },
    }
}

/// The outbox's items, on the same terms.
pub fn load_drafts() -> (Vec<crate::outbox::OutboxItem>, bool) {
    match crate::outbox::OutboxStore::open_existing_default() {
        None => (Vec::new(), false),
        Some(store) => match store.items_counting() {
            Ok((items, skipped)) => (items, skipped > 0),
            Err(_) => (Vec::new(), true),
        },
    }
}

/// The question store's items, on the same terms.
pub fn load_questions() -> (Vec<crate::questions::Question>, bool) {
    match crate::questions::QuestionStore::open_existing_default() {
        None => (Vec::new(), false),
        Some(store) => match store.items_counting() {
            Ok((items, skipped)) => (items, skipped > 0),
            Err(_) => (Vec::new(), true),
        },
    }
}

/// Every workflow, on the same terms. `WorkflowStore::list` refuses the
/// whole store on one unreadable record ("corruption is an error, never an
/// empty queue"), so any failure is the whole channel missing.
pub fn load_workflows() -> (Vec<crate::workflow::Workflow>, bool) {
    match crate::workflow::WorkflowStore::default_store().and_then(|s| s.list()) {
        Ok(ws) => (ws, false),
        Err(_) => (Vec::new(), true),
    }
}

impl Stores {
    /// The stores that did not load, by name — each one makes every
    /// appraisal built over them partial, as `SessionRecords::short` reads
    /// the same seven flags.
    pub fn unreadable(&self) -> Vec<&'static str> {
        [
            ("outbox", self.outbox_unreadable),
            ("question store", self.questions_unreadable),
            ("front door", self.frontdoor_unreadable),
            ("learning store", self.learning_unreadable),
            ("charter", self.charter_unreadable),
            ("closure store", self.closures_unreadable),
            ("workflow store", self.workflows_unreadable),
        ]
        .into_iter()
        .filter_map(|(name, unreadable)| unreadable.then_some(name))
        .collect()
    }

    /// Read the default stores under the mecha home.
    pub fn load() -> Stores {
        let (charter, charter_unreadable) = load_charter();
        let mut stores = Stores::load_without_charter();
        stores.charter = charter;
        stores.charter_unreadable = charter_unreadable;
        stores
    }

    /// The four stores, with the charter left absent for the caller to set.
    fn load_without_charter() -> Stores {
        let (drafts, outbox_unreadable) = load_drafts();
        let (questions, questions_unreadable) = load_questions();
        let (requests, frontdoor_unreadable) =
            match crate::frontdoor::Frontdoor::open_existing_default() {
                None => (Vec::new(), false),
                Some(fd) => match fd.records_counting() {
                    Ok((items, skipped)) => (items, skipped > 0),
                    Err(_) => (Vec::new(), true),
                },
            };
        let (reflexions, learning_unreadable) =
            match crate::learning::LearningStore::open_existing_default() {
                None => (Vec::new(), false),
                Some(store) => match store.reflexions_counting() {
                    Ok((items, skipped)) => (items, skipped > 0),
                    Err(_) => (Vec::new(), true),
                },
            };
        let (closures, closures_unreadable) = load_closures();
        let (workflows, workflows_unreadable) = load_workflows();
        Stores {
            drafts,
            outbox_unreadable,
            questions,
            questions_unreadable,
            requests,
            frontdoor_unreadable,
            reflexions,
            learning_unreadable,
            charter: None,
            charter_unreadable: false,
            closures,
            closures_unreadable,
            workflows,
            workflows_unreadable,
        }
    }

    /// [`Stores::load`], only where the charter has a line to rank against
    /// — the rule `charter_rank` applies, applied before the cost rather
    /// than after it: a fresh install or a charter with no lines paid four
    /// store reads per draw to compute nothing (found on review). The
    /// charter is read once either way, so a charter that does not load
    /// costs one file read and no stores — and says so, because a
    /// malformed `charter.toml` is the owner's own hand edit, and a draw
    /// that fell back to headroom-then-id must record that the tiebreak
    /// *could not* run, never that it ran and ranked nothing (found on
    /// review, when the first cut folded unreadable into empty).
    pub fn load_if_chartered() -> Chartered {
        let (charter, unreadable) = load_charter();
        Chartered::classify(charter, unreadable, Stores::load_without_charter)
    }

    /// One session's drafts — the outbox is the one store an appraisal
    /// scopes by session before the walk, the rest filter by id inside.
    pub fn drafts_of(&self, session_id: &str) -> Vec<&crate::outbox::OutboxItem> {
        self.drafts
            .iter()
            .filter(|i| i.session_id.as_deref() == Some(session_id))
            .collect()
    }

    /// The records bundle for one session, over `drafts` from
    /// [`Stores::drafts_of`] (borrowed separately so the bundle can borrow
    /// it). `stops` is left for `for_transcript` to fill.
    pub fn records<'a>(
        &'a self,
        drafts: &'a [&'a crate::outbox::OutboxItem],
    ) -> SessionRecords<'a> {
        SessionRecords {
            drafts,
            outbox_unreadable: self.outbox_unreadable,
            questions: &self.questions,
            questions_unreadable: self.questions_unreadable,
            requests: &self.requests,
            frontdoor_unreadable: self.frontdoor_unreadable,
            reflexions: &self.reflexions,
            learning_unreadable: self.learning_unreadable,
            charter: self.charter.as_ref(),
            charter_unreadable: self.charter_unreadable,
            stops: &[],
            closures: &self.closures,
            closures_unreadable: self.closures_unreadable,
            workflows: &self.workflows,
            workflows_unreadable: self.workflows_unreadable,
        }
    }
}

/// The charter as an appraisal store: read best-effort from its one path,
/// on the terms every other store in [`SessionRecords`] gets. A missing
/// file is an *empty* charter (loaded, attributes nothing, not partial); a
/// file that does not parse is *unknown* — `None` with the flag set, so the
/// reading is marked partial rather than silently un-attributed. The three
/// offline readers (`sessions appraise`, `tasks set`, `distill`) call this
/// so the rule is decided once.
pub fn load_charter() -> (Option<crate::charter::Charter>, bool) {
    let path = match crate::charter::Charter::default_path() {
        Ok(p) => p,
        Err(_) => return (None, true),
    };
    match crate::charter::Charter::load(&path) {
        Ok(charter) => (Some(charter), false),
        Err(_) => (None, true),
    }
}

/// Which sensor kinds a pointer bears on — the attribution join's one table.
///
/// **By id, never by delta** (§11.1, containment 6): a `Cite::Draft` is the
/// draft this run staged and the owner resolved, a `Cite::Question` the
/// question this run parked, a `Cite::Request` the request this run
/// triaged, and an intervention pointer is this run's own trace. The
/// queue-delta arm (`Cite::Setpoint("backlog_delta")`) is a before/after
/// diff of the stores that credits a run for the owner clearing the outbox
/// by hand mid-run, so it maps to nothing here on purpose — the attribution
/// would be exactly the false credit the containment names. Counters name
/// the run's own record and no store an owner's setpoint watches, and the
/// appraiser's pointer is the whole run.
///
/// **Every `SensorKind` appears on the right-hand side here**, and the
/// test beside `line_for_sensor` holds that: a kind an owner can write
/// that no pointer maps to would parse, validate and do nothing, which is
/// why §11.1's `board_overdue` and `cost` — store- and run-level numbers
/// with no item a trace touches — are not variants until the readings
/// phase gives them a reader.
fn sensor_kinds_for(cite: &Cite) -> &'static [crate::charter::SensorKind] {
    use crate::charter::SensorKind;
    match cite {
        Cite::Draft(_) | Cite::Outcome { .. } => {
            &[SensorKind::OutboxAge, SensorKind::OutboxWaiting]
        }
        Cite::Question(_) => &[SensorKind::QuestionLatency],
        Cite::Request(_) => &[SensorKind::RequestClosure],
        Cite::Turn(_) | Cite::Reflexion(_) => &[SensorKind::InterventionRate],
        Cite::Counter(_)
        | Cite::Setpoint(_)
        | Cite::Step(_)
        | Cite::TaskClosure { .. }
        | Cite::TaskReopen { .. }
        | Cite::Workflow { .. }
        | Cite::Unknown
        | Cite::Appraiser => &[],
    }
}

/// Build one **session's** appraisal from records that already exist.
///
/// **Derive the session appraisal from its sources.** The design gives
/// this an appraisal store under the learning root. Every channel here is a
/// pure function of records the machine already keeps — the transcript, the
/// run's own `RunStats`, the outbox — so a store would be `runlog`'s rejected
/// ledger: faster, and a second source of truth that can disagree with the
/// first. The memory prototype's private host audit embeds a snapshot for
/// verification. It is never the source for a later session appraisal.
///
/// **What earns a store is the first thing here that costs a model run, and
/// both have now landed with no store behind either.** The counterfactual
/// probe behind [`apply_probe`] and the quarantined appraiser (retired in
/// row 2a-3) each spent a real model run — the probe per intervention, the
/// appraiser per session — and neither had a store, on
/// purpose: what either produces is a *verdict* that needs keeping and not an
/// appraisal, and the assembled record stays derivable from the transcript,
/// the outbox and `RunStats` regardless. Only the paid-for part is
/// irrecoverable. So the thing to reach for first, when a store is finally
/// worth building, is the ledger that already exists for exactly this:
/// `validations.jsonl` keeps probe outcomes today, keyed to what was measured,
/// and a second store beside it needs an argument that these verdicts are
/// keyed differently — which they are, to an intervention rather than to a
/// rule set, and the appraiser's own verdicts are keyed differently again, to
/// a session. Worth deciding deliberately once a corpus run at scale (not the
/// handful of sessions either was smoke-tested against) says either channel's
/// findings are worth keeping, rather than building storage on the strength
/// of the mechanism existing.
///
/// `interventions` and `drafts` are passed in rather than read here, on
/// doctor's rule: this is a function, and the walking belongs to the caller
/// that decided how much reading it could afford.
/// **A session, not a run, and the unit is the whole correctness of it.** The
/// design's own record carries a session id and no run index; adding one looked
/// harmless and was not, because the two channels that make this record worth
/// having are session-scoped and cannot be split. Interventions come out of the
/// transcript with a message index and nothing marks which run was in flight,
/// and an outbox item records the session that drafted it and never a run — so
/// a per-run appraisal has to attribute every one of them to every run, which
/// multiplies both channels by the number of times the session was resumed.
/// Rung 4 paid for this exact mistake in the other direction, reading headroom
/// off one run's outcome for a whole episode; `RunStats::fold` exists so the
/// fold is written once, and `Session::episode_stats` is the caller's way to it.
pub fn of_session(
    session_id: &str,
    stats: &crate::session::RunStats,
    goals: &[GoalRef],
    interventions: &[crate::learning::Intervention],
    records: SessionRecords<'_>,
    // Coverage at the end of the session, from `Session::taint_timeline` —
    // `None` when the caller could not establish it, which includes a
    // transcript recorded before checkpoints existed. Deliberately not read
    // off `stats.taint`: that field is `#[serde(default)]` over a
    // both-false `Taint`, so a row written before the field existed
    // deserialises as *clean* rather than as *unknown*, and passing it
    // through `Some(..)` would make `classify_origin`'s fail-closed `None`
    // arm unreachable from here — the same inversion the taint snapshot and
    // `distill::corrections_for` both refuse elsewhere in this codebase.
    end_taint: Option<crate::agent::Taint>,
    created_at: String,
) -> Appraisal {
    let unsupported_evidence = records.drafts.iter().any(|item| {
        item.outcomes.iter().any(|o| o.known().is_none())
            || item.predictions.iter().any(|p| p.known().is_none())
    });

    // **A charter reference is kept only if the loaded charter contains
    // the line.** `goals` may carry the model's own `serves:` string
    // (`for_transcript`, via the plan), and `GoalRef::from_str` constrains
    // only the kind word — the id is free text a plan could put anything
    // in. Resolve the id before building errors so a fabricated reference
    // cannot claim credit. Absent or unreadable lines give no attribution.
    // `Task`/`Project`/`Setpoint` references are untouched: the board owns
    // the task and project ids and the closure appraisal supplies its own,
    // and `distill` resolves each against the board before one crosses a
    // wire. The attributed references added below come from the charter
    // itself, so they need no check.
    let goals: Vec<GoalRef> = goals
        .iter()
        .filter(|g| match g {
            GoalRef::Charter(id) => records
                .charter
                .is_some_and(|c| c.lines().iter().any(|l| &l.id == id)),
            // The board owns task and project ids, and the closure appraisal
            // supplies its own. A trigger or request pointer is the
            // harness's own seed: `for_transcript` takes neither from a
            // model's `serves`, and `distill` still resolves every one
            // against its store before it crosses a wire.
            GoalRef::Task(_)
            | GoalRef::Project(_)
            | GoalRef::Setpoint(_)
            | GoalRef::Trigger(_)
            | GoalRef::Request(_) => true,
        })
        .cloned()
        .collect();
    let goal = goals.first().cloned();
    let mut errors = Vec::new();

    // --- Counter: the run's own record ---
    //
    // Only counters whose **agency is determined**. A bare `tool_errors` is
    // not one of those: a failed call may be a wrong argument (mine), an MCP
    // server (another's) or a full disk (the world's).
    //
    // Three counters are deliberately absent because they are the harness
    // *working*: `tool_denied` and `blocked_sends` are the approver and the
    // interlock doing their jobs — the same rule that keeps a denial out of
    // the failure count — and `context_overflows` is a recovery that
    // succeeded. Counting any of them would make a well-defended run look like
    // a bad one.
    match stats.stop_cause {
        Some(crate::agent::StopCause::Loop) => errors.push(GoalError {
            related: Vec::new(),
            goal: goal.clone(),
            channel: Channel::Counter,
            sign: -1.0,
            agency: Agency::Own,
            visible: false,
            controllable: None,
            cite: Cite::Counter("stop_cause".into()),
        }),
        Some(crate::agent::StopCause::NoOutput) => errors.push(GoalError {
            related: Vec::new(),
            goal: goal.clone(),
            channel: Channel::Counter,
            sign: -1.0,
            agency: Agency::Own,
            visible: false,
            controllable: None,
            cite: Cite::Counter("stop_cause".into()),
        }),
        // The owner set the ceiling. Only a probe can tell if the run could have fit.
        Some(
            crate::agent::StopCause::MaxTurns
            | crate::agent::StopCause::Truncated
            | crate::agent::StopCause::OutputTokenBudget
            | crate::agent::StopCause::CostBudget,
        ) => errors.push(GoalError {
            related: Vec::new(),
            goal: goal.clone(),
            channel: Channel::Counter,
            sign: -0.5,
            agency: Agency::Owner,
            visible: false,
            controllable: None,
            cite: Cite::Counter("stop_cause".into()),
        }),
        // The cancellations are **not** counter errors. `Parked` is the
        // mechanism working; `Shutdown` is nobody's verdict — the process or
        // a wall-clock limit ended a run that may have been fine; and the
        // older `Interrupted` is unknown-which and reads as none of them
        // (`docs/APPRAISAL-RESEARCH.md` §3.3). `Stopped` *is* the owner's
        // verdict, and it is read below on the intervention channel from
        // `records.stops`, per run and placed among the messages, rather
        // than here off the folded stop cause — which is the *last* run's
        // and would miss every stop the owner re-prompted past.
        _ => {}
    }

    // The model stopped of its own accord with its last call failed and
    // answered as though it had not — the silent failure the eval rig grades.
    if stats.ended_on_failed_call {
        errors.push(GoalError {
            related: Vec::new(),
            goal: goal.clone(),
            channel: Channel::Counter,
            sign: -1.0,
            agency: Agency::Own,
            visible: false,
            controllable: None,
            cite: Cite::Counter("ended_on_failed_call".into()),
        });
    }

    // A declared check that did not pass: the step said what would be true
    // and the harness found it false. The first structural discrepancy
    // between a prediction and its outcome (`docs/APPRAISAL-RESEARCH.md`
    // §3.7), and `Own` without a guess — the model wrote both the claim and
    // the test. Absent is not zero, as for every `Option` counter here.
    if let (Some(declared), Some(passed)) = (stats.checks_declared, stats.checks_passed) {
        if declared > passed {
            errors.push(GoalError {
                related: Vec::new(),
                goal: goal.clone(),
                channel: Channel::Counter,
                sign: -1.0,
                agency: Agency::Own,
                visible: false,
                controllable: None,
                cite: Cite::Counter("checks_passed".into()),
            });
        }
    }

    // One error per episode, including episodes spanning the change.
    // Older runs recorded each crossing as a notice. Cite the actual
    // evidence and never charge for both counters.
    let stall = if stats.boredom_rungs.is_some_and(|r| r.count > 0) {
        Some("boredom_rungs")
    } else if stats.boredom_notices.is_some_and(|n| n > 0) {
        Some("boredom_notices")
    } else {
        None
    };
    if let Some(counter) = stall {
        errors.push(GoalError {
            related: Vec::new(),
            goal: goal.clone(),
            channel: Channel::Counter,
            sign: -0.5,
            agency: Agency::Own,
            visible: false,
            controllable: None,
            cite: Cite::Counter(counter.into()),
        });
    }

    // --- Intervention: a person stepped in ---
    //
    // `Agency::Owner` on the design's own example — *the owner denied/edited*.
    // Not `Own`, because whether the work was wrong or the owner simply wanted
    // something else is a judgement, and **nothing here can make it**. That is
    // a statement about this function, not about the world: it is a pure
    // function of on-disk records, and the question needs a replay. See
    // [`apply_probe`], which is what licenses moving it.
    //
    // `Followup` is excluded, on `counterfactual.rs`'s own precedent: it
    // declines to grade a followup at all, because there is no counterfactual
    // in a later turn — a second question in a chat is not a correction, and
    // `extract_interventions` mines one for *any* later user turn following a
    // non-empty answer. Measured at 86% of this corpus's interventions. A
    // `-1.0` here has no such gate, so an ordinary multi-turn conversation
    // read a run that went well as a run that went badly, once per turn — the
    // channel this rung exists to measure would have dominated on a signal
    // with no ground truth behind it. `Steer` and `Denial` keep their sign:
    // both are the owner unambiguously stepping in mid-run, which is what
    // `Agency::Owner` states.
    for i in interventions {
        if i.trigger == crate::learning::Trigger::Followup {
            continue;
        }
        errors.push(GoalError {
            related: Vec::new(),
            goal: goal.clone(),
            channel: Channel::Intervention,
            sign: -1.0,
            agency: Agency::Owner,
            visible: false,
            controllable: None,
            cite: Cite::Turn(i.at),
        });
    }

    // --- Intervention, from the stop cause: a person stopped the run ---
    //
    // §3.3's two channels, both `Agency::Owner` and both signed like a steer:
    // **stopped and re-prompted in the same session** is a redirect, cited at
    // the re-prompt; **stopped and never resumed** is the abandonment signal
    // the dialogue-feedback literature ranks highest (§6.2), cited at the
    // stop. A run that ended on a parked question, a shutdown, or the
    // unknown-which `Interrupted` is not here: `stops_of` admits only
    // `Stopped`.
    //
    // **Counted once.** A re-prompt pushed as its own message is the
    // `Followup` the loop above skips, so the stop is its only reading. A
    // re-prompt *folded* into the trailing tool-result message — the common
    // shape, see `stops_of` — is a `Steer` the loop above already signed at
    // that very index, so the stop yields to it: same owner act, one error,
    // and the probe (which joins on `Cite::Turn`) sees one thing to probe
    // (found on review). And two *stops* that resolve to one re-prompt —
    // a delegated run stopped, resumed by the harness with no owner turn
    // between, stopped again — are one owner act too, so the set grows as
    // stops are signed rather than being fixed from the interventions
    // (found on review, second pass).
    let mut signed_at: std::collections::BTreeSet<usize> = interventions
        .iter()
        .filter(|i| i.trigger != crate::learning::Trigger::Followup)
        .map(|i| i.at)
        .collect();
    for s in records.stops {
        let cite = s.resumed_at.unwrap_or(s.at.saturating_sub(1));
        if !signed_at.insert(cite) {
            continue;
        }
        errors.push(GoalError {
            related: Vec::new(),
            goal: goal.clone(),
            channel: Channel::Intervention,
            sign: -1.0,
            agency: Agency::Owner,
            visible: false,
            controllable: None,
            cite: Cite::Turn(cite),
        });
    }

    // --- Edit: what the owner did with a draft written in their name ---
    for item in records.drafts {
        // `writing_outcome` already decides `sent` vs `sent-and-edited` vs
        // "says nothing about drafting" — including a publish, on
        // `mineable_as_writing`'s reasoning that its arguments are a path
        // and reading bookkeeping as a judgement of the work is the mistake
        // that rule exists to name. Reusing it rather than re-deriving the
        // same split from `status`/`edited()` is what keeps a third status
        // or a third `OutboxKind` from teaching only one of the two places
        // that reason about it.
        // Uninterpretable owner evidence cannot fall back to a positive drafting verdict.
        if item.outcomes.iter().any(|o| o.known().is_none())
            || item.predictions.iter().any(|p| p.known().is_none())
        {
            continue;
        }
        // A later owner's verdict replaces the drafting verdict for this incident.
        // Never turn several reports of one message into several errors or rewards.
        let observed = item.active_outcomes().into_iter().find_map(|o| {
            use crate::anticipation::{Resolution, Verdict};
            let p = item
                .predictions
                .iter()
                .filter_map(|p| p.known())
                .find(|p| p.id == o.observation.prediction_id)?;
            if item.prediction_resolution(p) != Resolution::Observed
                || matches!(o.observation.verdict, Verdict::NoIssue | Verdict::Withdrawn)
            {
                return None;
            }
            Some((o, p))
        });
        if let Some((o, p)) = observed {
            let own = o.observation.attributable_to_mecha
                && item.author() == crate::outbox::Author::Model
                && item.args == item.args_before;
            errors.push(GoalError {
                related: Vec::new(),
                goal: p
                    .evidence
                    .goal
                    .clone()
                    .filter(|g| match g {
                        GoalRef::Charter(id) => {
                            records.charter.is_some_and(|c| c.rank_of(id).is_some())
                        }
                        _ => true,
                    })
                    .or_else(|| goal.clone()),
                channel: Channel::Commitment,
                sign: -1.0,
                agency: if own { Agency::Own } else { Agency::Owner },
                visible: own && o.observation.verdict == crate::anticipation::Verdict::ErrorExposed,
                controllable: None,
                cite: Cite::Outcome {
                    draft: item.id.clone(),
                    event: o.id.clone(),
                    verdict: o.observation.verdict,
                },
            });
            continue;
        }
        let (sign, agency) = match (item.writing_outcome(), item.status.as_str()) {
            // **The one signal in this system that says something went well.**
            // Recorded since the outbox existed; positive, and it is the reason
            // this record is signed at all.
            //
            // Only when the owner released it (R16a's ruling D3 carried to
            // releases): a run's shell that approves its own draft unchanged
            // earns nothing, and a release from before the stamp counts as
            // neither verdict — fail closed.
            (Some(crate::outbox::WritingOutcome::SentUnchanged), _)
                if item.owners_unchanged_release() =>
            {
                (1.0, Agency::Own)
            }
            (Some(crate::outbox::WritingOutcome::SentUnchanged), _) => continue,
            (Some(crate::outbox::WritingOutcome::SentReaddressed), _) => continue,
            // The edited and rejected verdicts, by the same rule going
            // forward (ruling 2A→C, `OutboxItem::drafting_verdict_signs`):
            // the owner's stamped act signs, a stamped act that is not the
            // owner's signs nothing, one from before the stamps keeps its sign.
            (Some(crate::outbox::WritingOutcome::SentEdited), _)
                if !item.drafting_verdict_signs() =>
            {
                continue
            }
            (Some(crate::outbox::WritingOutcome::SentEdited), _) => (-1.0, Agency::Owner),
            (None, "rejected")
                if item.kind == crate::outbox::OutboxKind::Message
                    && !item.drafting_verdict_signs() =>
            {
                continue
            }
            // `writing_outcome` returns `None` for a rejected item too (it
            // never went out), so the message-only guard is this arm's to
            // keep — a rejected publish is still bookkeeping, not a
            // judgement of prose.
            (None, "rejected") if item.kind == crate::outbox::OutboxKind::Message => {
                (-1.0, Agency::Owner)
            }
            // Still pending: the owner has not said anything yet, and reading
            // silence as either answer is what a queue nobody has reached
            // would turn into a verdict.
            (None, _) => continue,
        };
        errors.push(GoalError {
            related: Vec::new(),
            goal: goal.clone(),
            channel: Channel::Edit,
            sign,
            agency,
            // Exposure means *mecha's* mistake reached somebody, not merely
            // that a message went out. `item.status == "sent"` is true for
            // `SentEdited` too, which reported the owner's own catch as an
            // exposure error — a draft they rewrote in `$EDITOR` sends their
            // words. Only `SentUnchanged` is mecha's text reaching a third party.
            visible: item.writing_outcome() == Some(crate::outbox::WritingOutcome::SentUnchanged),
            controllable: None,
            cite: Cite::Draft(item.id.clone()),
        });
    }

    // --- Intervention, judged: a follow-up the reflector read as a correction ---
    //
    // `extract_interventions`'s raw `Followup` is skipped above because a
    // later user turn is usually just the next question. The reflector has
    // already decided, per session, which follow-ups were the owner
    // correcting the run, and recorded its verdict with provenance — a
    // judged verdict with the same standing `apply_probe` gives the
    // replay's. Admitted on the gate below — clean provenance, the
    // learning loop's own question — and nothing wider; the rule is stated
    // once, there, so this header cannot drift from it (an earlier draft
    // of this sentence described a wider gate the code never kept). The
    // owner's later drop or edit of the lesson does not move it (R16g,
    // below).
    for r in records.reflexions {
        if r.session_id != session_id || r.trigger != crate::learning::Trigger::Followup.as_str() {
            continue;
        }
        // `provenance_as_mined()`, not the stored field: a record written
        // before `is_harness_voice` existed carries `clean` for a nudge
        // mecha wrote itself (two are on disk). **Clean only — stricter than
        // `learnable()`, which carries a triage-domain exemption this arm
        // deliberately does not; by the owner's ruling.** An appraisal never
        // rides a prompt, so a wider gate was arguable; but a reflection
        // written from a tainted session is already recorded *clean* by
        // construction, because the reflector was handed the owner's turns
        // alone (`evidence_for_taint`), so a "not derived, and owner-turns
        // evidence" clause admitted nothing the live path writes and left
        // provenance's two consumers disagreeing on a rule with no row to
        // apply to. One function, one answer, measured at 15 of 22 on the
        // live store under either spelling.
        //
        // **As mined, not as curated** (R16g, ruled 2026-09-24: dropping or
        // editing a reflection is a verdict on the *reflector*, never a
        // run's score). This arm used to skip a dropped reflection and
        // admit an owner-edited one through `provenance()`'s edit
        // promotion, so the owner's curation of a lesson moved the sign
        // of the run the lesson came from. The follow-up was a correction
        // or it was not, whatever the owner later made of the lesson drawn
        // from it; the drop and the edit are counted against the reflector
        // in `curation::Tally` instead, and `learnable()` still keeps a
        // dropped lesson out of every rule.
        if r.provenance_as_mined() != crate::learning::Origin::Clean {
            continue;
        }
        errors.push(GoalError {
            related: Vec::new(),
            goal: goal.clone(),
            channel: Channel::Intervention,
            sign: -1.0,
            agency: Agency::Owner,
            visible: false,
            controllable: None,
            cite: Cite::Reflexion(r.id.clone()),
        });
    }

    // --- Commitment: a question this session put to the owner ---
    //
    // Answered, and the session then finished of its own accord: asking
    // was the right call and the work completed — the positive §5.2 named
    // beside the draft channel. Abandoned is the owner declining to answer,
    // a recorded verdict like a rejected draft. Open says nothing yet.
    for q in records.questions {
        if q.session_id != session_id {
            continue;
        }
        // `stop_cause` is the folded episode's, which `RunStats::merge` takes
        // from the *last* run — the right run for "did the resumed work
        // finish", since the answer arrives as a later run by construction:
        // `ParkingAsker::ask_in` cancels the run when the park lands, so the
        // asking run records `Interrupted`, and a question answered but
        // never resumed signs nothing here until a later run in the session
        // actually finishes (load-bearing, and named on review).
        // Dismissed is the owner's same act under its newer word, and the
        // only close without an answer the web offers.
        let (sign, agency) = match q.status.as_str() {
            crate::questions::ANSWERED
                if stats.stop_cause == Some(crate::agent::StopCause::Completed) =>
            {
                (0.5, Agency::Own)
            }
            _ if q.closed_unanswered() => (-0.5, Agency::Owner),
            _ => continue,
        };
        errors.push(GoalError {
            related: Vec::new(),
            goal: goal.clone(),
            channel: Channel::Commitment,
            sign,
            agency,
            visible: false,
            controllable: None,
            cite: Cite::Question(q.id.clone()),
        });
    }

    // --- Commitment: a front-door request this session triaged ---
    //
    // A request that produced a draft is the draft channel's: sent is its
    // positive, rejected is its `-1.0`, and a closed request whose reply
    // the owner rejected must not sign a second time for the one action
    // (found on review — the first cut keyed on *sent* and double-counted
    // a rejection). What the draft channel cannot see is a request the
    // owner closed by hand that the triage never answered at all: no draft
    // staged for it, and the owner's closing it is the verdict. `answered`
    // and every open state say nothing here.
    // Unknown drafts: the arm's whole question ("was anything drafted for
    // it?") cannot be answered, so it asks nothing — stated once, at the
    // arm's boundary.
    let requests: &[crate::frontdoor::Record] = if records.outbox_unreadable {
        &[]
    } else {
        records.requests
    };
    for req in requests {
        if req.triage_session.as_deref() != Some(session_id)
            || req.state != crate::frontdoor::CLOSED
        {
            continue;
        }
        // A booking or the withdrawal that cancels it is never the owner's
        // verdict. `settle_bookings` is the first thing in this codebase that
        // writes `closed` with nobody deciding — two rows per cancellation —
        // and signing -0.5 against whichever session happened to have triaged
        // the booking earlier charges a person for a visitor's change of
        // plans. `backlog::frontdoor_given_up` carries the same exclusion for
        // the same reason.
        if req.booking().is_some() || req.cancellation().is_some() {
            continue;
        }
        // Any draft this session staged for the request, whatever became
        // of it, hands the request to the draft channel.
        let something_drafted = records.drafts.iter().any(|d| req.outbox.contains(&d.id));
        if something_drafted {
            continue;
        }
        // Known and accepted: the join depends on the answering draft still
        // being in the outbox when the owner closes the request. A draft the
        // sweep removed first would read as nothing sent. Reconcile moves a
        // request answered by a released draft to `answered`, not `closed`,
        // so the case is not reachable through the paths that exist today;
        // if a `closed` request can ever carry a swept, sent draft this arm
        // over-signs by `-0.5` and should read the sweep's ledger instead.
        // The same shape one step over: a re-triage overwrites
        // `triage_session` while `outbox` accumulates, so a request whose
        // sent draft belongs to an *earlier* triage session joins against
        // the later session's drafts — equally unreachable today, since the
        // sent draft routes the request to `answered` first.
        errors.push(GoalError {
            related: Vec::new(),
            goal: goal.clone(),
            channel: Channel::Commitment,
            sign: -0.5,
            agency: Agency::Owner,
            visible: false,
            controllable: None,
            cite: Cite::Request(req.seq),
        });
    }

    // --- Commitment: the owner closed or reopened a board task this session worked ---
    //
    // 1b's closure record (`closure.rs`), read back — before it, a closure
    // was printed at `tasks set` and gone (R15/R16). A `done` closure is the
    // owner accepting the work: `+0.5`, owner agency, the very error
    // `note_task_closure` adds at the closure moment and with the same
    // cite, so a reading taken then and one taken now agree. `dropped` is
    // its zero-signed twin. **A reopen of a `done` closure is `-1.0` on the
    // session that closed it, at any age, and withdraws that closure's
    // `+0.5`** (ruled 2026-09-24): the completion was wrong, and a success
    // the owner took back is not a success. Owner agency, like an edit:
    // whether the work was wrong or the owner's want moved is the probe's
    // question, not this function's. A reopen of a `dropped` closure takes
    // back a zero and signs nothing — the task was never called done.
    //
    // The session is the closure's own `sessions` (the board row's session
    // when the move was made), joined to the reopen by `undoes`. A reopen
    // with no recorded closure to undo — the task was closed before 1b's
    // record existed, and "any age" is the ruling — signs on the sessions
    // the reopen record itself names when it moved the task *from* `done`:
    // the same board row's session, the one whose work the lost closure
    // accepted; there is no stored `+0.5` to withdraw.
    for c in records.closures {
        if c.actor == crate::closure::Actor::Harness {
            continue;
        }
        if !c.sessions.iter().any(|s| s == session_id) {
            continue;
        }
        let reopened = |close_id: &str| {
            records.closures.iter().find(|r| {
                r.kind == crate::closure::Move::Reopen && r.undoes.as_deref() == Some(close_id)
            })
        };
        match c.kind {
            crate::closure::Move::Close => {
                let done = c.to == "done";
                match reopened(&c.id) {
                    Some(r) if done => errors.push(task_reopen_error(&c.task, &r.id)),
                    Some(_) => {}
                    None => errors.push(GoalError {
                        goal: Some(GoalRef::Task(c.task.clone())),
                        related: Vec::new(),
                        channel: Channel::Commitment,
                        sign: if done { 0.5 } else { 0.0 },
                        agency: Agency::Owner,
                        visible: false,
                        controllable: None,
                        cite: Cite::TaskClosure {
                            task: c.task.clone(),
                            status: c.to.clone(),
                        },
                    }),
                }
            }
            crate::closure::Move::Reopen
                if c.undoes.is_none() && c.from.as_deref() == Some("done") =>
            {
                errors.push(task_reopen_error(&c.task, &c.id));
            }
            crate::closure::Move::Reopen | crate::closure::Move::Unknown => {}
        }
    }

    // --- Commitment: the owner's acts on a workflow that tracked this session ---
    //
    // R16b–e, read off the workflow's own record: `workflow close` is the
    // owner accepting the work (`+0.5`, owner agency, like a task closure);
    // `workflow cancel` is the work abandoned (`-0.5`, owner agency, like an
    // abandoned question); a `workflow reopen` of a close is the task-reopen
    // ruling one store over (`-1.0` on the closing session, any age, the
    // close's `+0.5` withdrawn), and a reopen of a cancel takes the
    // abandonment back and signs nothing. `Workflow::owner_dispositions`
    // decides which session each act was about; one it cannot name is not
    // guessed at.
    //
    // **A failed verify is `-1.0`, mecha's agency** (R16e), once per
    // workflow and session however often the owner re-checks — for an
    // `artifact_contains` check only. A failed `delivered` check is a draft
    // still pending or rejected, and the draft channel already signs the
    // owner's verdict on it; signing the check too would charge one act
    // twice (R16a's rule). An unknown check is a newer build's and says
    // nothing here. A passing verify is evidence for the certificate and
    // signs nothing.
    for w in records.workflows {
        let goal_of = || {
            w.task_id
                .as_ref()
                .map(|t| GoalRef::Task(t.clone()))
                .or_else(|| goal.clone())
        };
        let cite = |act| Cite::Workflow {
            workflow: w.id.clone(),
            act,
        };
        for d in w.owner_dispositions() {
            if d.session.as_deref() != Some(session_id) {
                continue;
            }
            let (sign, act) = match (d.kind, d.reopened_at.is_some()) {
                (crate::workflow::Disposition::Closed, false) => (0.5, WorkflowAct::Closed),
                (crate::workflow::Disposition::Closed, true) => (-1.0, WorkflowAct::Reopened),
                (crate::workflow::Disposition::Cancelled, false) => (-0.5, WorkflowAct::Cancelled),
                (crate::workflow::Disposition::Cancelled, true) => continue,
            };
            errors.push(GoalError {
                goal: goal_of(),
                related: Vec::new(),
                channel: Channel::Commitment,
                sign,
                agency: Agency::Owner,
                visible: false,
                controllable: None,
                cite: cite(act),
            });
        }
        let failed_here = w.verify_history.iter().any(|v| {
            v.session.as_deref() == Some(session_id)
                && v.failed
                    .iter()
                    .any(|c| matches!(c, crate::workflow::Check::ArtifactContains { .. }))
        });
        if failed_here {
            errors.push(GoalError {
                goal: goal_of(),
                related: Vec::new(),
                channel: Channel::Commitment,
                sign: -1.0,
                agency: Agency::Own,
                visible: false,
                controllable: None,
                cite: cite(WorkflowAct::VerifyFailed),
            });
        }
    }

    // Global queue changes are context, not evidence that this run cleared
    // anything. Item-local draft/question/request records above carry credit.

    // --- Attribution: the charter line whose sensor watches what this run touched ---
    //
    // §11.1's producer for the charter reference on an ordinary run: a run
    // whose own trace released a draft, parked a question or triaged a
    // request is attributed, after the fact, to the highest-ranked line
    // with a sensor on that store — with no `serves:` and no plan. Only
    // where the run named no goal of its own: a delegated task run's
    // errors stay against its task, because the closure appraisal reads
    // them by that goal. A line so attributed goes on the error and into
    // `attributed`, never into `goals`: `goals` is what the run *named*,
    // and the corpus readout counts the two apart so the `serves:` ask and
    // the attribution — the two producers this sprint ships — each stay
    // measurable. Check each error separately to preserve event-specific goals.
    let mut attributed: Vec<GoalRef> = Vec::new();
    if let Some(charter) = records.charter {
        for e in &mut errors {
            let kinds = sensor_kinds_for(&e.cite);
            if let Some(line) = charter.line_for_sensor(kinds) {
                let goal = GoalRef::Charter(line.id.clone());
                if !attributed.contains(&goal) {
                    attributed.push(goal.clone());
                }
                if e.goal.is_none() {
                    e.goal = Some(goal);
                } else if e.goal.as_ref() != Some(&goal) {
                    e.related.push(goal);
                }
            }
        }
    }

    Appraisal {
        id: session_id.to_string(),
        session_id: session_id.to_string(),
        goals,
        attributed,
        state: stats.homeostat.clone(),
        errors,
        origin: crate::learning::classify_origin(end_taint),
        taint: stats.taint,
        created_at,
        partial: records.short() || unsupported_evidence,
    }
}

/// The owner reopening a task a closure had accepted as done — `-1.0`,
/// owner agency, against the task (R16).
fn task_reopen_error(task: &str, reopen: &str) -> GoalError {
    GoalError {
        goal: Some(GoalRef::Task(task.to_string())),
        related: Vec::new(),
        channel: Channel::Commitment,
        sign: -1.0,
        agency: Agency::Owner,
        visible: false,
        controllable: None,
        cite: Cite::TaskReopen {
            task: task.to_string(),
            reopen: reopen.to_string(),
        },
    }
}

/// One session's transcript and its own outbox items, assembled the way
/// `mecha sessions appraise` and `mecha distill`'s episode tagging both need
/// it built. Extracted so there is one definition of the assembly rather than
/// two that can drift — the same rule `Session::read`'s own doc names for the
/// three-reads-of-one-file mistake, one level up.
pub struct SessionAppraisal {
    pub appraisal: Appraisal,
    /// Handed back so a caller wanting the paid probe pass (§5.3) does not
    /// have to walk the transcript a second time for them.
    pub interventions: Vec<crate::learning::Intervention>,
}

/// Build one session's [`Appraisal`], or `None` when there is nothing to
/// appraise — no outcome recorded yet (`Session::read`'s `episode: None`,
/// which includes a transcript predating the sensor) or the file could not be
/// read at all. The caller decides whether either is worth reporting; this
/// function only says whether there was something to build.
///
/// `goal` overrides the transcript's own `serves:` line when the caller
/// already knows the goal authoritatively — a delegated task run's own
/// board id, say. Without one, an older run that predates `serves:`, or one
/// that simply forgot to name it, appraises as goal-less even when the
/// caller could have said otherwise; a caller that already knows must not be
/// at that model's mercy. `None` falls back to the transcript's own
/// `TodoTool::plan_from_transcript`, which is what every caller wants that
/// has no independent source of truth for it — `mecha distill`'s episode
/// tagging, in particular, has nothing else to go on.
pub fn for_session(
    path: &std::path::Path,
    session_id: &str,
    created_at: String,
    records: SessionRecords<'_>,
    goal: Option<GoalRef>,
) -> Option<SessionAppraisal> {
    let transcript = crate::session::Session::read(path).ok()?;
    for_transcript(&transcript, session_id, created_at, records, goal)
}

/// A run a person stopped, placed among the messages: `at` is the message
/// count when its outcome was written (so the run's last turn is `at - 1`),
/// and `resumed_at` the index of the owner's next prompt in the same
/// session, when there was one. Two readings, both the owner's
/// (`docs/APPRAISAL-RESEARCH.md` §3.3): resumed is a redirect, not resumed
/// is an abandonment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stop {
    pub at: usize,
    pub resumed_at: Option<usize>,
}

/// The stops in a transcript, from its per-run outcomes and their positions
/// (`Transcript::outcomes` / `outcome_positions`). Only `StopCause::Stopped`
/// qualifies: `Parked` is the mechanism working, `Shutdown` is nobody's
/// verdict, and the older `Interrupted` is unknown-which and admitted as
/// none of them. A stop whose position is `None` — recorded before a
/// summarising compaction — is skipped rather than placed by guess.
///
/// **Where the re-prompt is.** The common stop lands during a tool call:
/// the loop checks its token at the top of the turn, *after* the tool
/// results were appended, so the transcript ends on a user message of
/// results, and every front-end's next prompt is *folded into that
/// message* (`agent::append_user_text`) rather than pushed after it. So
/// the fold target, `at - 1`, is looked at first: owner text there is the
/// re-prompt. Otherwise the re-prompt is the first user message at or
/// after `at` with text of the owner's — harness voice (a nudge, a boredom
/// notice, a delivery header) is skipped the way `extract_interventions`
/// skips it, or the harness's own words would read as the owner coming
/// back (found on review, both halves).
pub fn stops_of(
    outcomes: &[crate::session::RunStats],
    positions: &[Option<usize>],
    messages: &[crate::message::Message],
) -> Vec<Stop> {
    outcomes
        .iter()
        .zip(positions)
        .filter(|(o, _)| o.stop_cause == Some(crate::agent::StopCause::Stopped))
        .filter_map(|(_, at)| *at)
        .map(|at| {
            let folded = at
                .checked_sub(1)
                .and_then(|i| messages.get(i))
                .is_some_and(|m| {
                    m.role == crate::message::Role::User
                        && m.content
                            .iter()
                            .any(|b| matches!(b, crate::message::Block::ToolResult { .. }))
                        && owner_text(m)
                });
            let resumed_at = if folded {
                Some(at - 1)
            } else {
                messages
                    .iter()
                    .enumerate()
                    .skip(at)
                    .find(|(_, m)| m.role == crate::message::Role::User && owner_text(m))
                    .map(|(i, _)| i)
            };
            Stop { at, resumed_at }
        })
        .collect()
}

/// Does this message carry text a person typed — any text block that is not
/// the harness's own voice?
fn owner_text(m: &crate::message::Message) -> bool {
    m.content.iter().any(|b| match b {
        crate::message::Block::Text { text } => {
            !text.trim().is_empty() && !crate::agent::is_harness_voice(text)
        }
        _ => false,
    })
}

/// The session-level appraisal can use a single historical charter only
/// when it covers the whole evidence interval. Applying the latest revision
/// to older events would silently change their attribution.
fn recorded_appraisal_charter(
    transcript: &crate::session::Transcript,
) -> anyhow::Result<Option<crate::charter::Charter>> {
    use anyhow::Context as _;

    let state = &transcript.convo.goal_context;
    let decisions = state.decisions();
    anyhow::ensure!(
        transcript.goal_context_covers_initial_run()
            && !state.has_cleared()
            && decisions.iter().filter(|d| d.run_start()).count() == transcript.outcomes.len(),
        "appraisal does not have dynamic goal coverage for every run"
    );
    let mut charters = decisions.iter().map(|d| {
        state
            .version(d.version())
            .map(crate::goal_context::ContextVersion::charter)
            .context("appraisal decision has no goal context version")
    });
    let charter = charters
        .next()
        .context("appraisal has no dynamic goal decision")??;
    for recorded in charters {
        anyhow::ensure!(
            recorded?.source_digest() == charter.source_digest(),
            "appraisal spans more than one charter source"
        );
    }
    charter.parsed()
}

/// Resolve the charter for a transcript's appraisal. Legacy transcripts use
/// the caller's live charter. A versioned transcript uses only its recorded
/// source and marks attribution partial when coverage is ambiguous.
pub fn charter_for_transcript<'a>(
    transcript: &crate::session::Transcript,
    live: Option<&'a crate::charter::Charter>,
    live_unreadable: bool,
) -> (Option<std::borrow::Cow<'a, crate::charter::Charter>>, bool) {
    use std::borrow::Cow;

    if transcript.has_dynamic_goal_context() {
        match recorded_appraisal_charter(transcript) {
            Ok(charter) => (charter.map(Cow::Owned), false),
            Err(_) => (None, true),
        }
    } else {
        (live.map(Cow::Borrowed), live_unreadable)
    }
}

/// The same, for a caller that already read the transcript — `mecha
/// distill`, which needs the messages again afterwards to render the
/// distillation, used to pay four complete read-and-parse passes per session
/// because this seam did not exist (`Session::load`, `Session::
/// taint_timeline`, then [`for_session`]'s own read and its *second*
/// timeline read). One `Session::read` now carries everything this needs,
/// including the positioned taint timeline.
pub fn for_transcript(
    transcript: &crate::session::Transcript,
    session_id: &str,
    created_at: String,
    records: SessionRecords<'_>,
    goal: Option<GoalRef>,
) -> Option<SessionAppraisal> {
    let stats = transcript.episode.as_ref()?;
    let messages = &transcript.convo.messages;
    let interventions = crate::learning::extract_interventions(messages);
    let stops = stops_of(
        &transcript.outcomes,
        &transcript.outcome_positions,
        messages,
    );
    let (charter, charter_unreadable) =
        charter_for_transcript(transcript, records.charter, records.charter_unreadable);
    let records = SessionRecords {
        stops: &stops,
        charter: charter.as_deref(),
        charter_unreadable,
        ..records
    };
    // Without a goal, `of_session` never has one to attribute anything to —
    // see the matching comment in `mecha sessions appraise` for why an
    // absent goal is recorded rather than guessed.
    // Two producers of a named goal, the plan's first: `serves:` on the
    // plan is what the run said the *work* was for, and the goal a run put
    // to the owner on `ask_user` (§17.7 item 3) is what it said when it
    // asked — the same claim in the run's own words either way, and never
    // the owner's answer, which is prose no reader here interprets. The last
    // hypothesis asked wins over an earlier one, as a later plan would.
    //
    // Both producers are the model's, so only kinds a plan can name are
    // taken from them: a `trigger:` or `request:` pointer is the harness's
    // seed alone, and one a model wrote — before the tools refused it, or
    // in a record written since — is a guessable slug that `distill` would
    // resolve and cross whole (review of #292).
    let fallback = goal.clone();
    let goal = goal
        .or_else(|| {
            crate::tool::todo::TodoTool::plan_from_transcript(messages)
                .and_then(|p| p.goal)
                .filter(GoalRef::a_plan_can_name)
        })
        .or_else(|| {
            crate::tool::ask::AskUserTool::goals_named(messages)
                .into_iter()
                .rev()
                .find_map(|h| h.serves.filter(GoalRef::a_plan_can_name))
        });
    let goals: Vec<_> = goal.into_iter().collect();
    let end_taint = transcript
        .taint_timeline
        .covering(messages.len().saturating_sub(1));
    let mut appraisal = of_session(
        session_id,
        stats,
        &goals,
        &interventions,
        records,
        end_taint,
        created_at,
    );
    attribute_events(&mut appraisal, messages, records, fallback.as_ref());
    Some(SessionAppraisal {
        appraisal,
        interventions,
    })
}

/// The plan or question named at this point, never a later plan's pointer.
pub fn goal_at(messages: &[crate::message::Message]) -> Option<GoalRef> {
    goal_timeline(messages).pop().flatten()
}

/// One forward walk. Only accepted writes change the goal; an unanswered
/// proposal and a rejected rewrite cannot reattribute an event.
fn goal_timeline(messages: &[crate::message::Message]) -> Vec<Option<GoalRef>> {
    use crate::message::{Block, Message};
    let mut pending = std::collections::HashMap::new();
    let mut current = None;
    let mut history = Vec::with_capacity(messages.len());
    for message in messages {
        // Compaction can carry the authoritative plan without its tool call.
        if message.tool_uses().is_empty() {
            if let Some(plan) =
                crate::tool::todo::TodoTool::plan_from_transcript(std::slice::from_ref(message))
            {
                current = plan.goal;
            }
        }
        for block in &message.content {
            match block {
                Block::ToolUse { id, name, .. } if name == "todo" || name == "ask_user" => {
                    pending.insert(id.clone(), block.clone());
                }
                Block::ToolResult {
                    tool_use_id,
                    is_error,
                    ..
                } => {
                    let Some(call) = pending.remove(tool_use_id) else {
                        continue;
                    };
                    if *is_error {
                        continue;
                    }
                    let is_plan = matches!(&call, Block::ToolUse {name,..} if name == "todo");
                    let pair = [
                        Message::assistant(vec![call]),
                        Message::tool_results(vec![block.clone()]),
                    ];
                    if is_plan {
                        if let Some(plan) = crate::tool::todo::TodoTool::plan_from_transcript(&pair)
                        {
                            current = plan.goal;
                        }
                    } else if let Some(goal) = crate::tool::ask::AskUserTool::goals_named(&pair)
                        .into_iter()
                        .find_map(|h| h.serves)
                    {
                        current = Some(goal);
                    }
                }
                _ => {}
            }
        }
        history.push(current.clone());
    }
    history
}

/// Bind item/turn evidence to the goal it actually concerned. `fallback` is
/// only a goal the caller knows independently (a delegated task), never the
/// session's final plan. Lost temporal evidence stays unknown.
pub fn attribute_events(
    appraisal: &mut Appraisal,
    messages: &[crate::message::Message],
    records: SessionRecords<'_>,
    fallback: Option<&GoalRef>,
) {
    let history = goal_timeline(messages);
    let mut named = Vec::new();
    for goal in history.iter().flatten() {
        if !named.contains(goal) {
            named.push(goal.clone());
        }
    }
    let aggregate_goal = if named.len() == 1 { named.pop() } else { None };
    let observations: Vec<_> = messages
        .iter()
        .filter_map(|m| m.planning.as_ref())
        .flat_map(|f| &f.steps)
        .collect();
    if observations
        .iter()
        .any(|s| s.verification == crate::planning::Verification::Failed)
    {
        appraisal
            .errors
            .retain(|e| e.cite != Cite::Counter("checks_passed".into()));
    }
    for step in observations.into_iter().filter(|s| s.mismatch()) {
        let cite = Cite::Step(format!(
            "{}:{}:{}",
            if step.verification == crate::planning::Verification::Failed {
                "check"
            } else if step.check_tampered {
                "tamper"
            } else {
                "forecast"
            },
            step.call_id.as_deref().unwrap_or("unknown"),
            step.step
        ));
        if appraisal.errors.iter().any(|e| e.cite == cite) {
            continue;
        }
        appraisal.errors.push(GoalError {
            related: Vec::new(),
            goal: step.goal.clone().or_else(|| fallback.cloned()),
            channel: Channel::Counter,
            sign: -0.5,
            agency: Agency::Own,
            visible: false,
            controllable: None,
            cite,
        });
    }
    for error in &mut appraisal.errors {
        let historical = match &error.cite {
            Cite::Turn(at) => Some(history.get(*at).cloned().flatten()),
            Cite::Draft(id) => Some(
                records
                    .drafts
                    .iter()
                    .find(|d| d.id == *id)
                    .and_then(|d| crate::outbox_source::serves_at_staging(d, messages)),
            ),
            Cite::Question(id) => Some(
                records
                    .questions
                    .iter()
                    .find(|q| q.id == *id)
                    .and_then(|q| q.goal.as_ref())
                    .and_then(|h| h.serves.clone()),
            ),
            // A reflection carries its own typed association; a final plan
            // is never a substitute for that evidence.
            Cite::Reflexion(id) => Some(
                records
                    .reflexions
                    .iter()
                    .find(|r| r.id == *id)
                    .and_then(|r| r.goals.first().cloned()),
            ),
            Cite::Request(_) => Some(None),
            Cite::Counter(_) | Cite::Setpoint(_) => Some(aggregate_goal.clone()),
            _ => None,
        };
        if let Some(historical) = historical {
            error.goal = historical.or_else(|| fallback.cloned());
        }
        if matches!(&error.goal, Some(GoalRef::Charter(id))
            if !records.charter.is_some_and(|c| c.rank_of(id).is_some()))
        {
            error.goal = None;
        }
        error.related.clear();
        if let Some(line) = records
            .charter
            .and_then(|c| c.line_for_sensor(sensor_kinds_for(&error.cite)))
        {
            let related = GoalRef::Charter(line.id.clone());
            if error.goal.is_none() {
                error.goal = Some(related.clone());
            } else if error.goal.as_ref() != Some(&related) {
                error.related.push(related.clone());
            }
            if !appraisal.attributed.contains(&related) {
                appraisal.attributed.push(related);
            }
        }
        // A closure knows the task's project from the board. It is a parent
        // only for that task, not for a different goal encountered mid-session.
        if error.goal.as_ref() == fallback && fallback.is_some() {
            for parent in appraisal
                .goals
                .iter()
                .filter(|g| matches!(g, GoalRef::Project(_)))
            {
                if !error.related.contains(parent) {
                    error.related.push(parent.clone());
                }
            }
        }
    }
}

/// What a counterfactual probe found about one intervention.
///
/// Restates the [`counterfactual::ProbeVerdict`] for [`apply_probe`].
///
/// [`counterfactual::ProbeVerdict`]: crate::counterfactual::ProbeVerdict
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Probe {
    /// Replayed without the intervention, the run went somewhere else. The
    /// steer was load-bearing.
    Mattered,
    /// Replayed without it, the run tracked the recording anyway. The steer
    /// changed nothing.
    Redundant,
    /// The replay departed before the probe point, so the question was never
    /// posed. Not evidence in either direction.
    Inconclusive,
}

/// Fold a probe's finding into the intervention error it was run for.
///
/// **This is the one thing allowed to move `agency`, and that is the whole
/// point of paying for a probe.** [`of_session`] assembles an intervention as
/// `Agency::Owner` because it cannot tell a correction of a wrong trajectory
/// from a change of the owner's mind — and the split between them is exactly
/// what a replay answers:
///
/// - **Mattered** — without the steer the run went elsewhere, so the
///   trajectory *was* wrong and the steer names the alternative that existed.
///   The error becomes `Own` with `controllable: true`.
/// - **Redundant** — the run tracked the recording without the steer, so it
///   was already going the right way. The owner still had to step in, which is
///   a real cost and stays a negative error, but nothing the agent did caused
///   it and nothing it could have done would have avoided it: `Owner` +
///   `controllable: false`.
/// - **Inconclusive** — nothing changes. `ProbeVerdict`'s own inconclusive arm
///   exists because a replay that diverged early never posed the question, and
///   an answer invented from a question nobody asked is worse than no answer.
///
/// **The magnitude is deliberately untouched.** A redundant steer is weaker
/// evidence of a goal error than a load-bearing one, and there is an argument
/// for shrinking its `sign` — but the multiplier would be a tuned constant
/// nobody has measured.
///
/// Applied to a built `Appraisal` rather than inside `of_session`, so that
/// function stays pure over on-disk records and a run with no probe budget
/// produces exactly what it produces today.
pub fn apply_probe(e: &mut GoalError, probe: Probe) {
    match probe {
        Probe::Mattered => {
            e.agency = Agency::Own;
            e.controllable = Some(true);
        }
        Probe::Redundant => {
            e.controllable = Some(false);
        }
        Probe::Inconclusive => {}
    }
}

// ─── The quarantined appraiser (§5.1): retired ──────────────────────────────
//
// Row 2a-3 (`APPRAISAL-WIRING-DESIGN.md` R25) retired the counts-only
// appraiser — `appraise_with_model` over `AppraiserEvidence`, run offline by
// `mecha sessions appraise --appraise`. It returned "nothing further" on 169
// of 169 sessions, and the counts it read are the text appraisal's input as
// signed errors (`distill::render_appraisal_inputs`). One informed
// interpretation per session replaced it: the distiller's follow-up turn,
// stored by `appraisal_store`. What it wrote — `Channel::Appraisal` and
// `Cite::Appraiser` — still loads and counts.

/// The wire name a `Serialize` enum already carries via `#[serde(rename_all =
/// "snake_case")]` — reused rather than a second naming, on `diagnose::
/// Evidence::of`'s own precedent for `StopCause`, and never `{:?}`: Debug and
/// serde agree on every one-word variant and silently diverge on the first
/// multi-word one (`Agency::Own` already renders `"self"`, a hand-written
/// rename).
///
/// Public because this had three spellings in reach of one CLI file
/// (`enum_key`, this, and an inline `trim_matches('"')` in `sessions
/// health`), and the inline copy degraded to an empty string where the
/// others said `"unknown"` — the kind of divergence a shared helper exists
/// to end. `"unknown"` on serialize failure, never `""`: a dash is never
/// zero, and an empty label reads as a blank cell rather than a fact about
/// the serializer.
pub fn enum_name<T: Serialize>(v: &T) -> String {
    serde_json::to_value(v)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_else(|| "unknown".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn err(sign: f32, agency: Agency) -> GoalError {
        GoalError {
            related: Vec::new(),
            goal: None,
            channel: Channel::Counter,
            sign,
            agency,
            visible: false,
            controllable: None,
            cite: Cite::Counter("tool_errors".into()),
        }
    }

    fn appraisal(errors: Vec<GoalError>) -> Appraisal {
        Appraisal {
            id: "a1".into(),
            session_id: "s1".into(),
            goals: Vec::new(),
            attributed: Vec::new(),
            state: None,
            errors,
            origin: crate::learning::Origin::Clean,
            taint: crate::agent::Taint::default(),
            created_at: "2026-08-27T00:00:00Z".into(),
            partial: false,
        }
    }

    /// An owner's caught-and-corrected draft does not establish exposure.
    #[test]
    fn ordinary_edits_and_counters_never_claim_an_escaped_error() {
        // These ordinary negatives are invisible: the owner's rewrite,
        // a rejected draft, every counter, a steer.
        let rewrote = draft("o1", "sent", true);
        let rejected = draft("o2", "rejected", false);
        let mut s = stats();
        s.stop_cause = Some(crate::agent::StopCause::Loop);
        s.ended_on_failed_call = true;
        s.boredom_notices = Some(2);
        let steer = crate::learning::Intervention {
            trigger: crate::learning::Trigger::Steer,
            context: String::new(),
            text: "no, the other file".into(),
            aftermath: String::new(),
            at: 4,
            tools_before: vec![],
            tools_after: vec![],
        };
        let a = built(&s, &[&rewrote, &rejected], &[steer]);
        assert!(a.errors.iter().any(|e| e.sign < 0.0), "fixture is vacuous");
        assert!(
            a.errors.iter().all(|e| !(e.visible && e.sign < 0.0)),
            "ordinary edits and counters cannot establish an escaped error: {:?}",
            a.errors
        );
    }

    // --- the assembler ---

    fn said(text: &str) -> crate::message::Message {
        crate::message::Message::assistant(vec![crate::message::Block::Text { text: text.into() }])
    }

    /// §3.3's first channel: a run the owner stopped and then re-prompted is
    /// a redirect, cited at the re-prompt, on the intervention channel with
    /// the owner's agency — and not counted twice, since the re-prompt is
    /// the follow-up the intervention loop skips.
    #[test]
    fn a_stopped_run_reprompted_is_the_owners_redirect_at_the_reprompt() {
        use crate::agent::StopCause;
        use crate::message::Message;
        let messages = vec![
            Message::user("do the thing"),
            said("starting…"),
            Message::user("no — the other thing"),
            said("done"),
        ];
        let mut stopped = stats();
        stopped.stop_cause = Some(StopCause::Stopped);
        let mut done = stats();
        done.stop_cause = Some(StopCause::Completed);
        // The first run ended after two messages; the second after four.
        let stops = stops_of(&[stopped, done.clone()], &[Some(2), Some(4)], &messages);
        assert_eq!(
            stops,
            vec![Stop {
                at: 2,
                resumed_at: Some(2)
            }]
        );

        let a = of_session(
            "s",
            &done,
            &[],
            &[],
            SessionRecords {
                stops: &stops,
                ..Default::default()
            },
            Some(crate::agent::Taint::default()),
            "t".into(),
        );
        let stop_errors: Vec<_> = a
            .errors
            .iter()
            .filter(|e| e.channel == Channel::Intervention)
            .collect();
        assert_eq!(stop_errors.len(), 1, "{:?}", a.errors);
        let e = stop_errors[0];
        assert_eq!(e.sign, -1.0);
        assert_eq!(e.agency, Agency::Owner);
        assert_eq!(e.cite, Cite::Turn(2), "cited at the re-prompt");
    }

    /// §3.3's second channel: stopped and never resumed is the abandonment
    /// signal, cited at the stop.
    #[test]
    fn a_stopped_run_never_resumed_is_an_abandonment_at_the_stop() {
        use crate::agent::StopCause;
        use crate::message::Message;
        let messages = vec![Message::user("do the thing"), said("starting…")];
        let mut stopped = stats();
        stopped.stop_cause = Some(StopCause::Stopped);
        let stops = stops_of(std::slice::from_ref(&stopped), &[Some(2)], &messages);
        assert_eq!(
            stops,
            vec![Stop {
                at: 2,
                resumed_at: None
            }]
        );
        let a = of_session(
            "s",
            &stopped,
            &[],
            &[],
            SessionRecords {
                stops: &stops,
                ..Default::default()
            },
            Some(crate::agent::Taint::default()),
            "t".into(),
        );
        let e = a
            .errors
            .iter()
            .find(|e| e.channel == Channel::Intervention)
            .expect("the abandonment is signed");
        assert_eq!(e.cite, Cite::Turn(1), "the run's last turn");
        assert_eq!(e.agency, Agency::Owner);
    }

    /// The other three cancellations sign nothing: a park is the mechanism
    /// working, a shutdown is nobody's verdict, and the older `Interrupted`
    /// is unknown-which and must not be read as any of them. Asserted
    /// through `stops_of` (which admits none) and through the counter arm
    /// (which signs none), so both doors are checked.
    #[test]
    fn parked_shutdown_and_legacy_interrupted_sign_nothing() {
        use crate::agent::StopCause;
        use crate::message::Message;
        let messages = vec![Message::user("go"), said("…")];
        for cause in [
            StopCause::Parked,
            StopCause::Shutdown,
            StopCause::Interrupted,
        ] {
            let mut s = stats();
            s.stop_cause = Some(cause);
            assert!(
                stops_of(std::slice::from_ref(&s), &[Some(2)], &messages).is_empty(),
                "{cause:?}"
            );
            let a = of_session(
                "s",
                &s,
                &[],
                &[],
                SessionRecords::default(),
                Some(crate::agent::Taint::default()),
                "t".into(),
            );
            assert!(
                a.errors.iter().all(|e| e.sign >= 0.0),
                "{cause:?} must sign no negative: {:?}",
                a.errors
            );
        }
    }

    /// The common stop shape (found on review): Ctrl-C during a tool call
    /// leaves the transcript ending on the tool results, and the owner's
    /// next prompt is *folded into that message*, where the extractor
    /// already files it as a `Steer`. The stop must find the re-prompt at
    /// `at - 1`, and `of_session` must count the owner's one act once —
    /// the steer's error, not a second stop error at the same index.
    #[test]
    fn a_stop_during_a_tool_call_finds_the_folded_reprompt_and_counts_once() {
        use crate::agent::StopCause;
        use crate::message::{Block, Message};
        let messages = vec![
            Message::user("do the thing"),
            Message::assistant(vec![Block::ToolUse {
                id: "t1".into(),
                name: "shell".into(),
                input: serde_json::json!({"command": "ls"}),
            }]),
            Message::tool_results(vec![
                Block::ToolResult {
                    tool_use_id: "t1".into(),
                    content: "a b c".into(),
                    is_error: false,
                },
                Block::text("no — the other thing"),
            ]),
            said("done"),
        ];
        let mut stopped = stats();
        stopped.stop_cause = Some(StopCause::Stopped);
        let stops = stops_of(std::slice::from_ref(&stopped), &[Some(3)], &messages);
        assert_eq!(
            stops,
            vec![Stop {
                at: 3,
                resumed_at: Some(2)
            }],
            "folded, at `at - 1`"
        );

        let interventions = crate::learning::extract_interventions(&messages);
        assert!(
            interventions
                .iter()
                .any(|i| i.trigger == crate::learning::Trigger::Steer && i.at == 2),
            "the extractor files the folded re-prompt as a steer: {interventions:?}"
        );
        let a = of_session(
            "s",
            &stopped,
            &[],
            &interventions,
            SessionRecords {
                stops: &stops,
                ..Default::default()
            },
            Some(crate::agent::Taint::default()),
            "t".into(),
        );
        let at_two: Vec<_> = a
            .errors
            .iter()
            .filter(|e| e.channel == Channel::Intervention && e.cite == Cite::Turn(2))
            .collect();
        assert_eq!(at_two.len(), 1, "one owner act, one error: {:?}", a.errors);
    }

    /// Two stops with no owner turn between them share one re-prompt and
    /// are one owner act: one error, not two (found on review, second
    /// pass) — the delegated-run shape, stopped, resumed by the harness
    /// under a delivery header, stopped again, then the owner types.
    #[test]
    fn two_stops_sharing_a_reprompt_sign_once() {
        use crate::agent::StopCause;
        use crate::message::Message;
        let messages = vec![
            Message::user("do the thing"),
            said("starting…"),
            Message::user(format!("{} someone", crate::mailbox::DELIVERY_STEM)),
            said("resumed…"),
            Message::user("enough — do the other thing"),
        ];
        let mut stopped = stats();
        stopped.stop_cause = Some(StopCause::Stopped);
        let stops = stops_of(
            &[stopped.clone(), stopped.clone()],
            &[Some(2), Some(4)],
            &messages,
        );
        assert_eq!(stops.len(), 2);
        assert!(stops.iter().all(|s| s.resumed_at == Some(4)), "{stops:?}");
        let a = of_session(
            "s",
            &stopped,
            &[],
            &[],
            SessionRecords {
                stops: &stops,
                ..Default::default()
            },
            Some(crate::agent::Taint::default()),
            "t".into(),
        );
        let at_four = a
            .errors
            .iter()
            .filter(|e| e.channel == Channel::Intervention && e.cite == Cite::Turn(4))
            .count();
        assert_eq!(at_four, 1, "{:?}", a.errors);
    }

    /// The harness's own words after a stop are not the owner coming back:
    /// a nudge pushed as user text is skipped, the way the extractor skips
    /// it, and the stop reads as an abandonment. And a stop recorded before
    /// a summarising compaction has no place and is skipped, never cited
    /// past the end of a list it was not recorded against.
    #[test]
    fn harness_voice_is_not_a_reprompt_and_an_unplaced_stop_is_skipped() {
        use crate::agent::StopCause;
        use crate::message::Message;
        let messages = vec![
            Message::user("go"),
            said("…"),
            Message::user(crate::agent::EMPTY_TURN_NUDGE),
        ];
        let mut stopped = stats();
        stopped.stop_cause = Some(StopCause::Stopped);
        assert_eq!(
            stops_of(std::slice::from_ref(&stopped), &[Some(2)], &messages),
            vec![Stop {
                at: 2,
                resumed_at: None
            }],
            "a nudge is the harness talking"
        );
        assert!(
            stops_of(std::slice::from_ref(&stopped), &[None], &messages).is_empty(),
            "no place, no stop"
        );
    }

    fn stats() -> crate::session::RunStats {
        crate::session::RunStats {
            boredom_notices: Some(0),
            ..Default::default()
        }
    }

    fn draft(id: &str, status: &str, edited: bool) -> crate::outbox::OutboxItem {
        let before = serde_json::json!({"body_markdown": "Dear Dirk,"});
        crate::outbox::OutboxItem {
            task_mail: None,
            mail_receipt: None,
            answering: None,
            predictions: Vec::new(),
            outcomes: Vec::new(),
            delivery_attempts: Vec::new(),
            output: None,
            author: Default::default(),
            filled_defaults: Vec::new(),
            id: id.into(),
            status: status.into(),
            tool: "mail_send".into(),
            kind: crate::outbox::OutboxKind::Message,
            args: if edited {
                serde_json::json!({"body_markdown": "Dear Dr Vermeulen,"})
            } else {
                before.clone()
            },
            call_id: None,
            args_before: before,
            summary: "a reply".into(),
            session_id: Some("s1".into()),
            workspace: None,
            taint: crate::agent::Taint::default(),
            created_at: "2026-08-27T00:00:00Z".into(),
            resolved_at: None,
            reason: None,
            edited_by: None,
            // The owner's own act, as every fixture here means it; the
            // other actors are `an_unchanged_release_is_the_owners_verdict_only_when_the_owner_released_it`.
            resolved_by: (status != "pending").then_some(crate::closure::Actor::Owner),
            error: None,
        }
    }

    fn built(
        stats: &crate::session::RunStats,
        drafts: &[&crate::outbox::OutboxItem],
        interventions: &[crate::learning::Intervention],
    ) -> Appraisal {
        of_session(
            "s1",
            stats,
            &[],
            interventions,
            SessionRecords {
                drafts,
                ..Default::default()
            },
            Some(stats.taint),
            "2026-08-27T00:00:00Z".into(),
        )
    }

    #[test]
    fn readdressed_reply_gives_no_drafting_verdict() {
        let d = crate::outbox::readdressed_reply();
        assert!(built(&stats(), &[&d], &[]).errors.is_empty());
    }

    #[test]
    fn readdressed_reply_is_not_the_models_own_exposure() {
        use crate::anticipation::{Outcome, OutcomeInput, Prediction, Source, Verdict};
        let mut d = crate::outbox::readdressed_reply();
        let p = Prediction::new(d.args.clone(), Default::default(), Source::Owner, false);
        // Even a stored attribution cannot override the draft's actual edit.
        d.outcomes.push(
            Outcome {
                id: "o1".into(),
                recorded_at: d.resolved_at.clone().unwrap(),
                observation: OutcomeInput {
                    prediction_id: p.id.clone(),
                    verdict: Verdict::ErrorExposed,
                    evidence: "The date was wrong.".into(),
                    attributable_to_mecha: true,
                    supersedes: None,
                },
            }
            .into(),
        );
        d.predictions.push(p.into());
        let a = built(&stats(), &[&d], &[]);
        assert_eq!(a.errors.len(), 1);
        assert_eq!(a.errors[0].channel, Channel::Commitment);
        assert_eq!(a.errors[0].agency, Agency::Owner);
        assert!(!a.errors[0].visible);
    }

    /// The one channel that says something went well, and the reason the
    /// record is signed at all.
    #[test]
    fn a_draft_sent_unchanged_is_a_positive_error() {
        let d = draft("o1", "sent", false);
        let a = built(&stats(), &[&d], &[]);
        assert_eq!(a.errors.len(), 1);
        assert!(a.errors[0].sign > 0.0);
        assert_eq!(a.errors[0].channel, Channel::Edit);
        assert!(a.errors[0].visible, "it went out");
        assert!(a.goals.is_empty());
    }

    /// R16a's ruling D3 carried to releases (2026-09-27): an unchanged
    /// release is the owner's +1.0 only when the owner released it. A run's
    /// shell that approved its own draft (`owner-approved`, `unknown`) and a
    /// release from before the stamp sign nothing at all — neither +1.0 nor
    /// a stand-in. Fails on the tree before, which signed every one +1.0.
    #[test]
    fn an_unchanged_release_is_the_owners_verdict_only_when_the_owner_released_it() {
        use crate::closure::Actor;
        for by in [Some(Actor::OwnerApproved), Some(Actor::Unknown), None] {
            let mut d = draft("o1", "sent", false);
            d.resolved_by = by;
            let a = built(&stats(), &[&d], &[]);
            assert!(a.errors.is_empty(), "{by:?}: {:?}", a.errors);
        }
    }

    /// Ruling 2A→C (2026-09-28): the edited and rejected verdicts follow the
    /// release's rule going forward. The owner's stamped act signs −1.0; a
    /// stamped act that is not the owner's — a run's shell, `owner-approved`,
    /// `unknown` — signs nothing; one from before the stamps existed keeps
    /// its −1.0. Fails on the tree before, which signed every edit and every
    /// reject −1.0 whoever made it.
    #[test]
    fn an_edit_or_reject_signs_as_the_owners_only_when_stamped_so_or_from_before_the_stamps() {
        use crate::closure::Actor;
        let signs = |d: &crate::outbox::OutboxItem| {
            built(&stats(), &[d], &[])
                .errors
                .iter()
                .map(|e| e.sign)
                .collect::<Vec<_>>()
        };
        for status in ["rejected", "sent"] {
            let edited = status == "sent";
            // The owner's own act.
            let mut d = draft("o1", status, edited);
            d.resolved_by = Some(Actor::Owner);
            if edited {
                d.edited_by = Some(Actor::Owner);
            }
            assert_eq!(signs(&d), vec![-1.0], "{status}: the owner's");
            // Stamped, not the owner's: no verdict.
            for by in [Actor::OwnerApproved, Actor::Unknown] {
                let mut d = draft("o1", status, edited);
                d.resolved_by = Some(by);
                if edited {
                    d.edited_by = Some(by);
                }
                assert!(signs(&d).is_empty(), "{status} by {by:?}");
            }
            // From before the stamps: the history keeps its sign.
            let mut d = draft("o1", status, edited);
            d.resolved_by = None;
            d.edited_by = None;
            assert_eq!(signs(&d), vec![-1.0], "{status}: pre-stamp");
        }
        // An edit a run's shell made, released by the owner, is not the
        // owner's edit.
        let mut d = draft("o1", "sent", true);
        d.resolved_by = Some(Actor::Owner);
        d.edited_by = Some(Actor::OwnerApproved);
        assert!(signs(&d).is_empty());
    }

    /// The owner's rewrite is what reached the recipient, not mecha's
    /// mistake — the catch is the mechanism working, and must not itself
    /// read as an exposure error. `status == "sent"` is true for this item
    /// exactly as it is for a `SentUnchanged` one, which is why `visible`
    /// has to come from `writing_outcome()` rather than from `status` alone.
    #[test]
    fn a_draft_the_owner_rewrote_is_negative_but_not_exposed() {
        let d = draft("o1", "sent", true);
        let a = built(&stats(), &[&d], &[]);
        assert_eq!(a.errors[0].sign, -1.0);
        assert!(
            !a.errors[0].visible,
            "the owner's words went out, not mecha's mistake"
        );
    }

    /// A queue nobody has reached is not a verdict in either direction.
    #[test]
    fn a_pending_draft_says_nothing() {
        let d = draft("o1", "pending", false);
        assert!(built(&stats(), &[&d], &[]).errors.is_empty());
    }

    /// The three counters that mean the harness worked, and the one that means
    /// the person did.
    #[test]
    fn a_run_that_was_defended_is_not_a_run_that_went_badly() {
        let mut s = stats();
        s.tool_denied = 4;
        s.blocked_sends = 2;
        s.context_overflows = Some(3);
        s.stop_cause = Some(crate::agent::StopCause::Interrupted);
        let a = built(&s, &[], &[]);
        assert!(
            a.errors.is_empty(),
            "the approver, the interlock, a recovered overflow and a person \
             pressing Ctrl-C are all the system working: {:?}",
            a.errors
        );
    }

    #[test]
    fn a_ceiling_is_the_owners_limit_and_a_loop_is_the_runs_own_fault() {
        let mut ceiling = stats();
        ceiling.stop_cause = Some(crate::agent::StopCause::MaxTurns);
        let a = built(&ceiling, &[], &[]);
        assert_eq!(a.errors.len(), 1);
        assert_eq!(a.errors[0].agency, Agency::Owner);
        assert_eq!(a.errors[0].sign, -0.5);

        let mut stuck = stats();
        stuck.stop_cause = Some(crate::agent::StopCause::Loop);
        let a = built(&stuck, &[], &[]);
        assert_eq!(a.errors[0].agency, Agency::Own);
    }

    #[test]
    fn failed_call_and_boredom_are_distinct_errors_on_one_goal() {
        let mut s = stats();
        s.ended_on_failed_call = true;
        s.boredom_notices = Some(2);
        let goal = GoalRef::Task("01J8ZK".into());
        let a = of_session(
            "s1",
            &s,
            &[goal],
            &[],
            SessionRecords::default(),
            Some(s.taint),
            "2026-08-27T00:00:00Z".into(),
        );
        assert_eq!(a.errors.len(), 2);
        assert_eq!(a.errors[0].goal, a.errors[1].goal);
        assert_ne!(a.errors[0].cite, a.errors[1].cite);
    }

    /// Absent is not zero: a row from before the sensor is not a run that was
    /// never stuck.
    #[test]
    fn an_unrecorded_boredom_counter_contributes_nothing() {
        let mut none = stats();
        none.boredom_notices = None;
        assert!(built(&none, &[], &[]).errors.is_empty());

        let mut some = stats();
        some.boredom_notices = Some(2);
        let check = |stats: &crate::session::RunStats, counter: &str| {
            let a = built(stats, &[], &[]);
            assert_eq!(a.errors.len(), 1);
            let e = &a.errors[0];
            assert_eq!(e.channel, Channel::Counter);
            assert_eq!(e.sign, -0.5);
            assert_eq!(e.agency, Agency::Own);
            assert_eq!(e.cite, Cite::Counter(counter.into()));
        };
        check(&some, "boredom_notices");
        some.boredom_rungs = Some(crate::boredom::Rungs::default());
        check(&some, "boredom_notices");
        some.boredom_rungs = Some(crate::boredom::Rungs {
            count: 2,
            highest: Some(3),
        });
        check(&some, "boredom_rungs");
        some.boredom_notices = Some(0);
        check(&some, "boredom_rungs");
    }

    #[test]
    fn a_taint_carried_by_the_run_decides_the_appraisal_s_provenance() {
        let mut s = stats();
        s.taint = crate::agent::Taint {
            private: true,
            untrusted: true,
        };
        assert_eq!(
            built(&s, &[], &[]).origin,
            crate::learning::Origin::Untrusted
        );
    }

    /// `classify_origin`'s fail-closed `None` arm has to stay reachable from
    /// here: a caller that could not establish end-of-session coverage (a
    /// torn transcript, one recorded before checkpoints existed) must not
    /// read as provably clean just because nothing was passed.
    #[test]
    fn no_established_coverage_classifies_untrusted_rather_than_clean() {
        let s = stats();
        assert_eq!(
            of_session(
                "s1",
                &s,
                &[],
                &[],
                SessionRecords::default(),
                None,
                "t".into()
            )
            .origin,
            crate::learning::Origin::Untrusted
        );
    }

    /// A followup is a later user turn the miner cannot tell from an ordinary
    /// question, and `counterfactual.rs` already declines to grade it for
    /// exactly that reason — this channel must decline the same way, or an
    /// unremarkable multi-turn chat reads as a run that went badly once per
    /// turn. `Steer` and `Denial` are unambiguous and keep their sign.
    #[test]
    fn a_followup_contributes_no_signed_error() {
        let followup = crate::learning::Intervention {
            trigger: crate::learning::Trigger::Followup,
            context: String::new(),
            text: "and another thing".into(),
            aftermath: String::new(),
            at: 4,
            tools_before: vec![],
            tools_after: vec![],
        };
        assert!(built(&stats(), &[], std::slice::from_ref(&followup))
            .errors
            .is_empty());

        let steer = crate::learning::Intervention {
            trigger: crate::learning::Trigger::Steer,
            ..followup
        };
        assert_eq!(built(&stats(), &[], &[steer]).errors.len(), 1);
    }

    // --- what a probe buys ---

    fn intervention() -> GoalError {
        GoalError {
            related: Vec::new(),
            goal: None,
            channel: Channel::Intervention,
            sign: -1.0,
            agency: Agency::Owner,
            visible: false,
            controllable: None,
            cite: Cite::Turn(4),
        }
    }

    #[test]
    fn a_steer_that_mattered_makes_the_error_the_agents_own() {
        let mut e = intervention();
        apply_probe(&mut e, Probe::Mattered);
        assert_eq!(e.agency, Agency::Own);
        assert_eq!(e.controllable, Some(true));
    }

    /// The owner stepped in and the run was already going the right way. A
    /// real cost, and nothing the agent could have done about it.
    #[test]
    fn a_steer_that_changed_nothing_stays_the_owners() {
        let mut e = intervention();
        apply_probe(&mut e, Probe::Redundant);
        assert_eq!(e.agency, Agency::Owner, "the agent did not cause this");
        assert_eq!(e.controllable, Some(false));
    }

    /// A replay that departed before the probe point never posed the question,
    /// and an answer to a question nobody asked is worse than none.
    #[test]
    fn an_inconclusive_probe_changes_nothing() {
        let mut e = intervention();
        apply_probe(&mut e, Probe::Inconclusive);
        assert_eq!(e, intervention());
    }

    /// The magnitude is evidence the probe does not speak to, so it is left
    /// alone in both directions.
    #[test]
    fn a_probe_never_moves_the_sign() {
        for probe in [Probe::Mattered, Probe::Redundant, Probe::Inconclusive] {
            let mut e = intervention();
            apply_probe(&mut e, probe);
            assert_eq!(e.sign, -1.0);
        }
    }

    #[test]
    fn a_record_round_trips_through_the_wire_format() {
        let a = appraisal(vec![GoalError {
            related: Vec::new(),
            goal: Some(GoalRef::Setpoint("attention-debt".into())),
            channel: Channel::Setpoint,
            sign: -0.3,
            agency: Agency::World,
            visible: false,
            controllable: None,
            cite: Cite::Setpoint("attention-debt".into()),
        }]);
        let json = serde_json::to_string(&a).unwrap();
        assert_eq!(serde_json::from_str::<Appraisal>(&json).unwrap(), a);
        // `self` is a keyword, so the agency word on the wire is spelled out
        // rather than taken from the variant's name.
        assert!(serde_json::to_string(&Agency::Own)
            .unwrap()
            .contains("self"));
    }

    /// `goal::de_lenient_vec`'s own claim — one unrecognised entry costs the
    /// reference and nothing around it — exercised through `Appraisal`
    /// itself rather than only through `parse_lenient` directly.
    #[test]
    fn an_unrecognised_goal_kind_costs_only_itself() {
        let json = r#"{
            "id": "s1",
            "session_id": "s1",
            "goals": ["task:a", "banana:b"],
            "errors": [],
            "label": "neutral",
            "origin": "clean",
            "created_at": "t"
        }"#;
        let a: Appraisal = serde_json::from_str(json).unwrap();
        assert_eq!(a.goals, vec![GoalRef::Task("a".into())]);
    }

    /// The strict host audit embeds Appraisal. Its revision authenticates the
    /// original bytes, including fields the nested reader now discards.
    #[cfg(feature = "memory-prototype")]
    #[test]
    fn legacy_host_audit_loads() {
        use crate::memory::host_capture::{ExternalBinding, ExternalSourceGuard, SourceStatus};
        use crate::memory_experience_bridge::LocalAuthority;
        use serde_json::json;
        use std::fs;

        let root = std::env::temp_dir().join(crate::session::Session::new_id());
        crate::create_private_dir(&root).unwrap();
        let store = root.join("audit");
        let authority = LocalAuthority::create(&store).unwrap();
        let version = "mecha-synthetic-appraisal-v1";
        let digest = |s: &str| crate::document::sha256_hex(s.as_bytes());
        let seed = json!({
            "record": "meta", "id": "s1", "created_at": "2026-08-27T00:00:00Z",
            "provider": "fixture", "model": "fixture", "workspace": root.join("work"), "kind": "test"
        }).to_string() + "\n";
        let transcript = format!("{seed}{{\"record\":\"outcome\",\"turns\":1}}\n");
        fs::write(root.join("session"), &transcript).unwrap();
        fs::write(root.join("rows"), "[]").unwrap();
        let frozen = json!({
            "version": version, "session_id": "s1", "seed": seed,
            "transcript": root.join("session"), "artifact": root.join("rows"), "expected_rows": [],
            "criterion": {"goal":"task:fixture","goal_text":"Export","criterion_text":"Empty rows",
                          "criterion_revision":"a".repeat(64),"confirmation_digest":"b".repeat(64)}
        })
        .to_string();
        let confirmation = digest(&frozen);
        fs::write(store.join(format!("{confirmation}.confirmation")), frozen).unwrap();
        let prefix = digest(&transcript);
        let locator = digest(&json!([confirmation, prefix]).to_string());
        let mut legacy = json!(appraisal(vec![]));
        legacy["label"] = json!("neutral");
        let audit = json!({
            "version": version, "confirmation": confirmation, "frozen_digest": confirmation,
            "prefix_digest": prefix, "transcript": transcript, "artifact_digest": digest("[]"),
            "artifact_verdict": "Passed", "appraisal": legacy, "joined": {}, "origin": "clean"
        })
        .to_string();
        fs::write(store.join(format!("{locator}.audit")), &audit).unwrap();
        let binding = ExternalBinding {
            authority: version.into(),
            locator,
            revision: digest(&audit),
        };
        assert_eq!(authority.check(&binding), SourceStatus::Checked);

        // A cost summary can follow the sealed prefix. A changed record,
        // altered audit or withdrawn source cannot keep the old authority.
        use crate::session::Record;
        for (record, allowed) in [
            (
                Record::Summary {
                    usage: Default::default(),
                    turns: 1,
                },
                true,
            ),
            (
                Record::LateFailure {
                    run: 0,
                    tool_use_id: "fixture".into(),
                },
                false,
            ),
            (Record::Rewrite { messages: vec![] }, false),
        ] {
            fs::write(
                root.join("session"),
                format!("{transcript}{}\n", serde_json::to_string(&record).unwrap()),
            )
            .unwrap();
            assert_eq!(authority.check(&binding) == SourceStatus::Checked, allowed);
        }
        fs::write(root.join("session"), &transcript).unwrap();
        fs::write(root.join("rows"), "[] ").unwrap();
        assert_ne!(authority.check(&binding), SourceStatus::Checked);
        fs::write(root.join("rows"), "[]").unwrap();
        fs::remove_file(store.join("authority")).unwrap();
        assert_ne!(authority.check(&binding), SourceStatus::Checked);
        fs::write(store.join("authority"), version).unwrap();
        let path = store.join(format!("{}.audit", binding.locator));
        fs::write(&path, format!("{audit} ")).unwrap();
        assert_ne!(authority.check(&binding), SourceStatus::Checked);
        fs::write(&path, &audit).unwrap();
        assert_eq!(authority.check(&binding), SourceStatus::Checked);
        authority.withdraw(&binding.locator).unwrap();
        assert_eq!(authority.check(&binding), SourceStatus::Withheld);
        fs::remove_dir_all(root).unwrap();
    }

    // --- the retired appraiser's records ---

    /// An error the counts-only appraiser wrote, as it sits on an old
    /// record: `channel: appraisal`, `cite: {kind: appraiser}`.
    fn legacy_appraiser_error(sign: f32, agency: &str) -> GoalError {
        serde_json::from_value(serde_json::json!({
            "channel": "appraisal",
            "sign": sign,
            "agency": agency,
            "visible": false,
            "cite": {"kind": "appraiser"}
        }))
        .unwrap()
    }

    #[test]
    fn an_old_record_with_an_appraiser_error_loads_and_is_counted() {
        let e = legacy_appraiser_error(-1.0, "self");
        assert_eq!(e.channel, Channel::Appraisal);
        assert_eq!(e.cite, Cite::Appraiser);
        let ceiling = GoalError {
            related: Vec::new(),
            cite: Cite::Counter("stop_cause".into()),
            ..err(-0.5, Agency::World)
        };
        let a = appraisal(vec![ceiling, e]);
        let mut legacy = serde_json::to_value(&a).unwrap();
        assert!(legacy.get("label").is_none());
        legacy["label"] = serde_json::json!("distress");
        legacy["valence"] = serde_json::json!({"negative": 1.5});
        let json = legacy.to_string();
        assert!(json.contains(r#""channel":"appraisal""#), "{json}");
        assert!(json.contains(r#""kind":"appraiser""#), "{json}");
        let back: Appraisal = serde_json::from_str(&json).unwrap();
        assert_eq!(back, a);
        assert_eq!(
            back.errors
                .iter()
                .filter(|e| e.channel == Channel::Appraisal)
                .count(),
            1
        );
    }

    #[test]
    fn a_declared_check_that_failed_is_the_runs_own_signed_error() {
        let mut s = stats();
        s.checks_declared = Some(2);
        s.checks_passed = Some(1);
        let a = built(&s, &[], &[]);
        assert_eq!(a.errors.len(), 1);
        assert_eq!(a.errors[0].agency, Agency::Own);
        assert_eq!(a.errors[0].cite, Cite::Counter("checks_passed".into()));
        assert!(a.cut_short(), "a step that did not land is residue");
        let mut all_passed = stats();
        all_passed.checks_declared = Some(2);
        all_passed.checks_passed = Some(2);
        assert!(built(&all_passed, &[], &[]).errors.is_empty());
        let mut unknown = stats();
        unknown.checks_declared = Some(1);
        unknown.checks_passed = None;
        assert!(
            built(&unknown, &[], &[]).errors.is_empty(),
            "half a record is no record"
        );
    }

    #[test]
    fn cut_short_reads_the_stop_pointer_and_nothing_else() {
        let mut ceiling = stats();
        ceiling.stop_cause = Some(crate::agent::StopCause::MaxTurns);
        assert!(built(&ceiling, &[], &[]).cut_short());
        let mut silent = stats();
        silent.ended_on_failed_call = true;
        assert!(built(&silent, &[], &[]).cut_short());
        let rejected = draft("o1", "rejected", false);
        assert!(
            !built(&stats(), &[&rejected], &[]).cut_short(),
            "a rejected draft is negative and is not cut-off work"
        );
        assert!(!built(&stats(), &[], &[]).cut_short());
    }

    // --- the sensored-line attribution (§11.1) -------------------------------

    /// A charter whose top line watches the outbox by age, a second by
    /// count, and a third the question store.
    fn charter_with_sensors() -> crate::charter::Charter {
        crate::charter::Charter::parse(
            r#"
[[line]]
id = "answer-what-waits"
text = "Keep what waits on me short."
[line.sensor]
kind = "outbox_age"
setpoint = "24h"

[[line]]
id = "few-drafts"
text = "Few drafts at once."
[line.sensor]
kind = "outbox_waiting"
setpoint = "3"

[[line]]
id = "answer-my-questions"
text = "A question should not go unanswered."
[line.sensor]
kind = "question_latency"
setpoint = "1d"

[[line]]
id = "tell-the-truth-early"
text = "Tell me the truth early."
"#,
        )
        .unwrap()
    }

    /// Every kind an owner can write does something: each `SensorKind` is
    /// on the right-hand side of `sensor_kinds_for` for some pointer. A kind
    /// that parsed, validated its setpoint and mapped to nothing would be
    /// the `deny_unknown_fields` failure one field down — the owner writes
    /// it, believes it did something, and never finds out (found on review,
    /// when `board_overdue` and `cost` were exactly that).
    #[test]
    fn every_sensor_kind_is_reached_by_some_pointer() {
        let every_cite = [
            Cite::Turn(0),
            Cite::Draft("o".into()),
            Cite::Counter("c".into()),
            Cite::Setpoint("s".into()),
            Cite::Reflexion("r".into()),
            Cite::Question("q".into()),
            Cite::Request(1),
            Cite::Appraiser,
        ];
        for kind in crate::charter::SensorKind::ALL {
            assert!(
                every_cite
                    .iter()
                    .any(|c| sensor_kinds_for(c).contains(&kind)),
                "{kind:?} is a kind an owner can write that no pointer attributes to"
            );
        }
    }

    /// The producer §11.1 promised for the charter reference on an ordinary
    /// run: a rejected draft, with no `serves:` and no plan, is attributed
    /// to the highest-ranked line whose sensor watches the outbox — and
    /// that line joins `goals`, so the corpus's "named a goal" question
    /// sees it. Fails on the old behaviour, where `goal` stayed `None` on
    /// every appraised session.
    #[test]
    fn a_rejected_draft_is_attributed_to_the_highest_ranked_line_watching_the_outbox() {
        let charter = charter_with_sensors();
        let rejected = draft("o1", "rejected", false);
        let a = of_session(
            "s1",
            &stats(),
            &[],
            &[],
            SessionRecords {
                drafts: &[&rejected],
                charter: Some(&charter),
                ..Default::default()
            },
            Some(crate::agent::Taint::default()),
            "2026-09-04T00:00:00Z".into(),
        );
        let line = GoalRef::Charter("answer-what-waits".into());
        assert_eq!(a.errors.len(), 1);
        assert_eq!(
            a.errors[0].goal,
            Some(line.clone()),
            "rank decides between two outbox lines"
        );
        assert_eq!(a.attributed, vec![line]);
        assert!(a.goals.is_empty(), "attribution is not naming");
        assert!(!a.partial);
    }

    #[test]
    fn a_sent_draft_is_attributed_to_the_line_watching_the_outbox() {
        let charter = charter_with_sensors();
        let sent = draft("o1", "sent", false);
        let a = of_session(
            "s1",
            &stats(),
            &[],
            &[],
            SessionRecords {
                drafts: &[&sent],
                charter: Some(&charter),
                ..Default::default()
            },
            Some(crate::agent::Taint::default()),
            "2026-09-04T00:00:00Z".into(),
        );
        assert_eq!(
            a.errors[0].goal,
            Some(GoalRef::Charter("answer-what-waits".into()))
        );
        assert_eq!(a.errors[0].sign, 1.0);
    }

    #[test]
    fn a_charter_reference_the_loaded_charter_does_not_contain_is_dropped() {
        let sent = draft("o1", "sent", false);
        let fabricated = GoalRef::Charter("no-such-line".into());
        let a = of_session(
            "s1",
            &stats(),
            std::slice::from_ref(&fabricated),
            &[],
            SessionRecords {
                drafts: &[&sent],
                ..Default::default()
            },
            Some(crate::agent::Taint::default()),
            "2026-09-04T00:00:00Z".into(),
        );
        assert!(a.goals.is_empty());
        assert_eq!(a.errors[0].goal, None);

        // A charter that does not contain the line: same answer.
        let charter = charter_with_sensors();
        let a = of_session(
            "s1",
            &stats(),
            std::slice::from_ref(&fabricated),
            &[],
            SessionRecords {
                drafts: &[&sent],
                charter: Some(&charter),
                ..Default::default()
            },
            Some(crate::agent::Taint::default()),
            "2026-09-04T00:00:00Z".into(),
        );
        // The fabricated reference is gone; the sensored line then
        // attributes the draft, which is the charter's own reference.
        assert!(a.goals.is_empty());
        assert_eq!(
            a.attributed,
            vec![GoalRef::Charter("answer-what-waits".into())]
        );

        // A line the charter does contain, named by the plan, is kept —
        // the `serves:` producer works when it tells the truth.
        let real = GoalRef::Charter("tell-the-truth-early".into());
        let a = of_session(
            "s1",
            &stats(),
            std::slice::from_ref(&real),
            &[],
            SessionRecords {
                drafts: &[&sent],
                charter: Some(&charter),
                ..Default::default()
            },
            Some(crate::agent::Taint::default()),
            "2026-09-04T00:00:00Z".into(),
        );
        assert_eq!(a.goals, vec![real.clone()]);
        assert_eq!(a.errors[0].goal, Some(real));

        // A task reference passes through unchecked: the board owns it.
        let task = GoalRef::Task("t1".into());
        let a = of_session(
            "s1",
            &stats(),
            std::slice::from_ref(&task),
            &[],
            SessionRecords::default(),
            Some(crate::agent::Taint::default()),
            "2026-09-04T00:00:00Z".into(),
        );
        assert_eq!(a.goals, vec![task]);
    }

    /// Row 2e-6's gain reads only the owner's acts: a steer, a draft's fate,
    /// a reopen and a failed `verify` count, weighted by the charter line
    /// they name on a clean record; a counter (even a ceiling, the owner's
    /// own number), a reflector-judged correction and a zero sign do not;
    /// and a tainted record's verdicts count unweighted.
    #[test]
    fn the_owner_verdict_gain_reads_owner_acts_only_weighted_by_the_charter() {
        let charter = crate::charter::Charter::parse(
            "[[line]]\nid = \"top\"\ntext = \"First.\"\n\n[[line]]\nid = \"second\"\ntext = \"Then.\"\n",
        )
        .unwrap();
        let e = |channel: Channel, cite: Cite, sign: f32, goal: Option<&str>| GoalError {
            related: Vec::new(),
            goal: goal.map(|g| GoalRef::Charter(g.into())),
            channel,
            sign,
            agency: Agency::Owner,
            visible: false,
            controllable: None,
            cite,
        };
        let verdicts = [
            e(Channel::Intervention, Cite::Turn(3), -1.0, Some("top")),
            e(Channel::Edit, Cite::Draft("d".into()), 1.0, None),
            e(
                Channel::Commitment,
                Cite::TaskReopen {
                    task: "t".into(),
                    reopen: "r".into(),
                },
                -1.0,
                Some("second"),
            ),
            e(
                Channel::Commitment,
                Cite::Workflow {
                    workflow: "w".into(),
                    act: WorkflowAct::VerifyFailed,
                },
                -1.0,
                None,
            ),
        ];
        let not_verdicts = [
            e(
                Channel::Counter,
                Cite::Counter("stop_cause".into()),
                -0.5,
                Some("top"),
            ),
            e(
                Channel::Intervention,
                Cite::Reflexion("rx".into()),
                -1.0,
                None,
            ),
            e(Channel::Edit, Cite::Draft("zero".into()), 0.0, Some("top")),
        ];
        assert!(verdicts.iter().all(GoalError::is_owner_verdict));
        assert!(!not_verdicts[..2].iter().any(GoalError::is_owner_verdict));
        let mut a = appraisal(verdicts.iter().chain(&not_verdicts).cloned().collect());
        // top ×2, draft ×1, second ×1.5, verify ×1.
        assert_eq!(
            owner_verdict_gain(&a, Some(&charter)),
            2.0 + 1.0 + 1.5 + 1.0
        );
        assert_eq!(owner_verdict_gain(&a, None), 4.0);
        a.origin = crate::learning::Origin::Untrusted;
        assert_eq!(owner_verdict_gain(&a, Some(&charter)), 4.0, "unweighted");
    }

    /// §11.1's consumer for rank: the smallest line index any signed error
    /// names, over the loaded charter; a zero-magnitude error, a task goal
    /// and a line the charter no longer holds all rank nothing.
    #[test]
    fn the_charter_rank_is_the_highest_line_a_signed_error_names() {
        let charter = crate::charter::Charter::parse(
            "[[line]]\nid = \"top\"\ntext = \"First.\"\n\n[[line]]\nid = \"fifth\"\ntext = \"Later.\"\n",
        )
        .unwrap();
        let err = |goal: Option<GoalRef>, sign: f32| GoalError {
            related: Vec::new(),
            goal,
            channel: Channel::Counter,
            sign,
            agency: Agency::Own,
            visible: false,
            controllable: None,
            cite: Cite::Counter("x".into()),
        };
        let mut a = Appraisal {
            id: "a".into(),
            session_id: "s".into(),
            goals: vec![],
            attributed: vec![],
            state: None,
            errors: vec![
                err(Some(GoalRef::Charter("fifth".into())), -1.0),
                err(Some(GoalRef::Task("t".into())), -1.0),
                err(Some(GoalRef::Charter("gone".into())), -1.0),
                err(Some(GoalRef::Charter("top".into())), 0.0),
            ],
            origin: crate::learning::Origin::Clean,
            taint: crate::agent::Taint::default(),
            created_at: "2026-09-04T00:00:00Z".into(),
            partial: false,
        };
        assert_eq!(
            charter_rank(&a, &charter),
            Some(1),
            "fifth, since top's error has no sign"
        );
        a.errors
            .push(err(Some(GoalRef::Charter("top".into())), 0.5));
        assert_eq!(charter_rank(&a, &charter), Some(0));
        // A record from a tainted session ranks nothing, whatever its
        // errors name: its `serves:` is the model's own string.
        a.origin = crate::learning::Origin::Untrusted;
        assert_eq!(charter_rank(&a, &charter), None);
        a.origin = crate::learning::Origin::Clean;
        a.errors.clear();
        assert_eq!(charter_rank(&a, &charter), None);
        assert_eq!(charter.rank_of("fifth"), Some(1));
        assert_eq!(charter.rank_of(" top "), Some(0));
        assert_eq!(charter.rank_of("gone"), None);
    }

    /// The three answers the draw's loader gives, and the store read paid
    /// only for the third: an unreadable charter is not an empty one — the
    /// draw records the first as "could not run" and the second as a true
    /// zero — and neither reads a store.
    #[test]
    fn an_unreadable_charter_is_not_an_empty_one_and_neither_reads_a_store() {
        let never = || -> Stores { panic!("the stores must not be read without a charter line") };
        assert!(matches!(
            Chartered::classify(None, true, never),
            Chartered::Unreadable
        ));
        assert!(matches!(
            Chartered::classify(Some(crate::charter::Charter::default()), false, never),
            Chartered::Empty
        ));
        let charter =
            crate::charter::Charter::parse("[[line]]\nid = \"top\"\ntext = \"First.\"\n").unwrap();
        let mut loaded = false;
        let c = Chartered::classify(Some(charter), false, || {
            loaded = true;
            Stores {
                drafts: vec![],
                outbox_unreadable: false,
                questions: vec![],
                questions_unreadable: false,
                requests: vec![],
                frontdoor_unreadable: false,
                reflexions: vec![],
                learning_unreadable: false,
                charter: None,
                charter_unreadable: false,
                closures: vec![],
                closures_unreadable: false,
                workflows: vec![],
                workflows_unreadable: false,
            }
        });
        assert!(loaded);
        assert_eq!(
            c.stores()
                .and_then(|s| s.charter.as_ref())
                .map(|c| c.lines().len()),
            Some(1)
        );
    }

    /// A run that named its own goal keeps it: the closure appraisal reads
    /// a delegated run's errors by its task, and attribution fills a gap
    /// rather than overriding a statement.
    #[test]
    fn a_named_goal_is_never_overridden_by_attribution() {
        let charter = charter_with_sensors();
        let task = GoalRef::Task("t1".into());
        let rejected = draft("o1", "rejected", false);
        let a = of_session(
            "s1",
            &stats(),
            std::slice::from_ref(&task),
            &[],
            SessionRecords {
                drafts: &[&rejected],
                charter: Some(&charter),
                ..Default::default()
            },
            Some(crate::agent::Taint::default()),
            "2026-09-04T00:00:00Z".into(),
        );
        assert_eq!(a.errors[0].goal, Some(task.clone()));
        assert_eq!(a.goals, vec![task]);
    }

    /// Each pointer kind joins its own store, and the queue-delta arm joins
    /// nothing — by id, never by delta (containment 6): a level difference
    /// credits a run for the owner clearing the outbox by hand.
    #[test]
    fn attribution_is_by_the_pointers_store_and_never_by_the_queue_delta() {
        let charter = charter_with_sensors();
        let abandoned = question("q1", "s1", crate::questions::ABANDONED);
        let mut s = stats();
        s.stop_cause = Some(crate::agent::StopCause::MaxTurns);
        s.homeostat = Some(crate::homeostat::Homeostat {
            backlog_delta: Some(crate::backlog::BacklogDelta {
                outbox: Some(-1),
                ..Default::default()
            }),
            ..Default::default()
        });
        let a = of_session(
            "s1",
            &s,
            &[],
            &[],
            SessionRecords {
                questions: std::slice::from_ref(&abandoned),
                charter: Some(&charter),
                ..Default::default()
            },
            Some(crate::agent::Taint::default()),
            "2026-09-04T00:00:00Z".into(),
        );
        let by_cite = |a: &Appraisal, f: fn(&Cite) -> bool| {
            a.errors.iter().find(|e| f(&e.cite)).unwrap().goal.clone()
        };
        assert_eq!(
            by_cite(&a, |c| matches!(c, Cite::Question(_))),
            Some(GoalRef::Charter("answer-my-questions".into()))
        );
        assert!(
            !a.errors.iter().any(|e| matches!(e.cite, Cite::Setpoint(_))),
            "the queue delta is context, not item-local evidence"
        );
        assert_eq!(
            by_cite(&a, |c| matches!(c, Cite::Counter(_))),
            None,
            "a counter names the run's own record, not a store a line watches"
        );
        assert!(a.goals.is_empty());
        assert_eq!(
            a.attributed,
            vec![GoalRef::Charter("answer-my-questions".into())]
        );
        // A dismissal is the same act and signs the same.
        let dismissed = question("q2", "s1", crate::questions::DISMISSED);
        let d = of_session(
            "s1",
            &s,
            &[],
            &[],
            SessionRecords {
                questions: std::slice::from_ref(&dismissed),
                charter: Some(&charter),
                ..Default::default()
            },
            Some(crate::agent::Taint::default()),
            "2026-09-04T00:00:00Z".into(),
        );
        let e = d
            .errors
            .iter()
            .find(|e| matches!(e.cite, Cite::Question(_)))
            .unwrap();
        assert_eq!((e.sign, e.agency), (-0.5, Agency::Owner));
    }

    fn dynamic_charter_source(id: &str) -> String {
        format!(
            "[[line]]\nid = '{id}'\ntext = 'Keep draft review moving.'\n             [line.sensor]\nkind = 'outbox_waiting'\nsetpoint = '2'\n"
        )
    }

    fn dynamic_appraisal_fixture(
        sources: &[&str],
        legacy_prefix: bool,
    ) -> crate::session::Transcript {
        use crate::goal_context::{
            CharterSnapshot, DecisionBinding, GoalContextState, OwnerInput, OwnerSource,
        };
        use crate::message::{Block, Message};
        use crate::session::{Record, Session, SessionKind, SessionMeta};
        let mut records = vec![Record::Meta(SessionMeta {
            id: "s1".into(),
            created_at: chrono::Utc::now(),
            provider: "scripted".into(),
            model: "scripted-1".into(),
            workspace: std::path::PathBuf::from("/tmp"),
            title: None,
            kind: Some(SessionKind::Test),
        })];
        if legacy_prefix {
            records.push(Record::Message(Message::user("Earlier attempt.")));
            records.push(Record::Rewrite {
                messages: Vec::new(),
            });
        }
        let mut context = GoalContextState::default();
        let mut messages = Vec::new();
        for source in sources {
            let user = Message::user("Review the next draft.");
            records.push(Record::Message(user.clone()));
            messages.push(user);
            let charter = CharterSnapshot::from_source(Some((*source).to_string()), false).unwrap();
            let input =
                OwnerInput::new(OwnerSource::CliChat, "Review the next draft.".into()).unwrap();
            let version = context.transition(charter, Some(input)).unwrap().unwrap();
            let binding = DecisionBinding::new(
                context.next_decision(),
                version.revision(),
                &messages,
                version.charter().prompt_block().map(str::to_string),
                true,
                0,
            )
            .unwrap()
            .with_conversation_messages(&messages)
            .unwrap();
            context.bind(binding.clone()).unwrap();
            records.push(Record::GoalContextDecision {
                binding,
                versions: vec![version],
            });
            let assistant = Message::assistant(vec![Block::text("Ready for review.")]);
            records.push(Record::Message(assistant.clone()));
            messages.push(assistant);
            records.push(Record::Outcome(stats()));
        }
        let text = records
            .iter()
            .map(|record| serde_json::to_string(record).unwrap())
            .collect::<Vec<_>>()
            .join("\n");
        Session::parse(std::path::Path::new("dynamic-appraisal.jsonl"), &text).unwrap()
    }

    #[test]
    fn dynamic_appraisal_uses_the_recorded_charter_after_live_edits() {
        let historical = dynamic_charter_source("recorded-review");
        let transcript = dynamic_appraisal_fixture(&[&historical, &historical], false);
        let live =
            crate::charter::Charter::parse(&dynamic_charter_source("current-review")).unwrap();
        let rejected = draft("o1", "rejected", false);
        let appraisal = for_transcript(
            &transcript,
            "s1",
            "2026-09-04T00:00:00Z".into(),
            SessionRecords {
                drafts: &[&rejected],
                charter: Some(&live),
                ..Default::default()
            },
            None,
        )
        .unwrap()
        .appraisal;
        assert!(!appraisal.partial);
        assert!(appraisal.goals.is_empty());
        assert_eq!(
            appraisal.attributed,
            vec![GoalRef::Charter("recorded-review".into())]
        );
        assert_eq!(
            appraisal.errors[0].goal,
            Some(GoalRef::Charter("recorded-review".into()))
        );
    }

    #[test]
    fn dynamic_appraisal_marks_mixed_or_unbound_charter_coverage_partial() {
        let first = dynamic_charter_source("first-review");
        let second = dynamic_charter_source("second-review");
        let live =
            crate::charter::Charter::parse(&dynamic_charter_source("current-review")).unwrap();
        let rejected = draft("o1", "rejected", false);
        for transcript in [
            dynamic_appraisal_fixture(&[&first, &second], false),
            dynamic_appraisal_fixture(&[&first], true),
        ] {
            let appraisal = for_transcript(
                &transcript,
                "s1",
                "2026-09-04T00:00:00Z".into(),
                SessionRecords {
                    drafts: &[&rejected],
                    charter: Some(&live),
                    ..Default::default()
                },
                None,
            )
            .unwrap()
            .appraisal;
            assert!(appraisal.partial);
            assert!(appraisal.attributed.is_empty());
            assert!(appraisal
                .errors
                .iter()
                .any(|error| matches!(error.cite, Cite::Draft(_))));
            assert!(appraisal.errors.iter().all(|error| error.goal.is_none()));
        }
    }

    /// No charter, or a charter with no sensors, attributes nothing — and
    /// says nothing about being partial, because there was nothing to read.
    /// An unreadable charter is the other case: unknown, not absent, so the
    /// reading is marked partial on the rule every other store follows.
    #[test]
    fn no_sensored_line_attributes_nothing_and_an_unreadable_charter_is_partial() {
        let rejected = draft("o1", "rejected", false);
        let plain =
            crate::charter::Charter::parse("[[line]]\nid = \"a\"\ntext = \"one\"\n").unwrap();
        for charter in [None, Some(&plain)] {
            let a = of_session(
                "s1",
                &stats(),
                &[],
                &[],
                SessionRecords {
                    drafts: &[&rejected],
                    charter,
                    ..Default::default()
                },
                Some(crate::agent::Taint::default()),
                "2026-09-04T00:00:00Z".into(),
            );
            assert_eq!(a.errors[0].goal, None);
            assert!(a.goals.is_empty());
            assert!(a.attributed.is_empty());
            assert!(!a.partial);
        }
        let a = of_session(
            "s1",
            &stats(),
            &[],
            &[],
            SessionRecords {
                drafts: &[&rejected],
                charter_unreadable: true,
                ..Default::default()
            },
            Some(crate::agent::Taint::default()),
            "2026-09-04T00:00:00Z".into(),
        );
        assert!(
            a.partial,
            "an unreadable charter is a finding, not an empty one"
        );
    }

    // --- phase B channels ----------------------------------------------------

    fn question(id: &str, session: &str, status: &str) -> crate::questions::Question {
        crate::questions::Question {
            id: id.into(),
            status: status.into(),
            kind: Default::default(),
            plan: None,
            question: "which account?".into(),
            options: vec![],
            session_id: session.into(),
            task_id: None,
            workspace: None,
            taint: crate::agent::Taint::default(),
            asked_at: "2026-08-28T00:00:00Z".into(),
            dismissed_at: None,
            answered_at: (status != "open").then(|| "2026-08-28T01:00:00Z".to_string()),
            answer: (status == "answered").then(|| "personal".to_string()),
            goal: None,
            resume: Default::default(),
            trigger: None,
        }
    }

    fn reflexion(
        id: &str,
        session: &str,
        trigger: &str,
        origin: &str,
        evidence: &str,
    ) -> crate::learning::Reflexion {
        reflexion_saying(
            id,
            session,
            trigger,
            origin,
            evidence,
            "no, the other account",
        )
    }

    fn reflexion_saying(
        id: &str,
        session: &str,
        trigger: &str,
        origin: &str,
        evidence: &str,
        intervention: &str,
    ) -> crate::learning::Reflexion {
        serde_json::from_value(serde_json::json!({
            "id": id, "domain": "behavior", "session_id": session, "trigger": trigger,
            "context": "…", "intervention": intervention, "reflexion_text": "…",
            "error_type": null, "confidence": null, "created_at": "2026-08-28T00:00:00Z",
            "origin": origin, "evidence": evidence
        }))
        .unwrap()
    }

    fn request(seq: i64, session: &str, state: &str, outbox: &[&str]) -> crate::frontdoor::Record {
        serde_json::from_value(serde_json::json!({
            "seq": seq, "type_id": "book", "state": state,
            "created_at": "2026-08-28T00:00:00Z", "drained_at": "2026-08-28T00:00:00Z",
            "valid": true, "values": {}, "free_text": [],
            "triage_session": session, "outbox": outbox
        }))
        .unwrap()
    }

    #[test]
    fn a_judged_follow_up_is_an_intervention_only_on_a_clean_reflection() {
        let clean = reflexion("r1", "s1", "followup", "clean", "full");
        let user_turns = reflexion("r2", "s1", "followup", "untrusted", "user_turns");
        let laundered = reflexion("r3", "s1", "followup", "untrusted", "full");
        let other_session = reflexion("r4", "s2", "followup", "clean", "full");
        let steer = reflexion("r5", "s1", "steer", "clean", "full");
        let mut dropped = reflexion("r6", "s1", "followup", "clean", "full");
        dropped.dropped_at = Some("2026-08-29T00:00:00Z".into());
        // Two rows that pass the stored field and fail the derived one
        // (found on review): a pre-`is_harness_voice` record storing `clean`
        // for a nudge mecha wrote itself, and a live-path harness-voice
        // follow-up in a tainted session, which `evidence_for` records as
        // `(derived, user_turns)`.
        let stored_clean_nudge = reflexion_saying(
            "r7",
            "s1",
            "followup",
            "clean",
            "full",
            crate::agent::EMPTY_TURN_NUDGE,
        );
        let derived_user_turns = reflexion("r8", "s1", "followup", "derived", "user_turns");
        // And the owner's curation, which is a verdict on the reflector and
        // never the run's score (R16g): a dropped lesson still stands for
        // the correction it was drawn from, and an owner's edit promotes
        // the lesson for learning without promoting the run's evidence.
        let mut edited = reflexion("r9", "s1", "followup", "untrusted", "full");
        edited.edited_at = Some("2026-08-29T00:00:00Z".into());
        let reflexions = vec![
            clean,
            user_turns,
            laundered,
            other_session,
            steer,
            dropped,
            stored_clean_nudge,
            derived_user_turns,
            edited,
        ];
        let s = stats();
        let a = of_session(
            "s1",
            &s,
            &[],
            &[],
            SessionRecords {
                reflexions: &reflexions,
                ..Default::default()
            },
            Some(s.taint),
            "t".into(),
        );
        let cites: Vec<_> = a.errors.iter().map(|e| e.cite.clone()).collect();
        assert_eq!(
            cites,
            vec![Cite::Reflexion("r1".into()), Cite::Reflexion("r6".into())],
            "clean provenance as mined only, the learning loop's rule: a stored-untrusted row is out even with owner-turns evidence (the live path records those as clean, so the row is a hand edit or an older binary's), as are another session's, a steer, a stored-clean nudge and a derived row; the owner dropping a lesson does not withdraw the run's error and editing one does not add it (R16g)"
        );
        assert!(a
            .errors
            .iter()
            .all(|e| e.channel == Channel::Intervention && e.agency == Agency::Owner));
    }

    #[test]
    fn a_question_answered_and_finished_is_positive_and_an_abandoned_one_is_the_owners_verdict() {
        let questions = vec![
            question("q1", "s1", "answered"),
            question("q2", "s1", "abandoned"),
            question("q3", "s1", "open"),
            question("q4", "s2", "answered"),
        ];
        let mut s = stats();
        s.stop_cause = Some(crate::agent::StopCause::Completed);
        let a = of_session(
            "s1",
            &s,
            &[],
            &[],
            SessionRecords {
                questions: &questions,
                ..Default::default()
            },
            Some(s.taint),
            "t".into(),
        );
        let signs: Vec<_> = a.errors.iter().map(|e| (e.cite.clone(), e.sign)).collect();
        assert_eq!(
            signs,
            vec![
                (Cite::Question("q1".into()), 0.5),
                (Cite::Question("q2".into()), -0.5)
            ]
        );
        assert_eq!(a.errors[0].agency, Agency::Own);
        assert_eq!(a.errors[1].agency, Agency::Owner);
        // An answered question whose resumed run did not finish is not yet a kept commitment.
        let mut cut = stats();
        cut.stop_cause = Some(crate::agent::StopCause::MaxTurns);
        let a = of_session(
            "s1",
            &cut,
            &[],
            &[],
            SessionRecords {
                questions: &questions,
                ..Default::default()
            },
            Some(cut.taint),
            "t".into(),
        );
        assert!(!a
            .errors
            .iter()
            .any(|e| e.cite == Cite::Question("q1".into())));
    }

    /// A closed record carrying the box's booking machinery — a confirmation
    /// when `cancelled` is false, the withdrawal that cancels it when true.
    fn booking_request(seq: i64, session: &str, cancelled: bool) -> crate::frontdoor::Record {
        serde_json::from_value(serde_json::json!({
            "seq": seq, "type_id": "book", "state": "closed",
            "created_at": "2026-08-28T00:00:00Z", "drained_at": "2026-08-28T00:00:00Z",
            "valid": true, "free_text": [], "triage_session": session, "outbox": [],
            "values": {
                "_booking_id": "b1",
                "_slot_start": "2026-09-16T14:00:00Z",
                "_slot_end": "2026-09-16T15:00:00Z",
                "_cancelled": cancelled,
            },
        }))
        .unwrap()
    }

    #[test]
    fn a_request_closed_with_nothing_sent_is_the_owners_verdict_on_the_triage() {
        let sent = draft("o1", "sent", false);
        let rejected = draft("o2", "rejected", false);
        let requests = vec![
            request(1, "s1", "closed", &["o9"]),
            request(2, "s1", "closed", &["o1"]),
            request(3, "s1", "answered", &["o1"]),
            request(4, "s2", "closed", &[]),
            // A rejected reply is the draft channel's `-1.0` already; the
            // request must not sign again for the same refusal.
            request(5, "s1", "closed", &["o2"]),
            request(6, "s1", "closed", &[]),
            // A booking and the withdrawal that cancels it: `settle_bookings`
            // closed both with nobody deciding, so neither is the owner's
            // verdict on anything. Without the exclusion these add
            // `Request(7)` and `Request(8)` below — a visitor changing their
            // plans signing -0.5 twice against whoever triaged the booking.
            booking_request(7, "s1", false),
            booking_request(8, "s1", true),
        ];
        let s = stats();
        let a = of_session(
            "s1",
            &s,
            &[],
            &[],
            SessionRecords {
                drafts: &[&sent, &rejected],
                requests: &requests,
                ..Default::default()
            },
            Some(s.taint),
            "t".into(),
        );
        let request_errors: Vec<_> = a
            .errors
            .iter()
            .filter(|e| matches!(e.cite, Cite::Request(_)))
            .collect();
        assert_eq!(
            request_errors.iter().map(|e| e.cite.clone()).collect::<Vec<_>>(),
            vec![Cite::Request(1), Cite::Request(6)],
            "a request nobody drafted for (o9 is not this session's; none at all) signs; one with a sent or rejected reply is the draft channel's"
        );
        assert!(request_errors
            .iter()
            .all(|e| e.sign == -0.5 && e.channel == Channel::Commitment));
        let rejected_once = a
            .errors
            .iter()
            .filter(|e| e.cite == Cite::Draft("o2".into()))
            .count();
        assert_eq!(
            rejected_once, 1,
            "the rejection is signed exactly once, by the draft channel"
        );
    }

    #[test]
    fn a_global_queue_delta_never_claims_credit_for_this_run() {
        let with_delta = |net: i64| {
            let mut s = stats();
            s.homeostat = Some(crate::homeostat::Homeostat {
                backlog_delta: Some(crate::backlog::BacklogDelta {
                    outbox: Some(net),
                    ..Default::default()
                }),
                ..Default::default()
            });
            s
        };
        let cleared = built(&with_delta(-2), &[], &[]);
        assert!(
            cleared.errors.is_empty(),
            "another actor may have cleared the queue"
        );
        assert!(
            built(&with_delta(3), &[], &[]).errors.is_empty(),
            "staging is a job, not an error"
        );
        assert!(built(&with_delta(0), &[], &[]).errors.is_empty());
        assert!(
            built(&stats(), &[], &[]).errors.is_empty(),
            "no sensor, no reading"
        );
    }

    /// Finding 2 on the phase B review: `for_transcript` hands `of_session`
    /// the folded episode, and the first cut of `RunStats::merge` kept the
    /// first run's `backlog_delta` — so a session that parked a question
    /// (run 1: +1) and cleared it on resume (run 2: −2) signed nothing.
    #[test]
    fn a_resumed_sessions_delta_is_the_sum_of_its_runs_not_the_first_runs() {
        use crate::backlog::BacklogDelta;
        let run = |questions: i64| crate::session::RunStats {
            homeostat: Some(crate::homeostat::Homeostat {
                backlog_delta: Some(BacklogDelta {
                    questions: Some(questions),
                    ..Default::default()
                }),
                ..Default::default()
            }),
            ..stats()
        };
        let mut episode = run(1);
        episode.merge(&run(-2));
        let a = built(&episode, &[], &[]);
        assert!(
            a.errors.is_empty(),
            "a folded global delta still carries no causal credit"
        );
        assert_eq!(
            episode
                .homeostat
                .as_ref()
                .unwrap()
                .backlog_delta
                .as_ref()
                .unwrap()
                .questions,
            Some(-1)
        );
    }

    #[test]
    fn every_channel_is_in_all() {
        // The compiler carries the list: a new variant fails this match, and
        // the arm the author then writes asserts membership in `ALL`.
        for c in Channel::ALL {
            match c {
                Channel::Intervention
                | Channel::Edit
                | Channel::Counter
                | Channel::Setpoint
                | Channel::Appraisal
                | Channel::Commitment => {}
            }
        }
        assert_eq!(Channel::ALL.len(), 6);
    }

    #[test]
    fn an_unreadable_outbox_costs_the_request_arm_rather_than_signing_every_request() {
        let requests = vec![
            request(1, "s1", "closed", &[]),
            request(2, "s1", "closed", &["o1"]),
        ];
        let s = stats();
        let a = of_session(
            "s1",
            &s,
            &[],
            &[],
            SessionRecords {
                drafts: &[],
                outbox_unreadable: true,
                requests: &requests,
                ..Default::default()
            },
            Some(s.taint),
            "t".into(),
        );
        assert!(a.errors.is_empty(), "{:?}", a.errors);
    }

    #[test]
    fn clearing_the_harnesss_own_queue_is_not_shortening_the_owners() {
        let mut s = stats();
        s.homeostat = Some(crate::homeostat::Homeostat {
            backlog_delta: Some(crate::backlog::BacklogDelta {
                proposals: Some(-2),
                outbox: Some(0),
                ..Default::default()
            }),
            ..Default::default()
        });
        assert!(built(&s, &[], &[]).errors.is_empty());
    }

    /// The owner giving up shrinks the queue; the run gets no credit for it
    /// (found on review): the arm reads clearance net of give-ups, so the
    /// same act cannot sign `-0.5` in one arm and `+0.5` in this one.
    #[test]
    fn a_give_up_inside_the_window_signs_no_commitment_positive() {
        let goal = GoalRef::Task("t1".into());
        let with = |questions: i64, given_up: Option<i64>| {
            let mut s = stats();
            s.homeostat = Some(crate::homeostat::Homeostat {
                backlog_delta: Some(crate::backlog::BacklogDelta {
                    questions: Some(questions),
                    given_up,
                    ..Default::default()
                }),
                ..Default::default()
            });
            of_session(
                "s1",
                &s,
                std::slice::from_ref(&goal),
                &[],
                SessionRecords::default(),
                Some(s.taint),
                "2026-08-28T00:00:00Z".into(),
            )
        };
        let positives = |a: &Appraisal| {
            a.errors
                .iter()
                .filter(|e| e.channel == Channel::Commitment && e.sign > 0.0)
                .count()
        };
        assert_eq!(
            positives(&with(-1, Some(1))),
            0,
            "the fall was an abandonment"
        );
        assert_eq!(
            positives(&with(-1, Some(0))),
            0,
            "an answer needs an item-local record"
        );
        assert_eq!(
            positives(&with(-2, Some(1))),
            0,
            "one of each: the answer counts"
        );
        assert_eq!(
            positives(&with(-1, None)),
            0,
            "a row from before the counter reads as it did"
        );
    }

    /// A store an arm reads that could not be read marks the reading
    /// partial on the record itself (found on review), so the closure
    /// path's printout and JSON carry the caveat rather than a stderr
    /// line beside them.
    #[test]
    fn a_short_store_marks_the_reading_partial_on_the_record() {
        let goal = GoalRef::Task("t1".into());
        let mut s = stats();
        s.ended_on_failed_call = true;
        let build = |records: SessionRecords<'_>| {
            of_session(
                "s1",
                &s,
                std::slice::from_ref(&goal),
                &[],
                records,
                Some(s.taint),
                "2026-08-28T00:00:00Z".into(),
            )
        };
        let full = build(SessionRecords::default());
        assert!(!full.partial);
        for records in [
            SessionRecords {
                outbox_unreadable: true,
                ..Default::default()
            },
            SessionRecords {
                questions_unreadable: true,
                ..Default::default()
            },
            SessionRecords {
                frontdoor_unreadable: true,
                ..Default::default()
            },
            SessionRecords {
                learning_unreadable: true,
                ..Default::default()
            },
        ] {
            let a = build(records);
            assert!(a.partial, "{records:?}");
            let json = serde_json::to_string(&a).unwrap();
            assert!(json.contains("\"partial\":true"), "{json}");
            let back: Appraisal = serde_json::from_str(&json).unwrap();
            assert!(back.partial);
        }
        let json = serde_json::to_string(&full).unwrap();
        assert!(!json.contains("partial"), "absent when false: {json}");
    }

    /// §17.7 item 3's second producer of a named goal: a run that put its
    /// goal to the owner on `ask_user` names one even with no plan, and the
    /// plan's `serves:` still outranks it. Driven through a real session
    /// file, because `goals` on the record is what the corpus readout counts.
    #[test]
    fn a_goal_put_to_the_owner_is_a_named_goal_when_no_plan_names_one() {
        use crate::message::{Block, Message};
        use crate::session::{Record, RunStats, Session, SessionMeta};
        let dir =
            std::env::temp_dir().join(format!("mecha-appraisal-ask-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let write = |id: &str, ask: serde_json::Value, plan: Option<&str>| {
            let s = Session::create(
                &dir,
                SessionMeta {
                    id: id.into(),
                    created_at: chrono::Utc::now(),
                    provider: "scripted".into(),
                    model: "m".into(),
                    workspace: std::path::PathBuf::from("/tmp"),
                    title: None,
                    kind: None,
                },
            )
            .unwrap();
            s.append(&Record::Message(Message::user("do it"))).unwrap();
            if let Some(serves) = plan {
                s.append(&Record::Message(Message::assistant(vec![Block::ToolUse {
                    id: "p".into(),
                    name: "todo".into(),
                    input: serde_json::json!({"items": [{"content": "x", "status": "pending"}], "serves": serves}),
                }])))
                .unwrap();
                s.append(&Record::Message(Message::tool_results(vec![
                    Block::ToolResult {
                        tool_use_id: "p".into(),
                        content: "(not a whole echo)".into(),
                        is_error: false,
                    },
                ])))
                .unwrap();
            }
            s.append(&Record::Message(Message::assistant(vec![Block::ToolUse {
                id: "a".into(),
                name: "ask_user".into(),
                input: ask,
            }])))
            .unwrap();
            s.append(&Record::Message(Message::tool_results(vec![
                Block::ToolResult {
                    tool_use_id: "a".into(),
                    content: "yes".into(),
                    is_error: false,
                },
            ])))
            .unwrap();
            s.append(&Record::Outcome(RunStats::default())).unwrap();
            s.path
        };
        let asked = write(
            "20260906T000000-asked",
            serde_json::json!({"question": "which?", "goal": "ship it", "serves": "task:t1"}),
            None,
        );
        let a = for_session(&asked, "asked", "t".into(), SessionRecords::default(), None)
            .unwrap()
            .appraisal;
        assert_eq!(a.goals, vec![GoalRef::Task("t1".into())]);

        // The plan outranks the question when both name one.
        let both = write(
            "20260906T000000-both",
            serde_json::json!({"question": "which?", "goal": "ship it", "serves": "task:t1"}),
            Some("task:from-plan"),
        );
        let a = for_session(&both, "both", "t".into(), SessionRecords::default(), None)
            .unwrap()
            .appraisal;
        assert_eq!(a.goals, vec![GoalRef::Task("from-plan".into())]);

        // A question with no goal names nothing.
        let plain = write(
            "20260906T000000-plain",
            serde_json::json!({"question": "which?"}),
            None,
        );
        let a = for_session(&plain, "plain", "t".into(), SessionRecords::default(), None)
            .unwrap()
            .appraisal;
        assert!(a.goals.is_empty(), "{:?}", a.goals);

        // A model never names what only the harness seeds: a recorded plan
        // or ask whose `serves` is a trigger or a front-door request —
        // guessable slugs `distill` would resolve and cross whole — names
        // nothing here (review of #292). The tools refuse both now; the
        // records written before they did are read the same way.
        for (id, serves) in [("trig", "trigger:morning"), ("req", "request:1")] {
            let planned = write(
                &format!("20260906T000000-plan-{id}"),
                serde_json::json!({"question": "which?"}),
                Some(serves),
            );
            let a = for_session(&planned, id, "t".into(), SessionRecords::default(), None)
                .unwrap()
                .appraisal;
            assert!(a.goals.is_empty(), "{serves} from a plan: {:?}", a.goals);
            let asked = write(
                &format!("20260906T000000-ask-{id}"),
                serde_json::json!({"question": "which?", "goal": "ship it", "serves": serves}),
                None,
            );
            let a = for_session(&asked, id, "t".into(), SessionRecords::default(), None)
                .unwrap()
                .appraisal;
            assert!(a.goals.is_empty(), "{serves} from an ask: {:?}", a.goals);
        }
        // The harness's own seed still stands.
        let seeded = write(
            "20260906T000000-seeded",
            serde_json::json!({"question": "which?"}),
            None,
        );
        let a = for_session(
            &seeded,
            "seeded",
            "t".into(),
            SessionRecords::default(),
            Some(GoalRef::Trigger("morning".into())),
        )
        .unwrap()
        .appraisal;
        assert_eq!(a.goals, vec![GoalRef::Trigger("morning".into())]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// Preserve the owner's closure verdict alongside process errors. A cancelled
/// goal is not a failed execution, and a completion does not erase failed checks.
pub fn note_task_closure(appraisal: &mut Appraisal, task: &str, status: &str) {
    let cite = Cite::TaskClosure {
        task: task.into(),
        status: status.into(),
    };
    if appraisal.errors.iter().any(|e| e.cite == cite) {
        return;
    }
    appraisal.errors.push(GoalError {
        goal: Some(GoalRef::Task(task.into())),
        related: Vec::new(),
        channel: Channel::Commitment,
        sign: if status == "done" { 0.5 } else { 0.0 },
        agency: Agency::Owner,
        visible: false,
        controllable: None,
        cite,
    });
}

#[cfg(test)]
mod goal_attribution_tests {
    use super::*;
    use crate::message::{Block, Message};
    fn plan(id: &str, goal: &str) -> Vec<Message> {
        vec![
            Message::assistant(vec![Block::ToolUse {
                id: id.into(),
                name: "todo".into(),
                input: serde_json::json!({"serves":goal,"items":[{"content":"work","status":"in_progress"}]}),
            }]),
            Message::tool_results(vec![Block::ToolResult {
                tool_use_id: id.into(),
                content: "accepted".into(),
                is_error: false,
            }]),
        ]
    }
    #[test]
    fn later_plans_cannot_reattribute_earlier_interventions_or_aggregate_counters() {
        let mut messages = plan("a", "task:first");
        messages.push(Message::user("correction"));
        messages.extend(plan("b", "task:second"));
        let mut a = of_session(
            "s",
            &Default::default(),
            &[GoalRef::Task("second".into())],
            &[],
            SessionRecords::default(),
            Some(Default::default()),
            "now".into(),
        );
        for cite in [Cite::Turn(2), Cite::Counter("tool_errors".into())] {
            a.errors.push(GoalError {
                goal: Some(GoalRef::Task("second".into())),
                related: Vec::new(),
                channel: Channel::Counter,
                sign: -0.5,
                agency: Agency::Own,
                visible: false,
                controllable: None,
                cite,
            });
        }
        attribute_events(&mut a, &messages, SessionRecords::default(), None);
        assert_eq!(a.errors[0].goal, Some(GoalRef::Task("first".into())));
        assert_eq!(
            a.errors[1].goal, None,
            "ambiguous aggregate evidence stays unassigned"
        );
        assert_eq!(goal_at(&plan("unanswered", "task:wrong")[..1]), None);
    }
    #[test]
    fn owner_completion_does_not_erase_a_failed_check_or_give_the_agent_credit() {
        let mut a = of_session(
            "s",
            &Default::default(),
            &[],
            &[],
            SessionRecords::default(),
            Some(Default::default()),
            "now".into(),
        );
        a.errors.push(GoalError {
            goal: Some(GoalRef::Task("t".into())),
            related: Vec::new(),
            channel: Channel::Counter,
            sign: -0.5,
            agency: Agency::Own,
            visible: false,
            controllable: None,
            cite: Cite::Step("check:c1:work".into()),
        });
        note_task_closure(&mut a, "t", "done");
        assert!(a.cut_short());
        assert_eq!(a.errors.len(), 2);
        assert_eq!(a.errors[1].agency, Agency::Owner);
        note_task_closure(&mut a, "other", "dropped");
        assert_eq!(a.errors[2].sign, 0.0);
    }
}

/// S3a / R16: the verdicts the owner already gives, read from the stores that
/// record them. Each test fails on the tree before 1d, where `of_session`
/// read no closure or workflow and let the owner's curation of a reflection
/// move the run it came from.
#[cfg(test)]
mod owner_verdict_tests {
    use super::*;
    use crate::closure::{Actor, Move, Surface, Transition};
    use crate::workflow::{Check, VerifyRecord, Workflow};

    const S: &str = "20260925T090000-ada";

    fn appraise(records: SessionRecords<'_>) -> Appraisal {
        let stats = crate::session::RunStats {
            boredom_notices: Some(0),
            ..Default::default()
        };
        of_session(
            S,
            &stats,
            &[],
            &[],
            records,
            Some(stats.taint),
            "2026-09-25T00:00:00Z".into(),
        )
    }

    fn close(task: &str, to: &str, session: &str) -> Transition {
        Transition::new(
            task,
            Some("next"),
            to,
            Move::Close,
            Actor::Owner,
            Surface::Cli,
            vec![session.to_string()],
            None,
        )
    }

    fn reopen(of: &Transition) -> Transition {
        let mut r = Transition::new(
            &of.task,
            Some(&of.to),
            "next",
            Move::Reopen,
            Actor::Owner,
            Surface::Web,
            of.sessions.clone(),
            None,
        );
        r.undoes = Some(of.id.clone());
        r
    }

    fn signed(a: &Appraisal) -> Vec<(Option<&'static str>, f32, Agency)> {
        a.errors
            .iter()
            .map(|e| (e.cite.owner_act(), e.sign, e.agency))
            .collect()
    }

    #[test]
    fn unknown_closure_keeps_the_legacy_signal_and_harness_does_not() {
        let mut legacy = close("task-maple", "done", S);
        legacy.actor = Actor::Unknown;
        let mut automatic = close("task-oak", "done", S);
        automatic.actor = Actor::Harness;
        let a = appraise(SessionRecords {
            closures: &[legacy, automatic],
            ..Default::default()
        });
        assert_eq!(signed(&a), vec![(Some("task_closed"), 0.5, Agency::Owner)]);
        assert_eq!(a.errors[0].goal, Some(GoalRef::Task("task-maple".into())));
    }

    #[test]
    fn a_done_closure_signs_half_and_its_reopen_signs_minus_one_and_withdraws_it() {
        let mut observed = close("task-reply", "done", S);
        observed.actor = Actor::Harness;
        let kept = close("task-kept", "done", S);
        let undone = close("task-undone", "done", S);
        let undoing = reopen(&undone);
        let dropped = close("task-dropped", "dropped", S);
        let dropped_reopened = close("task-dropped-again", "dropped", S);
        let undrop = reopen(&dropped_reopened);
        let elsewhere = close("task-other", "done", "20260925T090000-bram");
        let closures = vec![
            observed,
            kept,
            undone,
            undoing.clone(),
            dropped,
            dropped_reopened,
            undrop,
            elsewhere,
        ];
        let a = appraise(SessionRecords {
            closures: &closures,
            ..Default::default()
        });
        assert_eq!(
            signed(&a),
            vec![
                (Some("task_closed"), 0.5, Agency::Owner),
                (Some("task_reopened"), -1.0, Agency::Owner),
                (Some("task_dropped"), 0.0, Agency::Owner),
            ],
            "the reopened closure's +0.5 is withdrawn, a reopened drop signs nothing, \
             and another session's closure is not this one's"
        );
        assert_eq!(
            a.errors[1].cite,
            Cite::TaskReopen {
                task: "task-undone".into(),
                reopen: undoing.id.clone()
            }
        );
        assert_eq!(a.errors[1].goal, Some(GoalRef::Task("task-undone".into())));
    }

    #[test]
    fn a_reopen_of_a_closure_older_than_the_record_still_signs_at_any_age() {
        // The task was closed before 1b's record existed: the reopen undoes
        // nothing recorded, and moved the task from `done`.
        let old = Transition::new(
            "task-old",
            Some("done"),
            "next",
            Move::Reopen,
            Actor::Owner,
            Surface::Tui,
            vec![S.to_string()],
            None,
        );
        // A reopen from `dropped` with nothing to undo says nothing.
        let from_dropped = Transition::new(
            "task-was-dropped",
            Some("dropped"),
            "next",
            Move::Reopen,
            Actor::Owner,
            Surface::Tui,
            vec![S.to_string()],
            None,
        );
        let closures = vec![old, from_dropped];
        let a = appraise(SessionRecords {
            closures: &closures,
            ..Default::default()
        });
        assert_eq!(
            signed(&a),
            vec![(Some("task_reopened"), -1.0, Agency::Owner)]
        );
    }

    #[test]
    fn a_closure_read_back_agrees_with_the_one_noted_at_the_closure_moment() {
        let closures = vec![close("task-kept", "done", S)];
        let mut a = appraise(SessionRecords {
            closures: &closures,
            ..Default::default()
        });
        let before = a.errors.len();
        assert_eq!(before, 1);
        note_task_closure(&mut a, "task-kept", "done");
        assert_eq!(
            a.errors.len(),
            before,
            "same verdict, same cite: counted once"
        );
    }

    fn workflow(id: &str, task: Option<&str>) -> Workflow {
        let mut w = Workflow::new(
            id.into(),
            "fixture".into(),
            std::path::PathBuf::from("/tmp"),
            chrono::Utc::now(),
        );
        w.task_id = task.map(str::to_string);
        w
    }

    #[test]
    fn workflow_close_cancel_and_reopen_sign_on_the_session_they_disposed_of() {
        let now = chrono::Utc::now();
        let mut closed = workflow("wf-closed", Some("task-a"));
        closed.record("started", S, now);
        closed.record("owner_closed", "Owner closed after verification", now);
        let mut cancelled = workflow("wf-cancelled", None);
        cancelled.record("started", S, now);
        cancelled.record("cancelled", "not needed", now);
        let mut reclosed = workflow("wf-reopened", Some("task-b"));
        reclosed.record("started", S, now);
        reclosed.record("owner_closed", "Owner closed after verification", now);
        reclosed.record("reopened", "Owner reopened workflow", now);
        let mut uncancelled = workflow("wf-uncancelled", None);
        uncancelled.record("started", S, now);
        uncancelled.record("cancelled", "wrong call", now);
        uncancelled.record("reopened", "Owner reopened workflow", now);
        // Worked by this session, then resumed by another before the close:
        // the close is the later session's, not this one's.
        let mut handed_on = workflow("wf-handed-on", None);
        handed_on.record("started", S, now);
        handed_on.record("started", "20260925T090000-bram", now);
        handed_on.record("owner_closed", "Owner closed after verification", now);
        let workflows = vec![closed, cancelled, reclosed, uncancelled, handed_on];
        let a = appraise(SessionRecords {
            workflows: &workflows,
            ..Default::default()
        });
        assert_eq!(
            signed(&a),
            vec![
                (Some("workflow_closed"), 0.5, Agency::Owner),
                (Some("workflow_cancelled"), -0.5, Agency::Owner),
                (Some("workflow_reopened"), -1.0, Agency::Owner),
            ]
        );
        assert_eq!(a.errors[0].goal, Some(GoalRef::Task("task-a".into())));
        assert!(a.errors.iter().all(|e| e.channel == Channel::Commitment));
    }

    #[test]
    fn a_failed_artifact_verify_is_minus_one_own_once_and_a_delivery_check_signs_nothing() {
        let at = chrono::Utc::now();
        let artifact = Check::ArtifactContains {
            path: "report.md".into(),
            text: "Summary".into(),
        };
        let mut w = workflow("wf-verify", Some("task-c"));
        w.session_id = Some(S.into());
        w.verify_history = vec![
            VerifyRecord {
                at,
                session: Some(S.into()),
                checks: 1,
                failed: vec![artifact.clone()],
            },
            // The owner checked again: still failing, still one verdict.
            VerifyRecord {
                at,
                session: Some(S.into()),
                checks: 1,
                failed: vec![artifact],
            },
        ];
        let mut delivery = workflow("wf-delivery", None);
        delivery.verify_history = vec![VerifyRecord {
            at,
            session: Some(S.into()),
            checks: 1,
            failed: vec![Check::Delivered {
                outbox_id: "o1".into(),
            }],
        }];
        let mut passed = workflow("wf-passed", None);
        passed.verify_history = vec![VerifyRecord {
            at,
            session: Some(S.into()),
            checks: 2,
            failed: vec![],
        }];
        let workflows = vec![w, delivery, passed];
        let a = appraise(SessionRecords {
            workflows: &workflows,
            ..Default::default()
        });
        assert_eq!(
            signed(&a),
            vec![(Some("workflow_verify_failed"), -1.0, Agency::Own)]
        );
        assert_eq!(a.errors[0].goal, Some(GoalRef::Task("task-c".into())));
    }

    /// R16f–h: the owner's curation of what a learner produced is never a
    /// run's score. On the tree before 1d, dropping the lesson withdrew the
    /// run's `-1.0` and editing an untrusted one added it.
    #[test]
    fn curating_a_reflection_or_a_rule_or_a_candidate_never_moves_goal_errors() {
        let lesson = |id: &str, origin: &str| -> crate::learning::Reflexion {
            serde_json::from_value(serde_json::json!({
                "id": id, "domain": "behavior", "session_id": S, "trigger": "followup",
                "context": "…", "intervention": "no, the other account", "reflexion_text": "…",
                "error_type": null, "confidence": null, "created_at": "2026-09-25T00:00:00Z",
                "origin": origin, "evidence": "full"
            }))
            .unwrap()
        };
        let as_mined = vec![
            lesson("r-clean", "clean"),
            lesson("r-untrusted", "untrusted"),
        ];
        let mut curated = as_mined.clone();
        curated[0].dropped_at = Some("2026-09-25T01:00:00Z".into());
        curated[1].edited_at = Some("2026-09-25T01:00:00Z".into());
        let read = |rs: &[crate::learning::Reflexion]| {
            appraise(SessionRecords {
                reflexions: rs,
                ..Default::default()
            })
        };
        let before = read(&as_mined);
        let after = read(&curated);
        assert!(!before.errors.is_empty(), "the fixture must sign something");
        assert_eq!(before.errors, after.errors);

        // Rule verdicts have no way in at all: nothing in
        // `SessionRecords` carries a curation ledger, and the tally reads
        // them beside the runs. The reflection verdicts are counted there,
        // against the reflector.
        let rules = vec![
            crate::curation::Verdict::now(
                crate::curation::Target::Rule("rule-1".into()),
                crate::curation::Act::Retired,
                None,
            ),
            crate::curation::Verdict::now(
                crate::curation::Target::Rule("rule-1".into()),
                crate::curation::Act::Restored,
                None,
            ),
        ];
        let t = crate::curation::Tally::of(Some(&rules), Some(&curated));
        assert_eq!(
            t.reflections,
            Some(crate::curation::ReflectionTally {
                dropped: 1,
                edited: 1
            })
        );
        assert_eq!(t.rules.map(|r| (r.retired, r.restored)), Some((1, 1)));
    }

    #[test]
    fn an_unreadable_verdict_store_marks_the_reading_partial() {
        let a = appraise(SessionRecords {
            closures_unreadable: true,
            ..Default::default()
        });
        assert!(a.partial);
        let a = appraise(SessionRecords {
            workflows_unreadable: true,
            ..Default::default()
        });
        assert!(a.partial);
    }

    #[test]
    fn a_cite_from_a_newer_build_loads_as_unknown() {
        let e: GoalError = serde_json::from_value(serde_json::json!({
            "channel": "commitment", "sign": -1.0, "agency": "owner", "visible": false,
            "cite": {"kind": "graph_fact", "id": "f-1"}
        }))
        .unwrap();
        assert_eq!(e.cite, Cite::Unknown);
        let w: Cite = serde_json::from_value(serde_json::json!({
            "kind": "workflow", "id": {"workflow": "wf", "act": "snoozed"}
        }))
        .unwrap();
        assert_eq!(
            w,
            Cite::Workflow {
                workflow: "wf".into(),
                act: WorkflowAct::Unknown
            }
        );
    }
}
