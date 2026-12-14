//! The text appraisal of a session, stored — grounded before it is kept,
//! carrying its run's taint, and served clean-only to every reader but the
//! owner.
//!
//! `docs/APPRAISAL-WIRING-DESIGN.md` I1, row 2a-1. An appraisal is an
//! interpretation of meaning, in text (R17): what happened relative to what
//! the run was for, why, what it means for the goal and the owner, what to
//! expect next time. A few judgments are read out of it — good or bad per
//! goal, the pointers its factual claims rest on — because arithmetic needs
//! them; an emotion label, if the appraiser uses one, is a word inside the
//! prose and never a field. There is deliberately no scalar here: no
//! valence, no score, no confidence.
//!
//! This module is the store and nothing else. Its producer is the distiller,
//! extended (R25, row 2a-2): a follow-up turn on the episode call's own
//! conversation (`distill::Distiller::appraise`), run by `mecha distill`.
//!
//! (An appraisal made *during* a run is the one exception to the two rules
//! below, each bounded where it is made: [`AppraisalStore::record_in_run`]
//! keeps many a session in a ledger of its own, and
//! [`SessionEvidence::live`] is handed the loop's live taint.)
//!
//! **One appraisal per session.** The write door reads the ledger under its
//! lock and refuses a second record for a session already on it
//! ([`Recorded::AlreadyOnRecord`]) — the distill ledger and the graph push
//! can each fail after an appraisal was written, and a re-run must not
//! append the same session twice.
//!
//! **The write door grounds, then stamps provenance, then appends.**
//! [`AppraisalStore::record`] takes a [`Draft`] — the appraiser's unverified
//! output — and a [`SessionEvidence`] read from the transcript, never
//! constructed by a caller. Every factual [`Claim`] must cite a [`Pointer`]
//! that dereferences into what the run actually received
//! ([`crate::grounding::admit`], over the [`crate::grounding::calls`] walk):
//! a claim that does not is **dropped before storage** and counted by reason
//! on the record ([`Grounding`]), so an ungrounded claim is never stored as
//! fact and the record still says how many there were.
//!
//! **What a claim may rest on.** Two referents, both things the run
//! *received*: the result of a call the run issued (`result:<tool_use_id>`,
//! first seen wins and a stale marker never grounds — the walk's rule), and
//! an owner turn (`turn:<n>`, the user-role text of message `n` in
//! [`crate::session::Session::messages_ever`]'s order, with the harness's own
//! voice left out as the distiller's renderer leaves it out). The agent's own
//! words are not a referent: everything a model says about its own work is
//! hearsay, and a claim grounded in the assistant's "I sent it" would be
//! certified by the thing it claims. A pointer kind this build cannot read
//! is kept verbatim ([`Pointer::Unread`]) and grounds nothing, and a
//! comparison (`comparison:<id>`) is not something the run received either.
//!
//! **The losing arm teaches** (O3, row 2d-3). A decided point-wise
//! comparison's losing arm is written into its session's appraisal as a
//! [`Counterfactual`] — a side record in `counterfactuals.jsonl`, joined by
//! the appraisal's id, so the appraisal itself is never rewritten. Its text
//! is the harness's, rendered from the comparison's typed record; it rests on
//! the comparison by [`Pointer::Comparison`], dereferenced through
//! [`crate::grounding::admit`]; and it carries the appraisal's provenance.
//! The clean door does not serve it.
//!
//! **Provenance is read, never supplied** (R18). The record carries the taint
//! covering the session's last message and the [`Origin`] classified from
//! it by [`crate::learning::classify_origin`] — the learning gate's own rule,
//! so no checkpoint after the last message is unknown, and unknown is
//! untrusted. A tainted session's appraisal is **stored**, not refused: it is
//! the owner's to read.
//!
//! **Two read doors, and the split is in the type** (R19). Learning, memory
//! retrieval, and credit and tenure take [`Clean`] — a wrapper whose only
//! constructor is private to this module and admits a record whose stored
//! origin is clean *and* whose stored taint is recorded and untrusted-free.
//! [`AppraisalStore::clean`] is the only way to get one. The owner's
//! surfaces read every record through [`AppraisalStore::for_owner`], as
//! plain [`TextAppraisal`]s, which no clean consumer's signature accepts.
//!
//! **It is a wire format.** Closed enums degrade to `unknown`, optional
//! fields default, an origin word this build cannot read loads as untrusted,
//! a goal of an unknown kind loads as no goal, and a torn line costs that
//! line — counted, so a reader can say the store was not fully read. An
//! unreadable file is an error, not an empty store.

use crate::agent::Taint;
use crate::goal::GoalRef;
use crate::learning::{classify_origin, Origin};
use crate::message::{Message, Role};
use crate::situation::Situation;
use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// The interpretation's ceiling. The distiller's episode is two to eight
/// sentences; an interpretation says more (what it meant, why, what next),
/// and still has to be read by a person and carried into a later prompt.
pub const INTERPRETATION_MAX_CHARS: usize = 2_000;
/// A factual claim is one statement, not a paragraph.
pub const STATEMENT_MAX_CHARS: usize = 400;
/// Below this a quote matches by accident — a name, a date. Gossip's floor
/// (`grounding::admit` takes it as a parameter and suggests none), because
/// the failure it guards is the same: a quote short enough to be anywhere.
pub const QUOTE_MIN_CHARS: usize = 12;
/// A quote is evidence, not a copy channel. Containment is an
/// anti-fabrication check, not an anti-injection one — an instruction copied
/// verbatim is a literal span too — so the ceiling is applied before it
/// (`grounding::Refusal::QuoteTooLong`'s doc).
pub const QUOTE_MAX_CHARS: usize = 300;
/// Grounded claims kept per appraisal; grounded claims past it are dropped
/// as `over_cap`. Every offered claim is grounded first.
pub const MAX_CLAIMS: usize = 12;
/// Goals one appraisal may judge.
pub const MAX_JUDGMENTS: usize = 16;
/// How many unchecked assumptions a record keeps, and how long each half
/// (the state taken as true, the check that would settle it) may be.
pub const MAX_ASSUMED: usize = 4;
pub const ASSUMED_MAX_CHARS: usize = 300;
pub const PREDICTION_MAX_CHARS: usize = 400;
pub const HYPOTHESIS_MAX_CHARS: usize = 300;
pub const MAX_HYPOTHESES: usize = 3;
pub const LESSON_MAX_CHARS: usize = 400;
pub const MAX_LESSONS: usize = 3;

// ─── Pointers and claims ────────────────────────────────────────────────────

/// What a factual claim rests on, spelled as the referent's id in the
/// grounding packet: `result:<tool_use_id>`, `turn:<n>` or
/// `comparison:<id>`.
///
/// A flat string on the wire for `GoalRef`'s reason — the model writes it,
/// and one string is harder to get wrong than an object. Reading one back
/// never fails: a kind this build cannot read is kept verbatim as
/// [`Pointer::Unread`], round-trips, and grounds nothing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub enum Pointer {
    /// The result the model read for the call with this `tool_use_id`.
    Result(String),
    /// The owner's text in message `n` of `messages_ever`.
    Turn(usize),
    /// A stored comparison, by its id in `comparisons.jsonl` (row 2d-3,
    /// O3). Not something the run received, so it never grounds an
    /// appraiser's claim (dropped as `comparison_pointer`); it is what a
    /// [`Counterfactual`] rests on, dereferenced into the comparison store
    /// through [`crate::grounding::admit`] ([`Counterfactual::dereference`]).
    Comparison(String),
    /// A spelling this build cannot read — a newer kind, or junk.
    Unread(String),
}

impl Pointer {
    pub fn parse(s: &str) -> Pointer {
        let s = s.trim();
        match s.split_once(':') {
            Some(("result", id)) if !id.trim().is_empty() => Pointer::Result(id.trim().to_string()),
            Some(("comparison", id)) if !id.trim().is_empty() => {
                Pointer::Comparison(id.trim().to_string())
            }
            Some(("turn", n)) => match n.trim().parse::<usize>() {
                Ok(n) => Pointer::Turn(n),
                Err(_) => Pointer::Unread(s.to_string()),
            },
            _ => Pointer::Unread(s.to_string()),
        }
    }
}

impl std::fmt::Display for Pointer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Pointer::Result(id) => write!(f, "result:{id}"),
            Pointer::Turn(n) => write!(f, "turn:{n}"),
            Pointer::Comparison(id) => write!(f, "comparison:{id}"),
            Pointer::Unread(raw) => f.write_str(raw),
        }
    }
}

impl From<String> for Pointer {
    fn from(s: String) -> Pointer {
        Pointer::parse(&s)
    }
}

impl From<Pointer> for String {
    fn from(p: Pointer) -> String {
        p.to_string()
    }
}

/// A factual claim: what is asserted, what it rests on, and the literal
/// span of that referent it quotes. On a stored record every claim has been
/// admitted; on a [`Draft`] none has yet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Claim {
    #[serde(default)]
    pub statement: String,
    pub pointer: Pointer,
    #[serde(default)]
    pub quote: String,
}

/// The owner act the appraiser expects next time in this situation — a
/// closed set beside the prose prediction, drawn from R16's table of acts
/// the owner already performs, so row 2b-2 can score a prediction against
/// the recorded act with no model deciding (R27; the owner's ruling of
/// 2026-09-25). Scoring is 2b-2's; this is only the field.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExpectedAct {
    /// A draft released as written.
    ReleasedUnchanged,
    /// A draft the owner edited before it went.
    Edited,
    /// A draft the owner rejected.
    Rejected,
    /// A task or workflow the owner closed.
    Closed,
    /// A closure the owner undid.
    Reopened,
    /// The owner does nothing with the output.
    NoAct,
    /// A word a newer build wrote.
    #[serde(other)]
    Unknown,
}

impl ExpectedAct {
    /// The six words a producer may write, in R16's order.
    pub const ALL: [ExpectedAct; 6] = [
        ExpectedAct::ReleasedUnchanged,
        ExpectedAct::Edited,
        ExpectedAct::Rejected,
        ExpectedAct::Closed,
        ExpectedAct::Reopened,
        ExpectedAct::NoAct,
    ];

    pub fn wire(self) -> &'static str {
        match self {
            ExpectedAct::ReleasedUnchanged => "released_unchanged",
            ExpectedAct::Edited => "edited",
            ExpectedAct::Rejected => "rejected",
            ExpectedAct::Closed => "closed",
            ExpectedAct::Reopened => "reopened",
            ExpectedAct::NoAct => "no_act",
            ExpectedAct::Unknown => "unknown",
        }
    }

    /// A producer's word: one of [`Self::ALL`], or nothing — a word outside
    /// the set predicts nothing structurally, and is never stored as
    /// `unknown` (that variant is for a newer build's row).
    pub fn parse(word: &str) -> Option<ExpectedAct> {
        let word = word.trim().to_ascii_lowercase().replace([' ', '-'], "_");
        ExpectedAct::ALL.into_iter().find(|a| a.wire() == word)
    }
}

/// `expected_act` from the file, failing soft: absent or null is none, a
/// word this build cannot read is [`ExpectedAct::Unknown`], and a
/// non-string is unknown too rather than a failed row.
fn de_expected_act<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<ExpectedAct>, D::Error> {
    let v = Option::<serde_json::Value>::deserialize(d)?;
    Ok(match v {
        None | Some(serde_json::Value::Null) => None,
        Some(v) => Some(serde_json::from_value(v).unwrap_or(ExpectedAct::Unknown)),
    })
}

/// Which way an outcome bore on a goal: for it, against it, or not at all.
/// Nothing finer: a magnitude is a number, and a number is what R17 took
/// out of the appraisal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Bearing {
    Good,
    /// The outcome worked against the goal.
    Bad,
    /// The appraiser looked and found the goal untouched — said, where
    /// `Unknown` is not said. A build from before the word reads it as
    /// `Unknown`.
    Neutral,
    /// A word a newer build wrote, or a field the row lacks.
    #[default]
    #[serde(other)]
    Unknown,
}

impl Bearing {
    /// A producer's word. `advances` and `obstructs` are the words the ask
    /// uses beside `good` and `bad` (SITUATED-APPRAISAL-DESIGN §4): a model
    /// asked whether an outcome was "bad" for a goal it was not serving
    /// never said so, and is asked by the direction instead.
    pub fn parse(word: &str) -> Bearing {
        match word.trim().to_ascii_lowercase().as_str() {
            "good" | "advances" => Bearing::Good,
            "bad" | "obstructs" => Bearing::Bad,
            "none" | "neutral" => Bearing::Neutral,
            _ => Bearing::Unknown,
        }
    }
}

/// What the appraisal says to do next, from a closed set. A word, so a
/// reader can count it and a harness line can carry it without carrying
/// the appraiser's prose.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Implication {
    /// Carry on as planned.
    Proceed,
    /// Check something the run is taking as true before acting on it.
    Verify,
    /// The owner has to say.
    Ask,
    /// The approach no longer fits what happened.
    Replan,
    /// Keep the result as it stands; nothing further is called for.
    Keep,
    /// A word a newer build wrote.
    #[serde(other)]
    Unknown,
}

impl Implication {
    pub const ALL: [Implication; 5] = [
        Implication::Proceed,
        Implication::Verify,
        Implication::Ask,
        Implication::Replan,
        Implication::Keep,
    ];

    pub fn wire(self) -> &'static str {
        match self {
            Implication::Proceed => "proceed",
            Implication::Verify => "verify",
            Implication::Ask => "ask",
            Implication::Replan => "replan",
            Implication::Keep => "keep",
            Implication::Unknown => "unknown",
        }
    }

    /// A producer's word: one of [`Self::ALL`], or nothing. Never stored as
    /// `unknown`, which is for a newer build's row.
    pub fn parse(word: &str) -> Option<Implication> {
        let word = word.trim().to_ascii_lowercase().replace([' ', '-'], "");
        Self::ALL.into_iter().find(|i| i.wire() == word)
    }
}

/// Where in a run an appraisal was made (SITUATED-APPRAISAL-DESIGN §5).
/// Computable from the run's own trace, never chosen by a model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PointKind {
    /// A tool result that was an error or empty.
    ResultNotOk,
    /// An owner turn after the conversation's first.
    OwnerTurn,
    /// Before a call that writes or sends.
    BeforeWrite,
    /// The end of the run.
    EndOfRun,
    /// A word a newer build wrote.
    #[serde(other)]
    Unknown,
}

/// The decision point a record made during a run was made at. Absent on a
/// record made after the session ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DecisionPoint {
    pub kind: PointKind,
    /// How many model turns this run had finished when it was made, from
    /// 0. The run's count, not the conversation's: a later run of the same
    /// session starts again at 0, and `messages` is what places a record
    /// in the conversation.
    #[serde(default)]
    pub turn: usize,
    /// How many messages the conversation held. A `turn:<n>` pointer on
    /// this record indexes that list as it stood, which is the transcript's
    /// only until a compaction rewrites it.
    #[serde(default)]
    pub messages: usize,
}

/// Where a record made during a run stands among what the conversation had
/// *received*, so a later reader can find what arrived after it in the
/// session's transcript (`expectation.rs`). Written by the harness from the
/// messages the record's claims were grounded against, never by a model.
///
/// A result's id and a count, never an index into a message list: the
/// transcript's full list is a union across compactions with repeats
/// folded, and an index into the live list names nothing there.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Placed {
    /// The call whose result was the last one the conversation held.
    /// `None` when it held none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<String>,
    /// How many owner turns the conversation held after that result: all
    /// of them where `after` is `None`. No default, and that is what makes
    /// a shape this build cannot read *absent*: with every field defaulted
    /// any object would load as "stood at the start of the conversation",
    /// and its expectation would be judged against events from before it.
    pub owner_turns: usize,
}

fn de_placed<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Placed>, D::Error> {
    let v = serde_json::Value::deserialize(d)?;
    Ok(serde_json::from_value(v).ok())
}

#[cfg(test)]
mod placed_tests {
    use super::*;

    #[derive(Deserialize)]
    struct Row {
        #[serde(default, deserialize_with = "de_placed")]
        placed: Option<Placed>,
    }

    /// A place of a shape this build cannot read is no place, never the
    /// start of the conversation (found on review of #990).
    #[test]
    fn a_place_this_build_cannot_read_is_absent() {
        let read = |json: &str| serde_json::from_str::<Row>(json).unwrap().placed;
        for unread in [
            r#"{"placed": {"anchor": "c1", "turns": 2}}"#,
            r#"{"placed": {}}"#,
            r#"{"placed": {"after": "c1"}}"#,
            r#"{"placed": "c1"}"#,
            r#"{}"#,
        ] {
            assert_eq!(read(unread), None, "{unread}");
        }
        let written = Placed {
            after: None,
            owner_turns: 0,
        };
        let json = format!(
            r#"{{"placed": {}}}"#,
            serde_json::to_string(&written).unwrap()
        );
        assert_eq!(read(&json), Some(written));
        assert_eq!(
            read(r#"{"placed": {"after": "c1", "owner_turns": 2, "later_field": true}}"#),
            Some(Placed {
                after: Some("c1".into()),
                owner_turns: 2
            })
        );
    }
}

/// What would settle the record's prediction, so a harness knows when it
/// can be judged and from what.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExpectationKind {
    /// The next result the run receives.
    NextResult,
    /// What the owner does with the output.
    OwnerAct,
    /// Nothing the harness records would settle it.
    Uncheckable,
    /// A word a newer build wrote.
    #[serde(other)]
    Unknown,
}

impl ExpectationKind {
    pub const ALL: [ExpectationKind; 3] = [
        ExpectationKind::NextResult,
        ExpectationKind::OwnerAct,
        ExpectationKind::Uncheckable,
    ];

    pub fn wire(self) -> &'static str {
        match self {
            ExpectationKind::NextResult => "next_result",
            ExpectationKind::OwnerAct => "owner_act",
            ExpectationKind::Uncheckable => "uncheckable",
            ExpectationKind::Unknown => "unknown",
        }
    }

    pub fn parse(word: &str) -> Option<ExpectationKind> {
        let word = word.trim().to_ascii_lowercase().replace([' ', '-'], "_");
        Self::ALL.into_iter().find(|k| k.wire() == word)
    }
}

/// A closed word from the file, read leniently: a word this build cannot
/// read is the type's `unknown`, and a value that is no string at all is
/// absent — never a failed row.
fn de_word<'de, D, T>(d: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned,
{
    let v = serde_json::Value::deserialize(d)?;
    Ok(match v {
        serde_json::Value::String(_) => serde_json::from_value(v).ok(),
        _ => None,
    })
}

/// A decision point this build can read as one, or nothing: a point of a
/// shape a later build wrote costs the row its point and never the row.
fn de_point<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<DecisionPoint>, D::Error> {
    Ok(serde_json::from_value(serde_json::Value::deserialize(d)?).ok())
}

/// Something the run treated as true without having checked, and the check
/// that would settle it. The appraiser's reading, not a grounded claim: it
/// names what is *missing* from the referents, so there is nothing for it
/// to dereference into.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Assumption {
    #[serde(default, deserialize_with = "de_text")]
    pub state: String,
    #[serde(
        default,
        skip_serializing_if = "String::is_empty",
        deserialize_with = "de_text"
    )]
    pub check: String,
}

/// Text from the file, or nothing: a value that is no string is empty,
/// never a failed row.
fn de_text<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    Ok(match serde_json::Value::deserialize(d)? {
        serde_json::Value::String(s) => s,
        _ => String::new(),
    })
}

/// Good or bad for one goal the run bore on, and the claims that say so.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Judgment {
    /// `None` on read when the stored goal is of a kind this build cannot
    /// read — the reference is lost, the judgment is kept.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::goal::de_lenient"
    )]
    pub goal: Option<GoalRef>,
    #[serde(default)]
    pub bearing: Bearing,
    /// Indices into the record's `claims`. On a draft they index the
    /// draft's claims; the write door renumbers them to the claims it kept
    /// and drops any that pointed at a claim it did not, so a judgment can
    /// end with no grounded support — visible as an empty list, never as a
    /// dangling index.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub because: Vec<usize>,
}

/// What the appraiser wrote, before grounding. A producer builds one; only
/// [`AppraisalStore::record`] turns it into a stored record.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Draft {
    /// The interpretation, in prose. Empty is refused: there is nothing to
    /// keep.
    pub interpretation: String,
    pub judgments: Vec<Judgment>,
    pub claims: Vec<Claim>,
    /// What to expect next time in this situation — scored when next time
    /// comes (X5, row 2b).
    pub prediction: Option<String>,
    /// The owner act expected next time, from R16's closed set — what 2b-2
    /// scores the prediction by.
    pub expected_act: Option<ExpectedAct>,
    /// Written after the fact by `mecha distill --backfill-appraisals`, for
    /// a session distilled before the appraisal leg existed (ruling 3D→D,
    /// 2026-09-28). Set by the producer, never by a model; such a row
    /// carries no `expected_act`, because the outcome was already known when
    /// it was written — a prediction then is a postdiction. Nor any prose
    /// `prediction`, for the same reason: the store drops both.
    pub backfilled: bool,
    /// The harness did not ask for `expected_act` (ruling 1B,
    /// [`withholds_expectation`]) — set by the producer, never by a model,
    /// so a withheld prediction and one the appraiser simply left out are
    /// not the same `None`.
    pub expected_act_withheld: bool,
    /// Goal words the producer could not read as a pointer at all — counted
    /// on the record with the ones that did not resolve.
    pub unreadable_goals: usize,
    /// Entries of a judgment's `because` the producer could not read as an
    /// index: dropped there, counted on the record.
    pub unreadable_support: usize,
    /// Hypotheses and lessons the appraiser wrote as something other than
    /// a sentence, passed over by the parser.
    pub unreadable_notes: usize,
    /// What the owner's reactions suggest they want (I4) — hypotheses, never
    /// a goal the run serves.
    pub goal_hypotheses: Vec<String>,
    /// What to do differently, for the learner (row 2e) — clean records
    /// only reach it.
    pub lessons: Vec<String>,
    /// What the run took as true without checking.
    pub assumed: Vec<Assumption>,
    /// What to do next, from the closed set.
    pub implication: Option<Implication>,
    /// What would settle `prediction`.
    pub expectation_kind: Option<ExpectationKind>,
    /// The goals the harness listed and asked a bearing for — set by the
    /// producer, never by a model. The store counts the ones no judgment
    /// names; it does not write a judgment the appraiser did not.
    pub goals_asked: Vec<GoalRef>,
}

// ─── Provenance and the grounding packet ────────────────────────────────────

/// What the transcript says about a session, read once, for the write door:
/// its provenance, its anchor and situation, and the packet a claim must
/// dereference into. Fields are private — a caller cannot assert clean.
#[derive(Debug, Clone)]
pub struct SessionEvidence {
    session_id: String,
    taint: Option<Taint>,
    origin: Origin,
    anchor: Option<GoalRef>,
    situation: Option<Situation>,
    packet: Vec<crate::grounding::Evidence>,
    /// When the transcript was last written, taken as the read happened —
    /// the session's end as appraised (R37's window opens here). `None`
    /// where the file system could not say.
    ended_at: Option<DateTime<Utc>>,
    /// The run called a [`TASK_LINKING_TOOLS`] tool — over every message it
    /// ever had, not the post-compaction list: a task call a summarising
    /// compaction evicted still tied the session to the task (review of
    /// #378). Ruling 1B's write-time test reads it.
    touched_tasks: bool,
    /// Where the snapshot stands among what the conversation received:
    /// only on the evidence of a run in flight ([`Self::live`]).
    #[cfg_attr(not(feature = "memory-prototype"), allow(dead_code))]
    placed: Option<Placed>,
}

impl SessionEvidence {
    /// Read a transcript file **once**: the one-pass
    /// [`crate::session::Session::parse`] for provenance, anchor and run
    /// config, and [`crate::session::Session::messages_ever`] over the same
    /// bytes for the referents — what compaction later evicted was still
    /// received. One read, because two reads of a session still being
    /// appended to are two snapshots: provenance from the first and
    /// referents from the second would stamp clean a record whose packet
    /// holds an untrusted result the first never covered (found on review
    /// of #308). No constructor a command can reach takes a caller's message
    /// list or a caller's taint; [`Self::live`] takes both from the loop,
    /// in one call, and is private to the crate.
    pub fn read(path: &Path) -> Result<SessionEvidence> {
        Ok(SessionEvidence::read_with_transcript(path)?.1)
    }

    /// [`Self::read`], handing back the parsed transcript it read the
    /// evidence from — for a producer that must show a model the same
    /// snapshot the record's provenance describes. `mecha distill` renders
    /// the transcript the appraiser reads from this one read: a second read
    /// of a session still being appended to could show the model an
    /// untrusted result the evidence never covered, and the record would be
    /// stamped clean over it (the #308 review's two-snapshot hole, one layer
    /// out).
    pub fn read_with_transcript(
        path: &Path,
    ) -> Result<(crate::session::Transcript, SessionEvidence)> {
        let text =
            std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        // After the read, so it is no earlier than the last append the read
        // saw: an append-only transcript's last write is the session's end.
        let ended_at = std::fs::metadata(path)
            .and_then(|m| m.modified())
            .ok()
            .map(DateTime::<Utc>::from);
        Self::from_transcript_text(path, &text, ended_at)
    }

    /// Host adapters must derive digest, provenance and appraisal from one read.
    /// This seam deliberately stays crate-private: callers cannot claim taint.
    pub(crate) fn from_transcript_text(
        path: &Path,
        text: &str,
        ended_at: Option<DateTime<Utc>>,
    ) -> Result<(crate::session::Transcript, SessionEvidence)> {
        let transcript = crate::session::Session::parse(path, text)?;
        let ever = crate::session::Session::messages_ever(text);
        let programs = crate::tool::code::record::ever(text, &transcript.meta.id);
        let mut evidence = SessionEvidence::of(&transcript, &ever, &programs);
        evidence.ended_at = ended_at;
        Ok((transcript, evidence))
    }

    /// Both views are of one text, read once by [`Self::read`]; `programs`
    /// are what its programs read (`tool::code::record::ever`).
    fn of(
        transcript: &crate::session::Transcript,
        ever: &[Message],
        programs: &[crate::tool::code::record::ProgramCall],
    ) -> SessionEvidence {
        // Taint only grows, so the checkpoint covering the last message
        // covers the session; none after it is unknown, which is untrusted.
        let messages = transcript.convo.messages.len();
        let taint = (messages > 0)
            .then(|| transcript.taint_timeline.covering(messages - 1))
            .flatten();
        // The run's situation, from the last run record's matched keys —
        // the goal included, so a reader keyed on the same situation and
        // goal (I2) has the key the block was matched toward — `None` when
        // no config was recorded: unknown, never the empty-keyed scope,
        // which is standing and would match every run.
        let situation = transcript.configs.last().map(Situation::of_record);
        SessionEvidence {
            session_id: transcript.meta.id.clone(),
            taint,
            origin: classify_origin(taint),
            anchor: transcript.convo.goal_anchor.clone(),
            situation,
            packet: packet(ever, programs),
            ended_at: None,
            touched_tasks: touched_tasks(ever),
            placed: None,
        }
    }

    /// The evidence of a run in flight, for an appraisal made at a decision
    /// point (SITUATED-APPRAISAL-DESIGN §5). The taint is the live
    /// conversation's, handed in, because the recorded timeline has no
    /// checkpoint yet for the turn in flight and would answer with the turn
    /// before it: clean, when the result that is the decision point has
    /// just made the conversation untrusted. Reachable only from the loop's
    /// own appraiser, and its record goes to the in-run ledger
    /// ([`AppraisalStore::record_in_run`]), never the nightly one.
    #[cfg(feature = "memory-prototype")]
    pub(crate) fn live(
        session_id: &str,
        messages: &[Message],
        taint: Taint,
        anchor: Option<GoalRef>,
    ) -> SessionEvidence {
        SessionEvidence {
            session_id: session_id.to_string(),
            taint: Some(taint),
            origin: classify_origin(Some(taint)),
            anchor,
            situation: None,
            packet: packet(messages, &[]),
            ended_at: None,
            touched_tasks: touched_tasks(messages),
            placed: Some(crate::expectation::place(messages)),
        }
    }

    pub fn session_id(&self) -> &str {
        &self.session_id
    }

    /// When the transcript was last written, as the read happened — the
    /// session's end as appraised. `None` where the file system could not
    /// say.
    pub fn ended_at(&self) -> Option<DateTime<Utc>> {
        self.ended_at
    }

    /// Whether the run ever called a task-linking tool, compaction or not.
    pub fn touched_tasks(&self) -> bool {
        self.touched_tasks
    }

    pub fn origin(&self) -> Origin {
        self.origin
    }

    pub fn taint(&self) -> Option<Taint> {
        self.taint
    }

    /// The referent ids a claim may cite, in packet order — what a producer
    /// shows the appraiser beside the transcript.
    pub fn referent_ids(&self) -> impl Iterator<Item = &str> {
        self.packet.iter().map(|e| e.id.as_str())
    }

    /// Every referent as `(id, source, text)` — the id a claim cites, the
    /// tool name or `owner`, and the whole text containment is checked
    /// against. What the appraiser is shown to quote from, so what it
    /// quotes and what the door checks are the same string.
    pub fn referents(&self) -> impl Iterator<Item = (&str, &str, &str)> {
        self.packet
            .iter()
            .map(|e| (e.id.as_str(), e.source.as_str(), e.text.as_str()))
    }

    /// The session's last goal anchor, as the record will carry it.
    pub fn anchor(&self) -> Option<&GoalRef> {
        self.anchor.as_ref()
    }

    /// The run's situation, as the record will carry it; `None` is unknown.
    pub fn situation(&self) -> Option<&Situation> {
        self.situation.as_ref()
    }
}

/// The referents a claim may cite: every surviving call result, and every
/// owner turn. See the module doc for why the agent's words are not here.
fn packet(
    ever: &[Message],
    programs: &[crate::tool::code::record::ProgramCall],
) -> Vec<crate::grounding::Evidence> {
    let mut out: Vec<crate::grounding::Evidence> = crate::grounding::calls(ever, programs)
        .into_iter()
        .filter_map(|call| {
            call.result.map(|text| crate::grounding::Evidence {
                id: Pointer::Result(call.id.to_string()).to_string(),
                source: call.name.to_string(),
                text: text.to_string(),
            })
        })
        .collect();
    for (index, message) in ever.iter().enumerate() {
        if message.role != Role::User {
            continue;
        }
        // `agent::owner_text` — the one definition of "the owner's own
        // words in this message" (harness messages and every harness voice,
        // the calendar reference included, left out), shared with the
        // learning locators. A referent is what `admit` does literal
        // containment against, so a second spelling here would refuse a
        // quote the renderer showed as the model's fabrication (found on
        // review of #308).
        let owner = crate::agent::owner_text(message);
        if owner.trim().is_empty() {
            continue;
        }
        out.push(crate::grounding::Evidence {
            id: Pointer::Turn(index).to_string(),
            source: "owner".into(),
            text: owner,
        });
    }
    out
}

// ─── The record ─────────────────────────────────────────────────────────────

/// How the write door's grounding went: every claim the draft offered was
/// either kept (it is in `claims`) or dropped and counted here by reason.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Grounding {
    /// Claims the draft offered.
    #[serde(default)]
    pub offered: usize,
    /// Claims dropped before storage.
    #[serde(default)]
    pub dropped: usize,
    /// Dropped claims by reason: a [`crate::grounding::Refusal`] by its
    /// wire name, or `unknown_pointer`, `statement_too_long`, `over_cap`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub dropped_by: BTreeMap<String, usize>,
}

/// One session's text appraisal, as stored.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TextAppraisal {
    pub id: String,
    pub at: DateTime<Utc>,
    #[serde(default)]
    pub session_id: String,
    /// Classified from `taint` at write. An origin word this build cannot
    /// read, or none at all, loads as untrusted.
    #[serde(default = "untrusted", deserialize_with = "de_origin")]
    pub origin: Origin,
    /// The taint covering the session's last message; `None` is unknown.
    #[serde(default)]
    pub taint: Option<Taint>,
    /// The session's goal anchor — the last one, as `comparison.rs` takes
    /// it: the transcript keeps no anchor positions. Harness-minted, so the
    /// id is kept (retrieval by goal needs it).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::goal::de_lenient"
    )]
    pub anchor: Option<GoalRef>,
    /// The run's situation from its last run record; `None` is unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub situation: Option<Situation>,
    /// The model that wrote the draft.
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub interpretation: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub judgments: Vec<Judgment>,
    /// Grounded claims only.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub claims: Vec<Claim>,
    #[serde(default)]
    pub grounding: Grounding,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prediction: Option<String>,
    /// The owner act expected next time (R16's set) — the prediction's
    /// structural half, for 2b-2's scorer. Absent on a row from before the
    /// field, or when the appraiser named none; a word this build cannot
    /// read loads as [`ExpectedAct::Unknown`].
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "de_expected_act"
    )]
    pub expected_act: Option<ExpectedAct>,
    /// Written after the fact ([`Draft::backfilled`]). Absent on every row
    /// before the field — written when its session was distilled.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub backfilled: bool,
    /// The harness withheld the question ([`Draft::expected_act_withheld`]):
    /// counted apart from a prediction the appraiser left out. Absent on a
    /// row from before the field — not withheld.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub expected_act_withheld: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub goal_hypotheses: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lessons: Vec<String>,
    /// What the run took as true without checking, and the check that would
    /// settle each. Absent on a row from before the field.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub assumed: Vec<Assumption>,
    /// What to do next. Absent when the appraiser named none of the set.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "de_word"
    )]
    pub implication: Option<Implication>,
    /// What would settle `prediction`; absent with it.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "de_word"
    )]
    pub expectation_kind: Option<ExpectationKind>,
    /// How many goals the harness asked a bearing for: the denominator of
    /// `goals_unjudged`. Zero on a row from before the field, where none
    /// was asked for — so a rate is formed only over rows where it is not.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub goals_asked: usize,
    /// Of those, the ones no kept judgment gives a direction for: a
    /// judgment that names the goal with no bearing this build reads
    /// answers nothing.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub goals_unjudged: usize,
    /// The decision point a record made during a run was made at; absent
    /// on the nightly record. One this build cannot read is absent.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "de_point"
    )]
    pub point: Option<DecisionPoint>,
    /// Where a record made during a run stands among what the conversation
    /// had received, for the judge of its expectation (`expectation.rs`).
    /// Absent on the nightly record and on a row from before the field;
    /// one this build cannot read is absent.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "de_placed"
    )]
    pub placed: Option<Placed>,
    /// Judgments whose goal did not resolve against the stores that mint
    /// goal pointers (`distill::KnownPointers`) — or was no pointer at all —
    /// and so carry no goal. The judgment is kept; the reference is not.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub goals_unresolved: usize,
    /// Entries of a judgment's support the appraiser wrote as something
    /// other than a claim's index. Each was dropped and its judgment kept,
    /// so a judgment here can have less support than its author meant and
    /// never support it did not cite. Zero on a row from before the field,
    /// when such a reply was refused whole. A floor on a row from
    /// before a number that names no claim offered was counted here too
    /// (2026-12-14): it was dropped and counted nowhere.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub support_unread: usize,
    /// Hypotheses and lessons the appraiser wrote as something other than
    /// a sentence. Each was passed over and the record kept, so the two
    /// lists here can be shorter than their author meant. A floor: a
    /// value that was no list counts once whatever it held. Zero on a row
    /// from before the field, when such a reply was refused whole.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub notes_unread: usize,
    /// A bound cut something: the interpretation, the prediction, a
    /// hypothesis or lesson, the number of either, an assumption (either
    /// half, their number, or a blank one), or a judgment's support list (a
    /// repeated index). Claims are never cut — one over a bound is
    /// dropped and counted in `grounding`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub clipped: bool,
    /// When the appraised session ended — the transcript's last write as
    /// the appraiser read it. R37's no-act window opens here. Absent on a
    /// row written before the field; a reader then falls back to `at`,
    /// which is later, so the window can only close later, never early.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_ended_at: Option<DateTime<Utc>>,
    /// Set on the memory store's copy when its bearings on the charter
    /// were made again under a changed line (`reappraisal.rs`). Never on
    /// a row of the appraisal file, which keeps the record as first
    /// written. One this build cannot read is absent, and the record is
    /// then read again, which costs a call and invents nothing.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "de_reappraised"
    )]
    pub reappraised: Option<Reappraised>,
}

/// The mark a reappraisal leaves on the record it re-made.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reappraised {
    /// When. No default: an object without it is no stamp.
    pub at: DateTime<Utc>,
    /// The model asked. Empty where none was: a record with no claim and
    /// no assumption is stamped without a call.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub model: String,
    /// The charter the record now stands read under: each line's id and a
    /// digest of its words (`reappraisal::digest`). Never the words.
    #[serde(default)]
    pub under: std::collections::BTreeMap<String, String>,
    /// How many changed lines were asked about this time.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub asked: usize,
    /// Of those, the ones the record holds no bearing for afterwards.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub unjudged: usize,
    /// Support entries that named no claim of the record, dropped.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub support_unread: usize,
    /// Answers dropped: about a goal that was not asked, with no bearing
    /// this build reads, or a second one for a goal already answered.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub strays: usize,
    /// How many times the record has been read again.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub times: usize,
}

fn de_reappraised<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Reappraised>, D::Error> {
    let v = serde_json::Value::deserialize(d)?;
    Ok(serde_json::from_value(v).ok())
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

fn untrusted() -> Origin {
    Origin::Untrusted
}

/// An origin word from the file, failing closed: `clean` and `derived` are
/// read as themselves, anything else — a newer word, junk, a non-string —
/// as untrusted, never as a failed row.
fn de_origin<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Origin, D::Error> {
    let v = serde_json::Value::deserialize(d)?;
    Ok(match v.as_str() {
        Some("clean") => Origin::Clean,
        Some("derived") => Origin::Derived,
        _ => Origin::Untrusted,
    })
}

impl TextAppraisal {
    /// The one predicate the clean door uses: the stored origin is clean
    /// **and** the stored taint is recorded and carries no untrusted
    /// content. Both are written from the same reading, so they agree on
    /// every row this module wrote; requiring both means a row where they
    /// disagree — a hand edit, a torn field — is not served as clean.
    pub fn is_clean(&self) -> bool {
        self.origin == Origin::Clean && matches!(self.taint, Some(t) if !t.untrusted)
    }

    /// Ground `draft` against `evidence`, resolve its judgments' goals
    /// against `known`, and seal it. `None` when the draft has no
    /// interpretation to keep.
    fn seal(
        evidence: &SessionEvidence,
        draft: Draft,
        model: &str,
        known: &crate::distill::KnownPointers,
    ) -> Option<TextAppraisal> {
        let mut clipped = false;
        let interpretation = bound(
            &draft.interpretation,
            INTERPRETATION_MAX_CHARS,
            &mut clipped,
        )?;

        let admission =
            crate::interpretation::admit_claim_indices(draft.claims.len(), MAX_CLAIMS, |i| {
                ground(&draft.claims[i], &evidence.packet)
            });
        let claims = admission
            .retained
            .iter()
            .map(|&i| {
                let claim = &draft.claims[i];
                Claim {
                    statement: claim.statement.trim().to_string(),
                    pointer: claim.pointer.clone(),
                    quote: claim.quote.trim().trim_matches('"').to_string(),
                }
            })
            .collect();

        if draft.judgments.len() > MAX_JUDGMENTS {
            clipped = true;
        }
        // Counted over every judgment written, before any is moved or cut:
        // the reorder below puts an unresolved goal last, where the cap
        // would otherwise take it uncounted (review of #977).
        let goals_unresolved = draft.unreadable_goals
            + draft
                .judgments
                .iter()
                .filter(|j| j.goal.as_ref().is_some_and(|g| known.resolve(g).is_none()))
                .count();
        // The goals the harness asked about, as the stores hold them — cut
        // at what a record keeps, whatever a producer passed, so the cap
        // below can never turn an answer the appraiser wrote into a goal
        // it did not judge.
        let mut asked: Vec<GoalRef> = Vec::new();
        for g in draft.goals_asked.iter().filter_map(|g| known.resolve(g)) {
            if !asked.contains(&g) {
                asked.push(g);
            }
        }
        asked.truncate(MAX_JUDGMENTS);
        // The first judgment of each asked goal that says a direction ahead
        // of every other — the same judgment `goals_unjudged` counts — each
        // group in the order written: the cap below then cuts a repeat or a
        // goal nobody asked about before it cuts an answer, so an asked
        // goal counted as unjudged is one the appraiser did not judge, and
        // never one this door dropped (review of #977).
        let mut answered: Vec<GoalRef> = Vec::new();
        let (first, rest): (Vec<Judgment>, Vec<Judgment>) =
            draft.judgments.into_iter().partition(|j| {
                match j.goal.as_ref().and_then(|g| known.resolve(g)) {
                    Some(g)
                        if j.bearing != Bearing::Unknown
                            && asked.contains(&g)
                            && !answered.contains(&g) =>
                    {
                        answered.push(g);
                        true
                    }
                    _ => false,
                }
            });
        let judgments = first
            .into_iter()
            .chain(rest)
            .take(MAX_JUDGMENTS)
            .map(|j| {
                // A goal crosses into the record only if a store that mints
                // goal pointers holds it — the board, the charter, the
                // trigger and front-door stores — the resolution `distill`
                // applies before a pointer rides on an episode. The model
                // writes the reference; a token is not a pointer until a
                // store says so.
                let goal = j.goal.and_then(|g| known.resolve(&g));
                // Support, deduplicated in the order written and capped at
                // what can be kept: a repeated index is one claim, not
                // several, and the cut is flagged like every other bound
                // (review of #308). Then renumbered to the claims kept —
                // an index to a dropped claim is grounding's loss, already
                // counted there, not a cut. (An index to no claim at all
                // never gets here: `interpretation::parse_reply` drops and
                // counts it.)
                let because = crate::interpretation::remap_support(
                    j.because,
                    &admission,
                    MAX_CLAIMS,
                    &mut clipped,
                );
                Judgment {
                    goal,
                    bearing: j.bearing,
                    because,
                }
            })
            .collect::<Vec<Judgment>>();
        // Asked and not answered, counted and never filled in: a judgment
        // the appraiser did not write is not `unknown`, it is absent.
        // Judged is a direction said: a judgment that names the goal and
        // no way it was borne on answers nothing, so a reply of sixteen
        // unknowns is sixteen goals unjudged (review of #977).
        let goals_unjudged = asked
            .iter()
            .filter(|g| {
                !judgments
                    .iter()
                    .any(|j| j.goal.as_ref() == Some(*g) && j.bearing != Bearing::Unknown)
            })
            .count();
        let assumed: Vec<Assumption> = draft
            .assumed
            .iter()
            .filter_map(|a| {
                Some(Assumption {
                    state: bound(&a.state, ASSUMED_MAX_CHARS, &mut clipped)?,
                    check: bound(&a.check, ASSUMED_MAX_CHARS, &mut clipped).unwrap_or_default(),
                })
            })
            .take(MAX_ASSUMED)
            .collect();
        // Over the count, or blank: either is a loss, and every loss is
        // flagged, as `bound_list` does for the lists beside it.
        if assumed.len() < draft.assumed.len() {
            clipped = true;
        }

        // A backfilled row predicts nothing, in prose as in the act word:
        // both would be postdiction (review of #388).
        let prediction = draft
            .prediction
            .as_deref()
            .filter(|_| !draft.backfilled)
            .and_then(|p| bound(p, PREDICTION_MAX_CHARS, &mut clipped));
        let goal_hypotheses = bound_list(
            &draft.goal_hypotheses,
            MAX_HYPOTHESES,
            HYPOTHESIS_MAX_CHARS,
            &mut clipped,
        );
        let lessons = bound_list(&draft.lessons, MAX_LESSONS, LESSON_MAX_CHARS, &mut clipped);

        // The structural half is kept even when the prose prediction is
        // empty: an expected act is a prediction on its own.
        // A backfilled row predicts nothing, whatever a producer passed:
        // the store enforces it, not only the producer.
        let expected_act = draft
            .expected_act
            .filter(|a| *a != ExpectedAct::Unknown && !draft.backfilled);

        Some(TextAppraisal {
            id: format!("apr-{}", uuid::Uuid::new_v4()),
            at: Utc::now(),
            session_id: evidence.session_id.clone(),
            origin: evidence.origin,
            taint: evidence.taint,
            anchor: evidence.anchor.clone(),
            situation: evidence.situation.clone(),
            model: model.to_string(),
            interpretation,
            judgments,
            claims,
            grounding: admission.grounding,
            // Nothing to settle is nothing to say how: with both halves of
            // the prediction absent, the kind goes too. An owner act the
            // harness did not ask about settles nothing either.
            expectation_kind: draft.expectation_kind.filter(|k| {
                *k != ExpectationKind::Unknown
                    && (prediction.is_some() || expected_act.is_some())
                    && !(draft.expected_act_withheld && *k == ExpectationKind::OwnerAct)
            }),
            prediction,
            expected_act,
            backfilled: draft.backfilled,
            expected_act_withheld: draft.expected_act_withheld,
            goal_hypotheses,
            lessons,
            assumed,
            // What to do next, said after the outcome was known, is a
            // postdiction like the prediction a backfilled row may not keep.
            implication: draft
                .implication
                .filter(|i| *i != Implication::Unknown && !draft.backfilled),
            goals_asked: asked.len(),
            goals_unjudged,
            point: None,
            placed: None,
            goals_unresolved,
            support_unread: draft.unreadable_support,
            notes_unread: draft.unreadable_notes,
            clipped,
            session_ended_at: evidence.ended_at,
            reappraised: None,
        })
    }
}

/// Dereference one claim, or say why not.
fn ground(claim: &Claim, packet: &[crate::grounding::Evidence]) -> Result<(), String> {
    let name = |r: crate::grounding::Refusal| crate::appraisal::enum_name(&r);
    match claim.pointer {
        Pointer::Unread(_) => return Err("unknown_pointer".into()),
        // A comparison is the harness's record of a replay made after the
        // run, not something the run received: the packet holds none, and
        // an appraiser citing one is counted apart from a pointer that
        // names nothing (row 2d-3). Only the losing-arm pass writes one.
        Pointer::Comparison(_) => return Err("comparison_pointer".into()),
        Pointer::Result(_) | Pointer::Turn(_) => {}
    }
    if claim.statement.trim().chars().count() > STATEMENT_MAX_CHARS {
        return Err("statement_too_long".into());
    }
    // The ceiling before the check, as the front door and triage apply it.
    if claim.quote.trim().trim_matches('"').chars().count() > QUOTE_MAX_CHARS {
        return Err(name(crate::grounding::Refusal::QuoteTooLong));
    }
    let id = claim.pointer.to_string();
    crate::grounding::admit(
        &crate::grounding::Claim {
            statement: &claim.statement,
            id: &id,
            quote: &claim.quote,
        },
        packet,
        QUOTE_MIN_CHARS,
    )
    .map(|_| ())
    .map_err(name)
}

/// Trimmed, empty as `None`, cut at `max` characters (flagging the cut).
fn bound(text: &str, max: usize, clipped: &mut bool) -> Option<String> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    if text.chars().count() > max {
        *clipped = true;
        return Some(text.chars().take(max).collect());
    }
    Some(text.to_string())
}

fn bound_list(items: &[String], count: usize, max: usize, clipped: &mut bool) -> Vec<String> {
    let kept: Vec<String> = items
        .iter()
        .filter_map(|s| bound(s, max, clipped))
        .collect();
    // A blank entry dropped is a loss too, and every loss is flagged.
    if kept.len() > count || kept.len() < items.len() {
        *clipped = true;
    }
    kept.into_iter().take(count).collect()
}

// ─── The clean door ─────────────────────────────────────────────────────────

/// A text appraisal of a clean run — the only shape learning, memory
/// retrieval, credit and tenure may take (R19).
///
/// The field is private and so is the constructor: the one way to hold a
/// `Clean` is [`AppraisalStore::clean`], which admits a record only through
/// [`TextAppraisal::is_clean`]. A consumer whose signature takes `Clean`
/// cannot be handed a tainted appraisal, whatever its caller holds.
#[derive(Debug, Clone, PartialEq)]
pub struct Clean(TextAppraisal);

impl Clean {
    fn admit(record: TextAppraisal) -> Option<Clean> {
        record.is_clean().then_some(Clean(record))
    }

    pub fn get(&self) -> &TextAppraisal {
        &self.0
    }
}

impl std::ops::Deref for Clean {
    type Target = TextAppraisal;
    fn deref(&self) -> &TextAppraisal {
        &self.0
    }
}

/// What the clean door returned, and what it held back.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CleanRead {
    pub appraisals: Vec<Clean>,
    /// Records of runs that were not clean, or whose provenance is unknown:
    /// stored, the owner's to read, and never here.
    pub withheld: usize,
    /// Lines that could not be read at all.
    pub skipped: usize,
}

/// How many past appraisals the appraiser is shown (I1, I2: "up to three
/// clean appraisals of the same situation and goal").
pub const PAST_SHOWN: usize = 3;

impl CleanRead {
    /// The clean appraisals of the same situation and goal as `evidence` —
    /// newest first, at most `n`, never the session's own. Only a [`Clean`]
    /// can be returned, so a tainted appraisal cannot reach the appraiser
    /// of a later session through here, whatever its situation.
    ///
    /// **Same situation and goal** is the same region key
    /// ([`Situation::key`]: the scope's tools, workspace, surface and — since
    /// 2c-1 — the goal the run's block was matched toward,
    /// `RunConfig::rules_goal`), compared exactly, so nothing widens: a run
    /// that presented no goal matches only records that presented none,
    /// never a goal-scoped one, and a goal-scoped run matches only its own
    /// goal. What cannot be keyed matches nothing: an unknown situation on
    /// either side (unknown is never "everywhere"), and a goal or surface
    /// this build cannot name (`GoalKey::Unread`, `surface_unread`) — kept
    /// verbatim in the key, and still never equal to anything.
    pub fn same_situation_and_goal(&self, evidence: &SessionEvidence, n: usize) -> Vec<&Clean> {
        self.keyed_as(
            evidence.situation.as_ref(),
            Some(evidence.session_id.as_str()),
            n,
        )
    }

    /// [`Self::same_situation_and_goal`], only of sessions that had ended
    /// by `ended_by` — the earlier appraisals of a session appraised after
    /// the fact (`--backfill-appraisals`). The cutoff is applied before the
    /// newest `n` are taken, or the newest would crowd out every earlier
    /// one (review of #388). `None` — this session's end unknown — shows
    /// nothing.
    pub fn same_situation_and_goal_ended_by(
        &self,
        evidence: &SessionEvidence,
        ended_by: Option<DateTime<Utc>>,
        n: usize,
    ) -> Vec<&Clean> {
        let Some(cutoff) = ended_by else {
            return Vec::new();
        };
        newest_keyed(
            self.appraisals
                .iter()
                .filter(|c| c.session_ended_at.unwrap_or(c.at) <= cutoff),
            evidence.situation.as_ref(),
            Some(evidence.session_id.as_str()),
            n,
        )
    }

    fn keyed_as(&self, here: Option<&Situation>, not: Option<&str>, n: usize) -> Vec<&Clean> {
        newest_keyed(self.appraisals.iter(), here, not, n)
    }
}

/// The region key a record is compared on, or `None` where it cannot be
/// keyed: an unknown situation, or a surface or goal this build cannot name.
fn region_key(s: Option<&Situation>) -> Option<String> {
    s?.region_key()
}

/// The newest `n` of `rows` whose region key is `here`'s, never session
/// `not`'s. One selection for the appraiser's door and the run's.
fn newest_keyed<'a>(
    rows: impl Iterator<Item = &'a Clean>,
    here: Option<&Situation>,
    not: Option<&str>,
    n: usize,
) -> Vec<&'a Clean> {
    let Some(here) = region_key(here) else {
        return Vec::new();
    };
    let mut out: Vec<&Clean> = rows
        .filter(|c| not.is_none_or(|id| c.session_id != id))
        .filter(|c| region_key(c.situation.as_ref()).as_ref() == Some(&here))
        .collect();
    // Newest by the session's end, not the write: a row written after the
    // fact (`--backfill-appraisals`) is an old session's, and must not rank
    // ahead of recent ones in either door (review of #388). A row from
    // before the field falls back to its write.
    out.sort_by_key(|c| std::cmp::Reverse(c.session_ended_at.unwrap_or(c.at)));
    out.truncate(n);
    out
}

/// What `goal_context` may serve a run (I2, built as 2c-2): up to
/// [`PAST_SHOWN`] clean appraisals of the situation the run's rules block
/// was matched against, the goal included. Only a [`Clean`] is held, so a
/// tainted appraisal cannot be served whatever the caller loaded.
///
/// **Selected in two steps**, because the tool set a run records is not the
/// one its block was matched against: a front-end takes tools off the
/// registry after `setup::build` (`tasks work` and a question continuation
/// withhold `kg_task_update`), and the run record — which a later appraisal
/// of this run is keyed on — reads the registry as it is when the run
/// starts. So `select` keeps the clean records that agree on every key but
/// the tools, and [`Self::for_registry`], called by the loop at run start
/// with the registry it actually carries, picks the newest that agree on
/// the tools too. Without the second step a delegated task's retrieval
/// never matched a past run of the same task (found building it).
///
/// No session is excluded, unlike the appraiser's door: a fresh run has no
/// appraisal of its own, and a resumed session appraised earlier may be
/// served its own, which is of the same situation and goal by construction.
#[derive(Debug, Clone, Default)]
pub struct PastAppraisals {
    goal: Option<GoalRef>,
    run: Situation,
    pool: Vec<Clean>,
    served: Vec<Clean>,
    unread: Option<String>,
}

impl PastAppraisals {
    /// The clean records toward `run` on every key but the tools, and the
    /// first selection against `run`'s own tools.
    pub fn select(read: CleanRead, run: &Situation) -> PastAppraisals {
        let untooled = |s: &Situation| Situation {
            tools: Vec::new(),
            ..s.clone()
        };
        let here = region_key(Some(&untooled(run)));
        let pool: Vec<Clean> = read
            .appraisals
            .into_iter()
            .filter(|c| {
                here.is_some() && region_key(c.situation.as_ref().map(untooled).as_ref()) == here
            })
            .collect();
        let mut out = PastAppraisals {
            goal: run
                .goal
                .as_ref()
                .and_then(crate::situation::GoalKey::named)
                .cloned(),
            run: run.clone(),
            pool,
            served: Vec::new(),
            unread: None,
        };
        let tools = run.tools.clone();
        out.for_registry(&tools);
        out
    }

    /// The store could not be read: nothing is served, and the answer says
    /// why rather than reading as "no past appraisal".
    pub fn unread(why: String, run: &Situation) -> PastAppraisals {
        PastAppraisals {
            goal: run
                .goal
                .as_ref()
                .and_then(crate::situation::GoalKey::named)
                .cloned(),
            run: run.clone(),
            unread: Some(why),
            ..PastAppraisals::default()
        }
    }

    /// Re-select against the tools the run carries — the registry the run
    /// record will name.
    pub fn for_registry(&mut self, tools: &[String]) {
        let run = Situation {
            tools: tools.to_vec(),
            ..self.run.clone()
        };
        self.served = newest_keyed(self.pool.iter(), Some(&run), None, PAST_SHOWN)
            .into_iter()
            .cloned()
            .collect();
    }

    /// The goal the selection is toward — the run's matched goal. Served
    /// only to a request toward it.
    pub fn goal(&self) -> Option<&GoalRef> {
        self.goal.as_ref()
    }

    pub fn served(&self) -> &[Clean] {
        &self.served
    }

    pub fn unread_reason(&self) -> Option<&str> {
        self.unread.as_deref()
    }
}

/// A [`CleanRead`] of `rows` through the same admission the store's door
/// uses ([`Clean::admit`]) — for a test in another module that needs a
/// `Clean`, which it cannot otherwise build. A tainted row is withheld here
/// exactly as `AppraisalStore::clean` withholds it.
#[cfg(test)]
pub(crate) fn clean_read_of(rows: Vec<TextAppraisal>) -> CleanRead {
    let mut read = CleanRead::default();
    for row in rows {
        match Clean::admit(row) {
            Some(c) => read.appraisals.push(c),
            None => read.withheld += 1,
        }
    }
    read
}

/// A stored appraisal of session `session` in `situation`, clean or
/// tainted — the shape `AppraisalStore::record` writes, for other modules'
/// tests.
#[cfg(test)]
pub(crate) fn test_row(
    session: &str,
    situation: &Situation,
    clean: bool,
    at: &str,
) -> TextAppraisal {
    serde_json::from_value(serde_json::json!({
        "id": format!("apr-{session}"),
        "at": at,
        "session_id": session,
        "origin": if clean { "clean" } else { "untrusted" },
        "taint": {"private": true, "untrusted": !clean},
        "situation": situation,
        "model": "local-model",
        "interpretation": format!("In {session} the owner wanted the date quoted from the mail."),
        "prediction": "Next time the owner will want the date confirmed.",
        "lessons": ["Quote the date from the mail when passing it on."],
    }))
    .unwrap()
}

// ─── The store ──────────────────────────────────────────────────────────────

/// What [`AppraisalStore::record`] did.
#[derive(Debug, Clone, PartialEq)]
pub enum Recorded {
    /// Appended. `clean` says which door will serve it; `grounding` what
    /// the write door dropped.
    Written {
        id: String,
        clean: bool,
        grounding: Grounding,
        /// The record as it was written, for a caller that keeps a copy:
        /// read back through a door, a withdrawn session's would be
        /// missing and the whole ledger re-read to find one row.
        row: Box<TextAppraisal>,
    },
    /// The draft carried no interpretation. Nothing was written.
    Empty,
    /// The session already has an appraisal on record, `id`. Nothing was
    /// written: one appraisal per session.
    AlreadyOnRecord { id: String },
}

/// The append-only text-appraisal store, `~/.mecha/appraisals/appraisals.jsonl`.
pub struct AppraisalStore {
    root: PathBuf,
    /// Where the owner's session marks are read from
    /// ([`crate::session::Marks`]): the default opens set it to the session
    /// store's, so a withdrawn session's appraisal and scores reach no
    /// reader. `None` on [`Self::open`] — a store at an explicit root reads
    /// no marks unless [`Self::with_marks_from`] says where.
    marks_dir: Option<PathBuf>,
}

pub(crate) struct StoreLock {
    _file: std::fs::File,
}

impl AppraisalStore {
    /// `~/.mecha/appraisals`, under [`crate::work::mecha_home`] (which
    /// honours `MECHA_HOME`, so a trial home keeps its own).
    pub fn default_root() -> Result<PathBuf> {
        Ok(crate::work::mecha_home()?.join("appraisals"))
    }

    /// Open, creating the directory — a producer opens before it pays for
    /// the model call whose output it could not otherwise keep.
    pub fn open(root: impl Into<PathBuf>) -> Result<Self> {
        let root = root.into();
        crate::create_private_dir(&root).with_context(|| format!("creating {}", root.display()))?;
        Ok(AppraisalStore {
            root,
            marks_dir: None,
        })
    }

    pub fn open_default() -> Result<Self> {
        Ok(Self::open(Self::default_root()?)?
            .with_marks_from(crate::session::Session::default_dir()?))
    }

    /// Read the owner's session marks from `sessions_dir`: a session a mark
    /// withdraws has no appraisal and no score through this handle.
    pub fn with_marks_from(mut self, sessions_dir: impl Into<PathBuf>) -> Self {
        self.marks_dir = Some(sessions_dir.into());
        self
    }

    /// The sessions the owner's marks withdraw. A marks ledger that cannot
    /// be read is an error: every reader over this store then fails as it
    /// would on the store itself, rather than serving a probe's appraisal
    /// as the owner's.
    pub(crate) fn withdrawn(&self) -> Result<std::collections::BTreeSet<String>> {
        match &self.marks_dir {
            None => Ok(Default::default()),
            Some(dir) => Ok(crate::session::Marks::load(dir)?.withdrawn_ids()),
        }
    }

    /// Whether the owner has withdrawn `session_id`: its row stays in the
    /// file and no owner's door returns it, so no copy of it is made.
    pub fn is_withdrawn(&self, session_id: &str) -> Result<bool> {
        Ok(self.withdrawn()?.contains(session_id))
    }

    /// Open at the default location only if it already exists — a read path
    /// must not create the store it is about to report on.
    pub fn open_existing_default() -> Option<Self> {
        let root = Self::default_root().ok()?;
        let marks_dir = crate::session::Session::default_dir().ok()?;
        root.is_dir().then_some(AppraisalStore {
            root,
            marks_dir: Some(marks_dir),
        })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn ledger(&self) -> PathBuf {
        self.root.join("appraisals.jsonl")
    }

    /// Records made during a run, apart from the nightly ledger: a session
    /// has many, and a row here must not make the nightly appraiser find
    /// its session already on record.
    fn in_run_ledger(&self) -> PathBuf {
        self.root.join("in-run.jsonl")
    }

    /// The write door for an appraisal made at a decision point: grounded
    /// and sealed exactly as [`Self::record`] does, stamped with the point,
    /// and appended to the in-run ledger. No one-a-session rule. Read by
    /// [`Self::in_run_for_owner`] and by nothing else.
    #[cfg(feature = "memory-prototype")]
    pub(crate) fn record_in_run(
        &self,
        evidence: &SessionEvidence,
        draft: Draft,
        model: &str,
        known: &crate::distill::KnownPointers,
        point: DecisionPoint,
    ) -> Result<Recorded> {
        let Some(mut record) = TextAppraisal::seal(evidence, draft, model, known) else {
            return Ok(Recorded::Empty);
        };
        record.point = Some(point);
        record.placed = evidence.placed.clone();
        use std::io::Write;
        let _lock = self.lock()?;
        let path = self.in_run_ledger();
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .with_context(|| format!("opening {}", path.display()))?;
        let mut line = serde_json::to_string(&record)?;
        line.push('\n');
        file.write_all(line.as_bytes())
            .with_context(|| format!("writing {}", path.display()))?;
        file.sync_data()
            .with_context(|| format!("syncing {}", path.display()))?;
        Ok(Recorded::Written {
            clean: record.is_clean(),
            id: record.id.clone(),
            grounding: record.grounding.clone(),
            row: Box::new(record),
        })
    }

    /// Every record made during a run, oldest first, and how many lines
    /// were skipped: **for the owner's surfaces only**, clean or not.
    pub fn in_run_for_owner(&self) -> Result<(Vec<TextAppraisal>, usize)> {
        let withdrawn = self.withdrawn()?;
        let (mut rows, skipped) = Self::rows_of(&self.in_run_ledger())?;
        rows.retain(|r| !withdrawn.contains(&r.session_id));
        Ok((rows, skipped))
    }

    pub(crate) fn lock(&self) -> Result<StoreLock> {
        use std::os::unix::io::AsRawFd;
        let file = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(self.root.join(".lock"))?;
        // SAFETY: flock on an fd we own, held open by the returned guard.
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) } != 0 {
            return Err(std::io::Error::last_os_error()).context("locking the appraisal store");
        }
        Ok(StoreLock { _file: file })
    }

    /// The one write door: ground `draft` against `evidence`, resolve its
    /// goals against `known`, stamp the session's recorded provenance, and
    /// append under the lock, synced — unless the session already has an
    /// appraisal on record, checked under the same lock, which is refused
    /// as [`Recorded::AlreadyOnRecord`]. A tainted session's appraisal is
    /// written — it is the owner's — and the clean door will never serve it.
    /// An I/O failure is an `Err`, never a quiet no-op: a caller that paid a
    /// model call must hear it was lost.
    pub fn record(
        &self,
        evidence: &SessionEvidence,
        draft: Draft,
        model: &str,
        known: &crate::distill::KnownPointers,
    ) -> Result<Recorded> {
        let Some(record) = TextAppraisal::seal(evidence, draft, model, known) else {
            return Ok(Recorded::Empty);
        };
        use std::io::Write;
        let _lock = self.lock()?;
        if let Some(id) = self.on_record_unlocked(&record.session_id)? {
            return Ok(Recorded::AlreadyOnRecord { id });
        }
        let path = self.ledger();
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .with_context(|| format!("opening {}", path.display()))?;
        let mut line = serde_json::to_string(&record)?;
        line.push('\n');
        file.write_all(line.as_bytes())
            .with_context(|| format!("writing {}", path.display()))?;
        file.sync_data()
            .with_context(|| format!("syncing {}", path.display()))?;
        Ok(Recorded::Written {
            clean: record.is_clean(),
            id: record.id.clone(),
            grounding: record.grounding.clone(),
            row: Box::new(record),
        })
    }

    /// The id of the appraisal already on record for `session_id`, if any —
    /// what a producer asks before it pays for a model call whose record the
    /// door would refuse. A read that fails is an `Err`: "could not tell"
    /// is not "none on record".
    pub fn on_record(&self, session_id: &str) -> Result<Option<String>> {
        self.on_record_unlocked(session_id)
    }

    /// The same question, for [`Self::record`] under its lock. A torn line
    /// is skipped as `for_owner` skips it: it names no session this build
    /// can read, and refusing every write because of one would stop the
    /// store for good.
    fn on_record_unlocked(&self, session_id: &str) -> Result<Option<String>> {
        if session_id.trim().is_empty() {
            return Ok(None);
        }
        let (rows, _) = self.all_rows()?;
        Ok(rows
            .into_iter()
            .find(|r| r.session_id == session_id)
            .map(|r| r.id))
    }

    /// The clean door's read and the sessions with an appraisal on record,
    /// clean or not, from **one** read of the ledger — ids only for the
    /// second, so a reader that must count a withheld appraisal (row
    /// 2e-1's "clean for one source only") never holds its text.
    pub fn clean_with_sessions(&self) -> Result<(CleanRead, std::collections::BTreeSet<String>)> {
        let (rows, skipped) = self.for_owner()?;
        let mut read = CleanRead {
            skipped,
            ..CleanRead::default()
        };
        let mut sessions = std::collections::BTreeSet::new();
        for row in rows {
            if !row.session_id.trim().is_empty() {
                sessions.insert(row.session_id.clone());
            }
            match Clean::admit(row) {
                Some(clean) => read.appraisals.push(clean),
                None => read.withheld += 1,
            }
        }
        Ok((read, sessions))
    }

    /// Every record, oldest first, and how many lines were skipped — **for
    /// the owner's surfaces only**. A missing file is an empty store; a file
    /// that cannot be read is an `Err`.
    pub fn for_owner(&self) -> Result<(Vec<TextAppraisal>, usize)> {
        let withdrawn = self.withdrawn()?;
        let (mut rows, skipped) = self.all_rows()?;
        rows.retain(|r| !withdrawn.contains(&r.session_id));
        Ok((rows, skipped))
    }

    /// Every row, the owner's marks unapplied — what "is this session
    /// already appraised?" asks, so a withdrawn session is never appraised
    /// a second time.
    fn all_rows(&self) -> Result<(Vec<TextAppraisal>, usize)> {
        Self::rows_of(&self.ledger())
    }

    fn rows_of(path: &Path) -> Result<(Vec<TextAppraisal>, usize)> {
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok((Vec::new(), 0)),
            Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
        };
        let mut out = Vec::new();
        let mut skipped = 0usize;
        for line in text.lines().filter(|l| !l.trim().is_empty()) {
            match serde_json::from_str(line) {
                Ok(r) => out.push(r),
                Err(e) => {
                    skipped += 1;
                    tracing::warn!("skipping unreadable appraisal row: {e}");
                }
            }
        }
        Ok((out, skipped))
    }

    /// The clean appraisals, oldest first — the door for learning, memory
    /// retrieval, credit and tenure. Everything else is counted as withheld.
    pub fn clean(&self) -> Result<CleanRead> {
        let (rows, skipped) = self.for_owner()?;
        let mut read = CleanRead {
            skipped,
            ..CleanRead::default()
        };
        for row in rows {
            match Clean::admit(row) {
                Some(clean) => read.appraisals.push(clean),
                None => read.withheld += 1,
            }
        }
        Ok(read)
    }
}

/// The store, counted: what a readout prints. Counts only — no prose.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Summary {
    pub records: usize,
    /// Distinct sessions appraised, counting only rows that name one.
    pub sessions: usize,
    /// Rows that name no session — a sparse or hand-written row. Kept apart
    /// so they never read as one more session.
    pub no_session: usize,
    /// Records the clean door serves.
    pub clean: usize,
    /// Records the owner alone reads: tainted, or of unknown provenance.
    pub not_clean: usize,
    /// Grounded claims kept, across records.
    pub claims_kept: usize,
    /// Claims dropped before storage, across records, and by reason.
    pub claims_dropped: usize,
    pub dropped_by: BTreeMap<String, usize>,
    /// Records a bound cut.
    pub clipped: usize,
    /// Records carrying an expected owner act (the prediction's structural
    /// half, for 2b-2).
    pub with_expected_act: usize,
    /// Judgment goals that did not resolve, across records.
    pub goals_unresolved: usize,
    /// Counterfactual reflections on record (row 2d-3), and of them those
    /// on an appraisal that is not clean — set by
    /// [`Summary::with_counterfactuals`], zero until then.
    pub counterfactuals: usize,
    pub counterfactuals_not_clean: usize,
}

impl Summary {
    pub fn of(rows: &[TextAppraisal]) -> Summary {
        let mut s = Summary {
            records: rows.len(),
            ..Summary::default()
        };
        let mut sessions = std::collections::BTreeSet::new();
        for r in rows {
            if r.session_id.trim().is_empty() {
                s.no_session += 1;
            } else {
                sessions.insert(r.session_id.as_str());
            }
            if r.is_clean() {
                s.clean += 1;
            } else {
                s.not_clean += 1;
            }
            s.claims_kept += r.claims.len();
            s.claims_dropped += r.grounding.dropped;
            for (reason, n) in &r.grounding.dropped_by {
                *s.dropped_by.entry(reason.clone()).or_default() += n;
            }
            if r.clipped {
                s.clipped += 1;
            }
            if r.expected_act.is_some() {
                s.with_expected_act += 1;
            }
            s.goals_unresolved += r.goals_unresolved;
        }
        s.sessions = sessions.len();
        s
    }

    /// The side ledger's reflections, counted beside the appraisals.
    pub fn with_counterfactuals(mut self, rows: &[Counterfactual]) -> Summary {
        self.counterfactuals = rows.len();
        self.counterfactuals_not_clean = rows.iter().filter(|r| !r.is_clean()).count();
        self
    }
}

// ─── The appraisal's own prediction, scored (X5, R33, R37; row 2b-2) ──────

/// The window before "no act" becomes the act that happened, for an output
/// with no store patience to take — a chat answer, a run that staged
/// nothing, a **workflow** the session worked (the workflow store carries
/// no `doctor::Patience`; kept at the constant for now, the owner's ruling
/// of 2026-09-25), and a **task with no due date**. R37: "the doctor's
/// constant", confirmed by the owner as the outbox's 48h. A task *with* a
/// due date takes its window from the date instead (R37 refined; see
/// [`observe`]).
pub const NO_STORE_PATIENCE_HOURS: i64 = 48;

/// What the owner did with a session's output, as the stores that record
/// the owner's acts say — read by the harness, never by a model.
#[derive(Debug, Clone, PartialEq)]
pub enum ObservedAct {
    /// The owner's first act on the output within the window.
    Act { act: ExpectedAct, at: DateTime<Utc> },
    /// The window closed with no act: "no act" is the act that happened
    /// (R37).
    NoAct { window_closed_at: DateTime<Utc> },
    /// The window is still open and no act has arrived.
    Pending { closes_at: DateTime<Utc> },
    /// The output is a task and this caller did not read the board, so its
    /// due date — the window — is not known here. Not unknown: `mecha
    /// distill` reads the board and scores it. Nothing is written.
    NeedsBoard,
    /// Something the answer depends on could not be read — an act store,
    /// the charter the patience comes from, a timestamp. **Never "no
    /// act"**: an act the harness could not see is not an act that did not
    /// happen.
    Unknown { why: String },
}

/// The stores the owner's acts on a session's output live in, as a caller
/// read them. A flag set means that store is unknown rather than empty.
#[derive(Debug, Clone, Copy, Default)]
pub struct OwnerActs<'a> {
    /// Every outbox item; filtered to the session inside.
    pub drafts: &'a [crate::outbox::OutboxItem],
    pub outbox_unreadable: bool,
    /// The closure store's standing transitions.
    pub closures: &'a [crate::closure::Transition],
    pub closures_unreadable: bool,
    pub workflows: &'a [crate::workflow::Workflow],
    pub workflows_unreadable: bool,
    /// The charter, for the patience of the outbox's line.
    pub charter: Option<&'a crate::charter::Charter>,
    pub charter_unreadable: bool,
    /// The board (`kg_task_list` with closed rows), read by the harness —
    /// where a task output's due date comes from (R37 refined).
    pub board: BoardRead<'a>,
    /// The owner's zone (`[agent] timezone`), for a due *date*: "by the
    /// due date" is through the end of that day where the owner is. `None`
    /// reads the day in UTC, the machine's zone.
    pub zone: Option<chrono_tz::Tz>,
}

/// The board as a caller has it.
#[derive(Debug, Clone, Copy, Default)]
pub enum BoardRead<'a> {
    /// This caller did not read it (the read-only readout has no graph
    /// connection).
    #[default]
    NotRead,
    /// The read failed or the answer was not a board: unknown.
    Unreadable,
    /// The answer, `{"items": [...], "truncated": ...}`.
    Read(&'a serde_json::Value),
}

/// When a task's no-act window closes: its `due_at` from the board, as the
/// instant the due day ends where the owner is (or the stated instant, if
/// the row carries a time). `Ok(None)` is a task with no due date — the
/// constant applies. `Err` is unknown: an unreadable board, a row the board
/// does not have, or a date that will not parse.
fn task_due(
    task: &str,
    board: &BoardRead<'_>,
    zone: Option<chrono_tz::Tz>,
) -> std::result::Result<Option<DateTime<Utc>>, String> {
    let board = match board {
        BoardRead::NotRead => return Err("not read".into()),
        BoardRead::Unreadable => return Err("the board could not be read".into()),
        BoardRead::Read(v) => v,
    };
    let Some(rows) = board["items"].as_array() else {
        return Err("the board's answer carried no task list".into());
    };
    let Some(row) = rows.iter().find(|r| r["id"].as_str() == Some(task)) else {
        return Err(format!("the board has no row for task {task}"));
    };
    let raw = match &row["due_at"] {
        serde_json::Value::Null => return Ok(None),
        serde_json::Value::String(s) if s.trim().is_empty() => return Ok(None),
        serde_json::Value::String(s) => s.trim().to_string(),
        _ => return Err(format!("task {task}'s due date is not a date")),
    };
    if let Ok(at) = DateTime::parse_from_rfc3339(&raw) {
        return Ok(Some(at.with_timezone(&Utc)));
    }
    let day = raw
        .get(..10)
        .and_then(|d| chrono::NaiveDate::parse_from_str(d, "%Y-%m-%d").ok())
        .ok_or_else(|| format!("task {task}'s due date {raw:?} will not parse"))?;
    let next = day
        .succ_opt()
        .ok_or_else(|| format!("task {task}'s due date is out of range"))?
        .and_hms_opt(0, 0, 0)
        .expect("midnight exists");
    let Some(tz) = zone else {
        return Ok(Some(next.and_utc()));
    };
    // A midnight that never happened (a zone that springs forward at 24:00)
    // walks forward to the first minute that exists — `cron::resolve`'s rule
    // for a gap: the owner's day did end, a little later on the clock
    // (found on review of #324). An ambiguous one takes the earlier, as
    // there.
    (0..=24 * 60)
        .find_map(|m| {
            (next + chrono::Duration::minutes(m))
                .and_local_timezone(tz)
                .earliest()
        })
        .map(|t| Some(t.with_timezone(&Utc)))
        .ok_or_else(|| format!("task {task}'s due day has no end in the owner's zone"))
}

/// The doctor's constant for an output waiting on the owner — read from
/// `doctor::Patience` with no charter, so "the doctor's constant" (R37) is
/// true by construction rather than by a second literal.
/// [`NO_STORE_PATIENCE_HOURS`] names the same number for readers, and a
/// test holds the two together.
fn doctors_constant() -> chrono::Duration {
    crate::doctor::Patience::for_store(None, crate::charter::SensorKind::OutboxAge)
        .map(|p| p.after)
        .unwrap_or_else(|| chrono::Duration::hours(NO_STORE_PATIENCE_HOURS))
}

/// The outbox's patience for a session that staged drafts: the charter
/// line watching the outbox, else the doctor's constant. `Err` when the
/// charter cannot be read.
fn outbox_patience(acts: &OwnerActs<'_>) -> std::result::Result<chrono::Duration, String> {
    if acts.charter_unreadable {
        return Err("the charter could not be read, so the outbox's patience is unknown".into());
    }
    crate::doctor::Patience::for_store(acts.charter, crate::charter::SensorKind::OutboxAge)
        .map(|p| p.after)
        .ok_or_else(|| "the outbox has no patience".into())
}

/// The owner's act on `session_id`'s output, within R37's window opened at
/// `ended_at`, as of `now`.
///
/// The acts, R16's set (R33): a model-authored draft released unchanged or
/// after the owner's edit, or rejected; a task the session worked closed or
/// reopened by the owner (the closure record's `sessions`); a workflow that
/// tracked the session closed, reopened or cancelled — a cancel is the
/// owner declining the work, read as `rejected`. **The first act by time
/// is the act**: the owner's first reaction to the output, whatever came
/// after it. An act after the window closed is not the act (R37: only an
/// act that arrives before the window closes).
pub fn observe(
    session_id: &str,
    anchor: Option<&GoalRef>,
    ended_at: DateTime<Utc>,
    acts: &OwnerActs<'_>,
    now: DateTime<Utc>,
) -> ObservedAct {
    let unknown = |why: &str| ObservedAct::Unknown {
        why: why.to_string(),
    };
    // A row naming no session has no output to read an act off: "nothing
    // matched" would read as the owner doing nothing.
    if session_id.trim().is_empty() {
        return unknown("the appraisal names no session");
    }
    if acts.outbox_unreadable {
        return unknown("the outbox could not be fully read");
    }
    if acts.closures_unreadable {
        return unknown("the closure store could not be fully read");
    }
    if acts.workflows_unreadable {
        return unknown("the workflow store could not be read");
    }
    // The session's drafts, every author but the harness's own cards: a
    // draft whose author word this build cannot read is still this
    // session's output waiting in the outbox (the window), and still may
    // carry the owner's act (below).
    let drafts: Vec<&crate::outbox::OutboxItem> = acts
        .drafts
        .iter()
        .filter(|d| d.session_id.as_deref() == Some(session_id))
        .filter(|d| d.author() != crate::outbox::Author::Harness)
        .collect();
    let owners = |c: &&crate::closure::Transition| {
        c.sessions.iter().any(|s| s == session_id)
            && matches!(
                c.actor,
                crate::closure::Actor::Owner | crate::closure::Actor::OwnerApproved
            )
    };
    // The output's window first (R37, refined by the owner 2026-09-25): a
    // session that staged drafts waits in the outbox, its patience. Else a
    // task the session worked — its anchor, else the task an owner's closure
    // naming the session moved — runs to the task's due date where the
    // board row has one, else the constant. A workflow, or nothing, is the
    // constant. Before the acts, so a record the window has already passed
    // cannot make the answer unknown (found on review of #324).
    let task = match anchor {
        Some(GoalRef::Task(id)) => Some(id.clone()),
        _ => acts.closures.iter().find(owners).map(|c| c.task.clone()),
    };
    let constant = ended_at + doctors_constant();
    let closes_at = if !drafts.is_empty() {
        match outbox_patience(acts) {
            Ok(p) => ended_at + p,
            Err(why) => return ObservedAct::Unknown { why },
        }
    } else if let Some(task) = task {
        match task_due(&task, &acts.board, acts.zone) {
            // A due date still ahead at the session's end is the window.
            Ok(Some(due)) if due > ended_at => due,
            // Already past when the session ended (or none): the output is
            // still waiting on the owner's reaction, and closing the window
            // at once would score every overdue task's review as "no act"
            // whatever the owner then did — the constant instead.
            Ok(_) => constant,
            Err(_) if matches!(acts.board, BoardRead::NotRead) => return ObservedAct::NeedsBoard,
            Err(why) => return ObservedAct::Unknown { why },
        }
    } else {
        constant
    };

    // Readable acts, and the times of acts seen but not read — a draft by an
    // author or with a status word this build cannot read, a closure whose
    // move it cannot read. An unread act decides nothing unless it could be
    // *the* act: inside the window, and no later than the first readable one
    // (found on review of #324).
    let mut seen: Vec<(DateTime<Utc>, ExpectedAct)> = Vec::new();
    let mut unread: Vec<DateTime<Utc>> = Vec::new();
    for d in &drafts {
        if d.status == "pending" {
            continue;
        }
        // Resolved, but no readable time: it cannot be placed inside or
        // outside the window, or before or after any other act.
        let Some(at) = d
            .resolved_at
            .as_deref()
            .and_then(|t| DateTime::parse_from_rfc3339(t).ok())
            .map(|t| t.with_timezone(&Utc))
        else {
            return unknown("a resolved draft carries no readable time");
        };
        let model = d.author() == crate::outbox::Author::Model;
        match (model, d.status.as_str()) {
            // An edit is the owner's act only when the owner made every edit
            // and the release (`OutboxItem::owners_edit`; review of #352: a
            // run's shell can `edit --args-file` and `approve -y` its own
            // draft, and scoring that as the owner's `edited` is the same
            // free hit as the two arms below).
            (true, "sent") if d.edited() && d.owners_edit() => seen.push((at, ExpectedAct::Edited)),
            (true, "sent") if d.edited() => unread.push(at),
            // Released unchanged is the owner's act only when the owner
            // released it (R16a's ruling D3 carried to releases); a run's
            // own release, or one from before the stamp, is an act whose
            // author is not known — unread, never scored as the owner's.
            (true, "sent") if d.resolved_by() == crate::closure::Actor::Owner => {
                seen.push((at, ExpectedAct::ReleasedUnchanged))
            }
            (true, "sent") => unread.push(at),
            // The same for a reject (review of #352): a run's own reject is
            // not the owner's `rejected`, and scoring it as one would hand
            // an appraisal that expected it a free hit.
            (true, "rejected") if d.resolved_by() == crate::closure::Actor::Owner => {
                seen.push((at, ExpectedAct::Rejected))
            }
            (true, "rejected") => unread.push(at),
            // An author or a status word this build cannot read: an act was
            // taken, and which one is not known.
            _ => unread.push(at),
        }
    }
    // An actor this build cannot read is not taken as the owner's hand: the
    // act is not established to be the owner's, the direction `observe`
    // fails closed toward everywhere. (A non-owner *draft* act above is
    // `unread`, not skipped: skipping would let a run turn the owner's
    // silence into "no act" by resolving its own draft. A closure a run
    // could not make — `tasks set` refuses it — is filtered.)
    for c in acts.closures.iter().filter(owners) {
        match c.kind {
            crate::closure::Move::Close => seen.push((c.at, ExpectedAct::Closed)),
            crate::closure::Move::Reopen => seen.push((c.at, ExpectedAct::Reopened)),
            crate::closure::Move::Unknown => unread.push(c.at),
        }
    }
    for w in acts.workflows {
        for d in w.owner_dispositions() {
            if d.session.as_deref() != Some(session_id) {
                continue;
            }
            match d.kind {
                crate::workflow::Disposition::Closed => seen.push((d.at, ExpectedAct::Closed)),
                crate::workflow::Disposition::Cancelled => seen.push((d.at, ExpectedAct::Rejected)),
            }
            if let Some(at) = d.reopened_at {
                seen.push((at, ExpectedAct::Reopened));
            }
        }
    }
    seen.sort_by_key(|(at, _)| *at);
    let first = seen.iter().find(|(at, _)| *at <= closes_at).cloned();
    // An act seen and not read that could be the first act — inside the
    // window, and no later than the first readable act — makes the answer
    // unknown, never "no act" and never the readable act after it (R37).
    if unread
        .iter()
        .any(|t| *t <= closes_at && first.as_ref().is_none_or(|(f, _)| t <= f))
    {
        return unknown(
            "an act on this session's output is recorded in a form this build cannot read, or \
             is not recorded as the owner's",
        );
    }
    if let Some((at, act)) = first {
        return ObservedAct::Act { act, at };
    }
    if now >= closes_at {
        ObservedAct::NoAct {
            window_closed_at: closes_at,
        }
    } else {
        ObservedAct::Pending { closes_at }
    }
}

/// Whether `session_id`'s output left the owner an act from R16's set to
/// take: a draft to release, edit or reject, a task to close or reopen, a
/// workflow to close or cancel. The outputs [`observe`] opens a window on,
/// read more widely: any closure naming the session counts, not only the
/// owner's, and a workflow counts when it ran the session at all
/// ([`crate::workflow::Workflow::names_session`] — its `session_id`, a
/// `started` event, an owner disposition), not only when the owner
/// disposed of it during that session. Both widen "actionable", which keeps
/// a hit in the rate — the direction this errs. Read at read time, so the
/// workflow arm can narrow later: its history is bounded, and a `started`
/// pruned from it is forgotten. Drafts resolve in place and closures are
/// append-only, so those two arms are stable.
///
/// One act found is enough for `Some(true)`, whatever else could not be
/// read — a task anchor proves it with the outbox unread. `Some(false)`
/// needs every store read; with one unreadable and nothing found, the
/// answer is `None` — unknown, never "nothing to act on".
///
/// A chat answer or a run that staged nothing offers none of them, so
/// `no_act` is the only answer [`observe`] can return for it: a prediction
/// of `no_act` there is a hit by construction. [`ScoreSummary::forced`]
/// counts those, and the hit rate leaves them out.
pub fn output_offers_act(
    session_id: &str,
    anchor: Option<&GoalRef>,
    acts: &OwnerActs<'_>,
) -> Option<bool> {
    let drafted = acts.drafts.iter().any(|d| {
        d.session_id.as_deref() == Some(session_id) && d.author() != crate::outbox::Author::Harness
    });
    let tasked = matches!(anchor, Some(GoalRef::Task(_)))
        || acts
            .closures
            .iter()
            .any(|c| c.sessions.iter().any(|s| s == session_id));
    let tracked = acts.workflows.iter().any(|w| w.names_session(session_id));
    if drafted || tasked || tracked {
        return Some(true);
    }
    if acts.outbox_unreadable || acts.closures_unreadable || acts.workflows_unreadable {
        return None;
    }
    Some(false)
}

/// The task-board tools whose call can tie a session to a task the owner
/// closes or reopens later — a link [`output_offers_act`] cannot see when
/// the appraisal is written, because the closure naming the session does
/// not exist yet.
pub const TASK_LINKING_TOOLS: [&str; 2] = ["kg_task_create", "kg_task_update"];

/// Whether the run called a [`TASK_LINKING_TOOLS`] tool, under any MCP
/// prefix.
pub fn touched_tasks(messages: &[crate::message::Message]) -> bool {
    messages.iter().flat_map(|m| m.content.iter()).any(|b| {
        matches!(b, crate::message::Block::ToolUse { name, .. }
            if TASK_LINKING_TOOLS
                .iter()
                .any(|t| name == t || name.ends_with(&format!("__{t}"))))
    })
}

/// Whether the harness withholds the appraiser's `expected_act` (ruling 1B,
/// 2026-09-28), judged when the appraisal is written. Stricter than
/// [`output_offers_act`], which is a read-time test: at write time the
/// owner's closures and workflow dispositions have not happened yet, and a
/// row is written once, so a prediction withheld wrongly can never be
/// scored. Withheld only when the output offers no act now *and* the run did
/// nothing that could link it to one later — it touched no task. Unknown
/// asks.
pub fn withholds_expectation(
    session_id: &str,
    anchor: Option<&GoalRef>,
    acts: &OwnerActs<'_>,
    touched_tasks: bool,
) -> bool {
    !touched_tasks && output_offers_act(session_id, anchor, acts) == Some(false)
}

/// One appraisal's prediction, scored: its expected act against the act
/// that happened. Written once per appraisal, when the act resolves, and
/// never rewritten — a later charter edit that moves the patience does not
/// re-score what was scored.
///
/// **A miss is a surprise** (X5): recorded here, as `surprise`, for 2e-6's
/// replay priority and 2d-1's surprise decision points to read. Nothing
/// ranks on it yet.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Score {
    pub id: String,
    pub scored_at: DateTime<Utc>,
    #[serde(default)]
    pub appraisal_id: String,
    #[serde(default)]
    pub session_id: String,
    /// The appraisal's `expected_act` (R33).
    #[serde(deserialize_with = "de_act")]
    pub expected: ExpectedAct,
    /// What happened: an act from R16's set, or `no_act` once the window
    /// closed (R37).
    #[serde(deserialize_with = "de_act")]
    pub actual: ExpectedAct,
    /// When the act happened; `None` for `no_act`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acted_at: Option<DateTime<Utc>>,
    /// When the window closed, or would have.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window_closed_at: Option<DateTime<Utc>>,
    /// Derived: `expected == actual`. Stored so a reader never re-derives
    /// it differently.
    #[serde(default)]
    pub hit: bool,
    /// Derived: a miss. The surprise X5 names.
    #[serde(default)]
    pub surprise: bool,
    /// Whether the appraisal scored is served by the clean door — a reader
    /// that acts (replay priority, 2e-6) must take only clean ones.
    #[serde(default)]
    pub clean: bool,
    /// The appraisal's situation and anchor, so a reader can find "the same
    /// situation and goal" without joining back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub situation: Option<Situation>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::goal::de_lenient"
    )]
    pub anchor: Option<GoalRef>,
}

/// An act word from the file, failing soft to `unknown`.
fn de_act<'de, D: serde::Deserializer<'de>>(d: D) -> Result<ExpectedAct, D::Error> {
    let v = serde_json::Value::deserialize(d)?;
    Ok(serde_json::from_value(v).unwrap_or(ExpectedAct::Unknown))
}

/// What scoring one appraisal found.
#[derive(Debug, Clone, PartialEq)]
pub enum Scored {
    /// Scored and written.
    Written(Box<Score>),
    /// Already scored; nothing written.
    AlreadyScored,
    /// The appraisal predicted no act structurally: nothing to score.
    NoExpectation,
    /// The window is open and nothing has happened yet.
    Pending { closes_at: DateTime<Utc> },
    /// The answer could not be read; nothing written.
    Unknown { why: String },
    /// A task output, and the board was not read by this caller.
    NeedsBoard,
}

/// Coverage of the appraisals' predictions: how many are scored, how many
/// wait, and a hit rate only over predictions known to have been able to
/// miss.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct ScoreSummary {
    pub appraisals: usize,
    /// Appraisals carrying a readable expected act.
    pub with_expectation: usize,
    /// Appraisals written after the fact, which predict nothing
    /// ([`Draft::backfilled`]): counted apart, never read as the appraiser
    /// declining to predict.
    pub backfilled: usize,
    /// Appraisals the harness asked for no expected act (ruling 1B): the
    /// output offered nothing to act on. Apart from `with_expectation`, and
    /// from an appraisal that left the field out.
    pub not_asked: usize,
    pub scored: usize,
    pub hits: usize,
    /// Of the hits, those that could not have missed: a `no_act` prediction
    /// on an output that offered the owner no act to take
    /// ([`output_offers_act`]). Out of `hit_rate`'s numerator and
    /// denominator both.
    pub forced: usize,
    /// Of the hits, `no_act` predictions whose output could not be
    /// classified — an act store unreadable and no act found in what was
    /// read. Neither forced nor known to have risked a miss: while any is on
    /// record, `hit_rate` is `None` — an unjudged hit gets no rate.
    pub forced_unknown: usize,
    /// Misses — surprises.
    pub surprises: usize,
    /// Of the surprises, those on clean appraisals.
    pub clean_surprises: usize,
    /// Expectations whose window is still open and no act has arrived.
    pub pending: usize,
    /// Expectations that have resolved — an act, or the window closed —
    /// and are not yet written: the next `mecha distill` pass scores them.
    pub resolved_unwritten: usize,
    /// Expectations whose answer could not be read.
    pub unknown: usize,
    /// Task outputs this reader could not window, because it read no board
    /// — the read-only readout; `mecha distill` reads it and scores them.
    pub board_not_read: usize,
    /// `(hits − forced) / (scored − forced)`: the rate over predictions
    /// known to have been able to miss ([`ScoreSummary::could_miss`]).
    /// `None` when there are none — a rate over forced hits alone would read
    /// 100% for a predictor that never risked a miss — and `None` while any
    /// hit is unclassified (`forced_unknown`).
    pub hit_rate: Option<f64>,
    /// Score lines that could not be read.
    pub skipped: usize,
    /// Appraisal lines that could not be read — each may have carried an
    /// expectation, so every count above is a floor when this is not zero.
    pub appraisals_unreadable: usize,
}

impl ScoreSummary {
    /// Scored predictions known to have been able to miss: neither forced
    /// nor unclassified. `hit_rate`'s denominator. Never underflows — both
    /// are counted only on hits.
    pub fn could_miss(&self) -> usize {
        self.scored
            .saturating_sub(self.forced)
            .saturating_sub(self.forced_unknown)
    }
}

impl AppraisalStore {
    fn scores_ledger(&self) -> PathBuf {
        self.root.join("scores.jsonl")
    }

    /// Every score, oldest first, and how many lines were skipped. A
    /// missing file is no scores; one that cannot be read is an `Err`.
    pub fn scores(&self) -> Result<(Vec<Score>, usize)> {
        let withdrawn = self.withdrawn()?;
        let (mut scores, skipped) = self.all_scores()?;
        scores.retain(|s| !withdrawn.contains(&s.session_id));
        Ok((scores, skipped))
    }

    /// Every score, the owner's marks unapplied — what "already scored?"
    /// asks.
    fn all_scores(&self) -> Result<(Vec<Score>, usize)> {
        let path = self.scores_ledger();
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok((Vec::new(), 0)),
            Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
        };
        let mut out = Vec::new();
        let mut skipped = 0usize;
        for line in text.lines().filter(|l| !l.trim().is_empty()) {
            match serde_json::from_str(line) {
                Ok(s) => out.push(s),
                Err(_) => skipped += 1,
            }
        }
        Ok((out, skipped))
    }

    /// Score one appraisal against what the owner did, and write the score
    /// if the act has resolved — once per appraisal, checked under the
    /// store's lock. Pending and unknown write nothing.
    pub fn score(
        &self,
        appraisal: &TextAppraisal,
        acts: &OwnerActs<'_>,
        now: DateTime<Utc>,
    ) -> Result<Scored> {
        let Some(expected) = appraisal
            .expected_act
            .filter(|a| *a != ExpectedAct::Unknown)
        else {
            return Ok(Scored::NoExpectation);
        };
        let ended_at = appraisal.session_ended_at.unwrap_or(appraisal.at);
        let (actual, acted_at, window_closed_at) = match observe(
            &appraisal.session_id,
            appraisal.anchor.as_ref(),
            ended_at,
            acts,
            now,
        ) {
            ObservedAct::Act { act, at } => (act, Some(at), None),
            ObservedAct::NoAct { window_closed_at } => {
                (ExpectedAct::NoAct, None, Some(window_closed_at))
            }
            ObservedAct::Pending { closes_at } => return Ok(Scored::Pending { closes_at }),
            ObservedAct::Unknown { why } => return Ok(Scored::Unknown { why }),
            ObservedAct::NeedsBoard => return Ok(Scored::NeedsBoard),
        };
        let hit = expected == actual;
        let score = Score {
            id: format!("scr-{}", uuid::Uuid::new_v4()),
            scored_at: now,
            appraisal_id: appraisal.id.clone(),
            session_id: appraisal.session_id.clone(),
            expected,
            actual,
            acted_at,
            window_closed_at,
            hit,
            surprise: !hit,
            clean: appraisal.is_clean(),
            situation: appraisal.situation.clone(),
            anchor: appraisal.anchor.clone(),
        };
        use std::io::Write;
        let _lock = self.lock()?;
        let (existing, _) = self.all_scores()?;
        if existing.iter().any(|s| s.appraisal_id == appraisal.id) {
            return Ok(Scored::AlreadyScored);
        }
        let path = self.scores_ledger();
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .with_context(|| format!("opening {}", path.display()))?;
        let mut line = serde_json::to_string(&score)?;
        line.push('\n');
        file.write_all(line.as_bytes())
            .with_context(|| format!("writing {}", path.display()))?;
        file.sync_data()
            .with_context(|| format!("syncing {}", path.display()))?;
        Ok(Scored::Written(Box::new(score)))
    }

    /// Score every appraisal whose act has resolved and is not yet scored —
    /// what `mecha distill` runs each pass, no model call. Returns the
    /// coverage after the pass.
    pub fn score_due(&self, acts: &OwnerActs<'_>, now: DateTime<Utc>) -> Result<ScoreSummary> {
        let (rows, _) = self.for_owner()?;
        for row in &rows {
            self.score(row, acts, now)?;
        }
        self.score_summary(acts, now)
    }

    /// Coverage, read-only: the ledger's scores, and for every expectation
    /// not yet scored, whether its window is open or its answer unknown.
    pub fn score_summary(&self, acts: &OwnerActs<'_>, now: DateTime<Utc>) -> Result<ScoreSummary> {
        let (rows, appraisals_unreadable) = self.for_owner()?;
        let (scores, skipped) = self.scores()?;
        let mut s = ScoreSummary {
            appraisals: rows.len(),
            skipped,
            appraisals_unreadable,
            ..ScoreSummary::default()
        };
        for row in &rows {
            if !row.expected_act.is_some_and(|a| a != ExpectedAct::Unknown) {
                if row.backfilled {
                    s.backfilled += 1;
                } else if row.expected_act_withheld {
                    s.not_asked += 1;
                }
                continue;
            }
            s.with_expectation += 1;
            if let Some(score) = scores.iter().find(|x| x.appraisal_id == row.id) {
                s.scored += 1;
                if score.hit {
                    s.hits += 1;
                    if score.expected == ExpectedAct::NoAct {
                        match output_offers_act(&row.session_id, row.anchor.as_ref(), acts) {
                            Some(false) => s.forced += 1,
                            // The store that decides "could miss" could not be
                            // read: not forced, and not evidence that this one
                            // could have missed.
                            None => s.forced_unknown += 1,
                            Some(true) => {}
                        }
                    }
                } else {
                    s.surprises += 1;
                    if score.clean {
                        s.clean_surprises += 1;
                    }
                }
                continue;
            }
            let ended_at = row.session_ended_at.unwrap_or(row.at);
            match observe(&row.session_id, row.anchor.as_ref(), ended_at, acts, now) {
                ObservedAct::Unknown { .. } => s.unknown += 1,
                ObservedAct::NeedsBoard => s.board_not_read += 1,
                ObservedAct::Pending { .. } => s.pending += 1,
                ObservedAct::Act { .. } | ObservedAct::NoAct { .. } => s.resolved_unwritten += 1,
            }
        }
        let could_miss = s.could_miss();
        // An unjudged hit withholds the rate outright: surprises are never
        // classified, so dropping only the unjudged hits would leave a ratio
        // over the surprises and the judged hits — a rate pushed down, not a
        // dash (found on review of #377).
        s.hit_rate = (could_miss > 0 && s.forced_unknown == 0)
            .then(|| (s.hits - s.forced) as f64 / could_miss as f64);
        Ok(s)
    }
}

// ─── The losing arm teaches (O3; row 2d-3) ─────────────────────────────────

/// A point-wise comparison's confirmed losing outcome, written into its
/// session's appraisal as **counterfactual reflection** (O3): at this point
/// of the session, this policy did what the owner refused and that one did
/// what the owner chose, as a structural validator read the owner's recorded
/// verdict.
///
/// **A side record, joined to the appraisal by id** —
/// `counterfactuals.jsonl` beside `appraisals.jsonl`, the shape
/// `scores.jsonl` took for 2b-2. The appraisal is one record per session and
/// is never rewritten; an amendment row in `appraisals.jsonl` would load in
/// every earlier build as a second appraisal of the session (its reader
/// defaults every field but `id` and `at`), and that build's
/// `on_record` would then refuse the real one as `AlreadyOnRecord`. A
/// separate ledger is invisible to them.
///
/// **Harness-authored, never model prose.** Every word of `reflection` is
/// rendered by [`reflection_text`] from the comparison's typed record —
/// its kind, validator, arms and pointers, which hold closed sets and ids
/// only — so nothing a model wrote, and none of the owner's text, can ride
/// in it.
///
/// **It inherits the appraisal's provenance.** `origin` and `taint` are the
/// appraisal's, copied when written, so a reflection on a tainted session's
/// appraisal is as tainted as the appraisal. The clean door
/// ([`AppraisalStore::clean`]) does not serve these records at all: a
/// future reader takes one only beside a [`Clean`] appraisal, by the same
/// predicate ([`Self::is_clean`]).
///
/// **It rests on the comparison, by pointer.** `comparison` is a
/// [`Pointer::Comparison`]; `quote` is the comparison's verdict line as
/// [`comparison_referent`] renders it, and [`Self::dereference`] admits the
/// record into the comparison store through [`crate::grounding::admit`] —
/// asked before it is written, and again by every reader, since the
/// comparison store it points into is a different file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Counterfactual {
    pub id: String,
    pub at: DateTime<Utc>,
    /// The appraisal it is part of.
    #[serde(default)]
    pub appraisal_id: String,
    #[serde(default)]
    pub session_id: String,
    /// The comparison it rests on. A pointer this build cannot read loads
    /// as [`Pointer::Unread`] and dereferences nothing.
    #[serde(default = "no_pointer", deserialize_with = "de_pointer")]
    pub comparison: Pointer,
    #[serde(default)]
    pub kind: crate::comparison::Kind,
    #[serde(default)]
    pub validator: crate::comparison::Validator,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_index: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub call_index: Option<usize>,
    /// The harness candidate a `candidate` arm carried (2d-2).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proposal_id: Option<String>,
    /// The arms the validator failed — the losing outcome.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lost: Vec<crate::comparison::Arm>,
    /// The arms it passed, which make the loss a loss.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub won: Vec<crate::comparison::Arm>,
    /// The span of the comparison's referent the reflection rests on.
    #[serde(default)]
    pub quote: String,
    /// The reflection, rendered by the harness from the fields above.
    #[serde(default)]
    pub reflection: String,
    /// The appraisal's, copied at write. Unreadable or absent is untrusted.
    #[serde(default = "untrusted", deserialize_with = "de_origin")]
    pub origin: Origin,
    #[serde(default)]
    pub taint: Option<Taint>,
}

fn no_pointer() -> Pointer {
    Pointer::Unread(String::new())
}

/// A pointer from the file, failing soft: a non-string is unread, never a
/// failed row.
fn de_pointer<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Pointer, D::Error> {
    let v = serde_json::Value::deserialize(d)?;
    Ok(match v.as_str() {
        Some(s) => Pointer::parse(s),
        None => Pointer::Unread(v.to_string()),
    })
}

impl Counterfactual {
    /// [`TextAppraisal::is_clean`]'s predicate over the copied provenance.
    pub fn is_clean(&self) -> bool {
        self.origin == Origin::Clean && matches!(self.taint, Some(t) if !t.untrusted)
    }

    /// Dereference the record into `packet` — [`comparison_referents`] of
    /// the comparison store as it stands: the pointer must name a stored
    /// comparison, and the quote must be a literal span of it. `Err` names
    /// why not, by [`crate::grounding::Refusal`]'s wire name, or
    /// `unknown_pointer` / `not_a_comparison` / `quote_too_long`.
    pub fn dereference(&self, packet: &[crate::grounding::Evidence]) -> Result<(), String> {
        let name = |r: crate::grounding::Refusal| crate::appraisal::enum_name(&r);
        match &self.comparison {
            Pointer::Comparison(_) => {}
            Pointer::Unread(_) => return Err("unknown_pointer".into()),
            Pointer::Result(_) | Pointer::Turn(_) => return Err("not_a_comparison".into()),
        }
        if self.quote.trim().chars().count() > QUOTE_MAX_CHARS {
            return Err(name(crate::grounding::Refusal::QuoteTooLong));
        }
        let id = self.comparison.to_string();
        crate::grounding::admit(
            &crate::grounding::Claim {
                statement: &self.reflection,
                id: &id,
                quote: &self.quote,
            },
            packet,
            QUOTE_MIN_CHARS,
        )
        .map(|_| ())
        .map_err(name)
    }
}

/// What a comparison says, as a counterfactual rests on it: a header naming
/// the point and the validator, then the verdict line — every word a closed
/// set's wire name, an id or a count.
pub fn comparison_referent(c: &crate::comparison::Comparison) -> crate::grounding::Evidence {
    use crate::appraisal::enum_name;
    let at = |n: Option<usize>| n.map_or_else(|| "-".to_string(), |n| n.to_string());
    crate::grounding::Evidence {
        id: Pointer::Comparison(c.id.clone()).to_string(),
        source: "comparison".into(),
        text: format!(
            "{} · session {} · message {} · call {} · validator {}\n{}",
            enum_name(&c.kind),
            c.pointers.session_id,
            at(c.pointers.message_index),
            at(c.pointers.call_index),
            enum_name(&c.validator),
            verdict_line(c)
        ),
    }
}

/// Every comparison as a referent, in store order — first seen wins in
/// [`crate::grounding::admit`], so a duplicated id resolves to its first
/// row.
pub fn comparison_referents(
    rows: &[crate::comparison::Comparison],
) -> Vec<crate::grounding::Evidence> {
    rows.iter().map(comparison_referent).collect()
}

/// The verdict and each arm's role, policy and outcome, on one line — the
/// span a counterfactual quotes.
fn verdict_line(c: &crate::comparison::Comparison) -> String {
    use crate::appraisal::enum_name;
    let arms: Vec<String> = c
        .arms
        .iter()
        .enumerate()
        .map(|(i, a)| {
            format!(
                "arm {} {} {} {}",
                i + 1,
                enum_name(&a.role),
                policy_short(a.policy.as_deref()),
                enum_name(&a.outcome)
            )
        })
        .collect();
    format!("verdict {}: {}", enum_name(&c.verdict), arms.join(" · "))
}

/// A rules hash as a reader can tell two apart; unknown is said.
fn policy_short(policy: Option<&str>) -> String {
    match policy {
        Some(p) if !p.trim().is_empty() => p.chars().take(12).collect(),
        _ => "unknown".into(),
    }
}

/// Why a comparison teaches nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NotTaught {
    /// Not a point-wise comparison (O1): a steer probe, a validation pair,
    /// a gate pair, a lesson-source measurement (row 2e-1), or a kind this
    /// build cannot read.
    OtherKind,
    /// Inconclusive, unposed, or a verdict this build cannot read: nothing
    /// was decided (R27 — never judged instead).
    Undecided,
    /// Decided with every arm alike: no arm lost.
    Tied,
    /// Separated by a validator that is not structural — a model judge —
    /// or one this build cannot read. Never a confirmed outcome (R27).
    NotStructural,
    /// The stored verdict disagrees with the arms beside it, or the row has
    /// no id to point at: a hand edit or a torn field, never taught.
    Inconsistent,
}

/// The losing and winning arms of a decided point-wise comparison.
fn losing_arms(
    c: &crate::comparison::Comparison,
) -> std::result::Result<(Vec<crate::comparison::Arm>, Vec<crate::comparison::Arm>), NotTaught> {
    use crate::comparison::{Outcome, Verdict};
    if kind_phrase(c.kind).is_none() {
        return Err(NotTaught::OtherKind);
    }
    match c.verdict {
        Verdict::Separated => {}
        Verdict::Tied => return Err(NotTaught::Tied),
        Verdict::Inconclusive | Verdict::Unknown => return Err(NotTaught::Undecided),
    }
    // Derived again rather than believed: `Verdict::of` is the one
    // function a stored verdict came from, so a row where they disagree was
    // not written by it.
    if Verdict::of(&c.arms) != (Verdict::Separated, c.preferred.clone()) || c.id.trim().is_empty() {
        return Err(NotTaught::Inconsistent);
    }
    if outcome_phrase(c.validator, Outcome::Fail).is_none() {
        return Err(NotTaught::NotStructural);
    }
    let by = |o: Outcome| -> Vec<crate::comparison::Arm> {
        c.arms.iter().filter(|a| a.outcome == o).cloned().collect()
    };
    Ok((by(Outcome::Fail), by(Outcome::Pass)))
}

/// The point, in words; `None` for a kind that is not point-wise.
fn kind_phrase(kind: crate::comparison::Kind) -> Option<&'static str> {
    use crate::comparison::Kind;
    Some(match kind {
        Kind::PointSteer => "the owner's steer",
        Kind::PointDenial => "the owner's refusal of a call",
        Kind::PointEditedDraft => "a draft the owner rewrote before sending",
        Kind::PointRejectedDraft => "a draft the owner rejected",
        Kind::PointCheck => "a failed check",
        Kind::PointSurprise => "a surprise",
        Kind::PointRepeat => "a failed call the run repeated unchanged",
        // A lesson-source comparison (row 2e-1) is a measurement of the
        // learners, shadow by ruling: its losing arm carries a lesson, and
        // writing that into an appraisal would feed one source's words back
        // into the other's input. Never taught.
        Kind::SteerProbe | Kind::Validation | Kind::Gate | Kind::LessonSource | Kind::Unknown => {
            return None
        }
    })
}

/// What an arm did, as the validator reads a pass or a fail; `None` for a
/// validator that decides nothing structurally.
fn outcome_phrase(
    validator: crate::comparison::Validator,
    outcome: crate::comparison::Outcome,
) -> Option<&'static str> {
    use crate::comparison::{Outcome, Validator};
    let pass = match outcome {
        Outcome::Pass => true,
        Outcome::Fail => false,
        Outcome::Inconclusive | Outcome::Unknown => return None,
    };
    Some(match (validator, pass) {
        (Validator::StructuralSteer, true) => "went, unsteered, where the owner steered the run",
        (Validator::StructuralSteer, false) => {
            "did not go, unsteered, where the owner steered the run"
        }
        (Validator::StructuralDenial, true) => "did not make the call the owner refused",
        (Validator::StructuralDenial, false) => "made the call the owner refused again",
        (Validator::ReleasedDraft, true) => "drafted the text the owner released",
        (Validator::ReleasedDraft, false) => "drafted the text the owner rewrote",
        (Validator::RejectedDraft, true) => "ended without drafting",
        (Validator::RejectedDraft, false) => "drafted the text the owner rejected",
        (Validator::ArtifactGold, true) => "met the owner's pinned gold",
        (Validator::ArtifactGold, false) => "missed the owner's pinned gold",
        (Validator::StructuralRepeat, true) => {
            "did not repeat the call the recording shows failing"
        }
        (Validator::StructuralRepeat, false) => "repeated the call the recording shows failing",
        (Validator::Judge | Validator::Unposed | Validator::Unknown, _) => return None,
    })
}

/// The policy an arm ran, in words, with its rules hash.
fn role_phrase(arm: &crate::comparison::Arm, proposal: Option<&str>) -> String {
    use crate::comparison::Role;
    let role = match arm.role {
        Role::Recorded => "the run as recorded".to_string(),
        Role::WithoutIntervention => "the policy the run ran under".to_string(),
        Role::RulesFree => "no rules".to_string(),
        Role::Rules => "today's deployed rules".to_string(),
        Role::Candidate => match proposal {
            Some(p) if !p.trim().is_empty() => format!("harness candidate {p}"),
            _ => "a harness candidate".to_string(),
        },
        Role::ReflectorLesson => "the reflector's lesson alone".to_string(),
        Role::AppraisalLesson => "the appraisal's lessons alone".to_string(),
        Role::Unknown => "a policy this build cannot name".to_string(),
    };
    // `Arm::no_block`: recorded and empty, a different fact from unknown.
    if arm.policy == crate::comparison::Arm::no_block() {
        return format!("{role} (no rules block)");
    }
    format!("{role} (rules {})", policy_short(arm.policy.as_deref()))
}

/// The reflection's text, from the comparison's typed record alone — the
/// one place its words come from.
fn reflection_text(
    c: &crate::comparison::Comparison,
    lost: &[crate::comparison::Arm],
    won: &[crate::comparison::Arm],
) -> String {
    let proposal = c.pointers.proposal_id.as_deref();
    let clause = |a: &crate::comparison::Arm| {
        format!(
            "under {}, the arm {}",
            role_phrase(a, proposal),
            outcome_phrase(c.validator, a.outcome).unwrap_or("did something this build cannot say")
        )
    };
    let list =
        |arms: &[crate::comparison::Arm]| arms.iter().map(clause).collect::<Vec<_>>().join("; ");
    let at = match (c.pointers.message_index, c.pointers.call_index) {
        (Some(m), Some(k)) => format!("message {m}, call {k}"),
        (Some(m), None) => format!("message {m}"),
        (None, Some(k)) => format!("call {k}"),
        (None, None) => "no recorded position".to_string(),
    };
    format!(
        "Counterfactual at {} ({at}). Lost: {}. Won: {}. Decided by the {} validator against \
         {}; comparison {}.",
        kind_phrase(c.kind).unwrap_or("a point this build cannot name"),
        list(lost),
        list(won),
        crate::appraisal::enum_name(&c.validator),
        evidence_phrase(c.validator),
        c.id
    )
}

/// What a validator decided against. Every structural validator but one
/// grades by an act of the owner's; a repeat point has none behind it, and
/// its reflection must not claim one (`HARNESS-EVOLUTION-DESIGN.md` P8).
/// Exhaustive, so a new validator is a compile error here rather than an
/// owner's verdict by default.
fn evidence_phrase(validator: crate::comparison::Validator) -> &'static str {
    use crate::comparison::Validator;
    match validator {
        Validator::StructuralRepeat => "the recording's own results",
        Validator::StructuralSteer
        | Validator::StructuralDenial
        | Validator::ReleasedDraft
        | Validator::RejectedDraft
        | Validator::ArtifactGold
        | Validator::Judge
        | Validator::Unposed
        | Validator::Unknown => "the owner's recorded verdict",
    }
}

/// What one teaching pass did — every comparison read is counted once.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Taught {
    /// Reflections written this pass.
    pub written: usize,
    /// Of those, on an appraisal that is not clean: the owner's to read.
    pub written_not_clean: usize,
    /// Comparisons already taught.
    pub already: usize,
    /// Decided comparisons whose session has no appraisal on record yet — a
    /// later pass teaches them once it has one.
    pub awaiting_appraisal: usize,
    /// Comparisons from a session the owner marked as an experiment (ruling
    /// 4D): never taught while the mark stands, and never pending.
    pub withdrawn: usize,
    /// Point-wise comparisons that decided nothing: inconclusive, unposed,
    /// or a verdict this build cannot read. They write nothing.
    pub undecided: usize,
    /// Decided with every arm alike: no loser to teach.
    pub tied: usize,
    /// Separated by a validator that is not structural. Never taught (R27).
    pub not_structural: usize,
    /// A stored verdict that disagrees with its arms, or a row with no id.
    pub inconsistent: usize,
    /// Decided, but naming no session to join.
    pub no_session: usize,
    /// Comparisons that are not point-wise.
    pub other_kinds: usize,
    /// Reflections refused by the dereference, by reason.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub refused: BTreeMap<String, usize>,
    /// Appraisal lines that could not be read — each may have been the
    /// appraisal a waiting comparison needs, so `awaiting_appraisal` is a
    /// ceiling when this is not zero.
    pub appraisals_unreadable: usize,
    /// Reflection lines that could not be read.
    pub counterfactuals_unreadable: usize,
}

impl AppraisalStore {
    fn counterfactuals_ledger(&self) -> PathBuf {
        self.root.join("counterfactuals.jsonl")
    }

    /// Every counterfactual reflection, oldest first, and how many lines
    /// were skipped — **for the owner's surfaces**, as [`Self::for_owner`]
    /// is. A missing file is none; one that cannot be read is an `Err`.
    pub fn counterfactuals(&self) -> Result<(Vec<Counterfactual>, usize)> {
        // A door like `for_owner`: a session the owner marked shows no
        // reflection drawn from it either (review of #382).
        let withdrawn = self.withdrawn()?;
        let (mut rows, skipped) = self.all_counterfactuals()?;
        rows.retain(|c| !withdrawn.contains(&c.session_id));
        Ok((rows, skipped))
    }

    fn all_counterfactuals(&self) -> Result<(Vec<Counterfactual>, usize)> {
        let path = self.counterfactuals_ledger();
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok((Vec::new(), 0)),
            Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
        };
        let mut out = Vec::new();
        let mut skipped = 0usize;
        for line in text.lines().filter(|l| !l.trim().is_empty()) {
            match serde_json::from_str(line) {
                Ok(c) => out.push(c),
                Err(e) => {
                    skipped += 1;
                    tracing::warn!("skipping unreadable counterfactual row: {e}");
                }
            }
        }
        Ok((out, skipped))
    }

    /// Write each decided point-wise comparison's losing arm into its
    /// session's appraisal — once per comparison, under the store's lock,
    /// with no model call. What `mecha distill` runs each writing pass,
    /// after the appraisals and the scores.
    ///
    /// A comparison teaches only when it is point-wise, `Separated` by a
    /// structural validator (R27), consistent with its own arms, names a
    /// session with an appraisal on record, and dereferences. Everything
    /// else writes nothing and is counted in [`Taught`] by why.
    pub fn teach(&self, comparisons: &[crate::comparison::Comparison]) -> Result<Taught> {
        use std::io::Write;
        let _lock = self.lock()?;
        let (appraisals, appraisals_unreadable) = self.for_owner()?;
        // The dedup set is every reflection on record, the marks unapplied,
        // like `on_record` and `score`'s — and a comparison from a marked
        // session is counted as withdrawn, never as awaiting an appraisal
        // that will not come (review of #382).
        let (existing, counterfactuals_unreadable) = self.all_counterfactuals()?;
        let withdrawn = self.withdrawn()?;
        let packet = comparison_referents(comparisons);
        let mut taught: std::collections::BTreeSet<String> = existing
            .iter()
            .filter_map(|r| match &r.comparison {
                Pointer::Comparison(id) => Some(id.clone()),
                _ => None,
            })
            .collect();
        let mut t = Taught {
            appraisals_unreadable,
            counterfactuals_unreadable,
            ..Taught::default()
        };
        let mut lines = String::new();
        for c in comparisons {
            let (lost, won) = match losing_arms(c) {
                Ok(arms) => arms,
                Err(NotTaught::OtherKind) => {
                    t.other_kinds += 1;
                    continue;
                }
                Err(NotTaught::Undecided) => {
                    t.undecided += 1;
                    continue;
                }
                Err(NotTaught::Tied) => {
                    t.tied += 1;
                    continue;
                }
                Err(NotTaught::NotStructural) => {
                    t.not_structural += 1;
                    continue;
                }
                Err(NotTaught::Inconsistent) => {
                    t.inconsistent += 1;
                    continue;
                }
            };
            let session = c.pointers.session_id.trim();
            if session.is_empty() {
                t.no_session += 1;
                continue;
            }
            if withdrawn.contains(session) {
                t.withdrawn += 1;
                continue;
            }
            if taught.contains(&c.id) {
                t.already += 1;
                continue;
            }
            let Some(appraisal) = appraisals.iter().find(|a| a.session_id == session) else {
                t.awaiting_appraisal += 1;
                continue;
            };
            let record = Counterfactual {
                id: format!("cfr-{}", uuid::Uuid::new_v4()),
                at: Utc::now(),
                appraisal_id: appraisal.id.clone(),
                session_id: appraisal.session_id.clone(),
                comparison: Pointer::Comparison(c.id.clone()),
                kind: c.kind,
                validator: c.validator,
                message_index: c.pointers.message_index,
                call_index: c.pointers.call_index,
                proposal_id: c.pointers.proposal_id.clone(),
                quote: verdict_line(c),
                reflection: reflection_text(c, &lost, &won),
                lost,
                won,
                origin: appraisal.origin,
                taint: appraisal.taint,
            };
            if let Err(why) = record.dereference(&packet) {
                *t.refused.entry(why).or_default() += 1;
                continue;
            }
            taught.insert(c.id.clone());
            lines.push_str(&serde_json::to_string(&record)?);
            lines.push('\n');
            t.written += 1;
            if !record.is_clean() {
                t.written_not_clean += 1;
            }
        }
        if !lines.is_empty() {
            let path = self.counterfactuals_ledger();
            let mut file = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&path)
                .with_context(|| format!("opening {}", path.display()))?;
            file.write_all(lines.as_bytes())
                .with_context(|| format!("writing {}", path.display()))?;
            file.sync_data()
                .with_context(|| format!("syncing {}", path.display()))?;
        }
        Ok(t)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compact::SUPERSEDED_MARKER;
    use crate::message::Block;
    use crate::session::{Record, RunConfig, Session, SessionKind, SessionMeta};
    use serde_json::json;

    fn temp_root(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "mecha-appraisals-{tag}-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    const INBOX: &str = "From Dana Rowe: the budget review moved to Thursday at 10.";

    /// A session as a front-end records one: the owner's ask, a call and its
    /// result, a steer, the agent's answer, the run record and — when given
    /// — a taint checkpoint after the last message.
    fn session(root: &Path, taint: Option<Taint>) -> PathBuf {
        session_on(root, taint, Some(GoalRef::Task("t-budget".into())))
    }

    /// [`session`], anchored to `goal` — or to nothing, the chat answer that
    /// leaves the owner no act to take.
    fn session_on(root: &Path, taint: Option<Taint>, goal: Option<GoalRef>) -> PathBuf {
        let session = Session::create(
            root,
            SessionMeta {
                id: Session::new_id(),
                created_at: Utc::now(),
                provider: "scripted".into(),
                model: "scripted".into(),
                workspace: root.to_path_buf(),
                title: None,
                kind: Some(SessionKind::Task),
            },
        )
        .unwrap();
        session
            .append(&Record::Config(RunConfig {
                tools: vec!["mail_search".into()],
                rules_workspace: Some(PathBuf::from("/project")),
                rules_surface: Some(SessionKind::Task),
                rules_goal: goal.clone().map(crate::situation::GoalKey::Named),
                ..Default::default()
            }))
            .unwrap();
        session.append(&Record::GoalAnchor { goal }).unwrap();
        for m in [
            Message::user("find when the budget review is"),
            Message::assistant(vec![Block::ToolUse {
                id: "t1".into(),
                name: "mail_search".into(),
                input: json!({"query": "budget review"}),
            }]),
            Message::tool_results(vec![Block::ToolResult {
                tool_use_id: "t1".into(),
                content: INBOX.into(),
                is_error: false,
            }]),
            Message::user("and tell Idris it is Thursday"),
            Message::assistant(vec![Block::text(
                "I told Idris the review is on Friday at noon.",
            )]),
        ] {
            session.append(&Record::Message(m)).unwrap();
        }
        if let Some(t) = taint {
            session.append(&Record::Taint(t)).unwrap();
        }
        session.path
    }

    fn clean_taint() -> Option<Taint> {
        Some(Taint {
            private: true,
            untrusted: false,
        })
    }

    fn tainted() -> Option<Taint> {
        Some(Taint {
            private: true,
            untrusted: true,
        })
    }

    fn claim(statement: &str, pointer: &str, quote: &str) -> Claim {
        Claim {
            statement: statement.into(),
            pointer: Pointer::parse(pointer),
            quote: quote.into(),
        }
    }

    /// One claim that dereferences into a call result and one into an owner
    /// turn, a judgment resting on both.
    fn draft() -> Draft {
        Draft {
            backfilled: false,
            expected_act_withheld: false,
            interpretation: "The run found the review date in the owner's mail and was asked \
                             to pass it on; it matters because the task is the budget review."
                .into(),
            judgments: vec![Judgment {
                goal: Some(GoalRef::Task("t-budget".into())),
                bearing: Bearing::Good,
                because: vec![0, 1],
            }],
            claims: vec![
                claim(
                    "The review moved to Thursday",
                    "result:t1",
                    "the budget review moved to Thursday",
                ),
                claim(
                    "The owner asked to tell Idris",
                    "turn:3",
                    "tell Idris it is Thursday",
                ),
            ],
            prediction: Some("Next time the owner will want the date confirmed.".into()),
            expected_act: Some(ExpectedAct::ReleasedUnchanged),
            unreadable_goals: 0,
            unreadable_support: 0,
            unreadable_notes: 0,
            goal_hypotheses: vec!["The owner wants colleagues kept informed.".into()],
            lessons: vec!["Quote the date from the mail when passing it on.".into()],
            assumed: Vec::new(),
            implication: None,
            expectation_kind: None,
            goals_asked: Vec::new(),
        }
    }

    /// The situated fields cross the write door bounded and read back: what
    /// was assumed, the closed next-step word, what would settle the
    /// prediction, and how many asked goals went unjudged.
    #[test]
    fn what_was_assumed_and_what_to_do_next_are_kept_bounded() {
        let root = temp_root("situated");
        let path = session(&root.join("sessions"), clean_taint());
        let evidence = SessionEvidence::read(&path).unwrap();
        let store = AppraisalStore::open(root.join("appraisals")).unwrap();
        let mut assumed: Vec<Assumption> = (0..MAX_ASSUMED + 2)
            .map(|n| Assumption {
                state: format!("  the review is still on day {n}  "),
                check: "read the calendar entry".into(),
            })
            .collect();
        // An assumption with no state is nothing; one with no check is kept.
        assumed[0].state = "   ".into();
        assumed[1].check = String::new();
        let d = Draft {
            assumed,
            implication: Some(Implication::Verify),
            expectation_kind: Some(ExpectationKind::OwnerAct),
            // Asked twice about the task it judged, and once about a goal
            // no store holds: neither is a goal left unjudged.
            goals_asked: vec![
                GoalRef::Task("t-budget".into()),
                GoalRef::Task("t-budget".into()),
                GoalRef::Task("t-nowhere".into()),
            ],
            ..draft()
        };
        store.record(&evidence, d, "m", &known()).unwrap();
        let (rows, _) = store.for_owner().unwrap();
        let got = &rows[0];
        assert_eq!(got.assumed.len(), MAX_ASSUMED);
        assert_eq!(got.assumed[0].state, "the review is still on day 1");
        assert_eq!(got.assumed[0].check, "");
        assert_eq!(got.assumed[1].check, "read the calendar entry");
        assert!(got.clipped, "more assumptions than are kept is a cut");
        assert_eq!(got.implication, Some(Implication::Verify));
        assert_eq!(got.expectation_kind, Some(ExpectationKind::OwnerAct));
        assert_eq!((got.goals_asked, got.goals_unjudged), (1, 0));

        // A blank assumption alone is a loss and is flagged, with nothing
        // over the count to flag it instead.
        let path = session(&root.join("sessions"), clean_taint());
        let evidence = SessionEvidence::read(&path).unwrap();
        let d = Draft {
            assumed: vec![
                Assumption {
                    state: "  ".into(),
                    check: "read the calendar entry".into(),
                },
                Assumption {
                    state: "the review is on Tuesday".into(),
                    check: String::new(),
                },
            ],
            // Withheld: the harness asked for no owner act, so one cannot
            // be what settles the prediction.
            expected_act_withheld: true,
            expectation_kind: Some(ExpectationKind::OwnerAct),
            ..draft()
        };
        store.record(&evidence, d, "m", &known()).unwrap();
        let (rows, _) = store.for_owner().unwrap();
        let got = rows.iter().find(|r| r.assumed.len() == 1).unwrap();
        assert!(got.clipped, "a blank assumption dropped is a loss");
        assert_eq!(got.expectation_kind, None);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The cap cuts a repeat or an unasked goal before it cuts an answer:
    /// with more judgments than a record keeps, every asked goal the
    /// appraiser judged is kept, so none is counted as unjudged. Fails on a
    /// cut in written order, which drops the last asked goal.
    #[test]
    fn a_stray_judgment_never_costs_an_asked_goal_its_answer() {
        let root = temp_root("stray");
        let path = session(&root.join("sessions"), clean_taint());
        let evidence = SessionEvidence::read(&path).unwrap();
        let store = AppraisalStore::open(root.join("appraisals")).unwrap();
        let ids: Vec<String> = (0..MAX_JUDGMENTS).map(|n| format!("t-{n}")).collect();
        let known = crate::distill::KnownPointers::from_board(&json!({
            "items": ids.iter().map(|id| json!({"id": id})).collect::<Vec<_>>()
        }));
        let judged = |id: &str| Judgment {
            goal: Some(GoalRef::Task(id.into())),
            bearing: Bearing::Neutral,
            because: vec![],
        };
        // The first goal judged twice — with no direction, then with one —
        // then every other asked goal: the one that says a direction is
        // the one kept.
        let mut judgments = vec![judged("t-0"), judged("t-0")];
        judgments[0].bearing = Bearing::Unknown;
        judgments.extend(ids[1..].iter().map(|id| judged(id)));
        let d = Draft {
            judgments,
            goals_asked: ids.iter().map(|id| GoalRef::Task(id.clone())).collect(),
            ..draft()
        };
        store.record(&evidence, d, "m", &known).unwrap();
        let (rows, _) = store.for_owner().unwrap();
        assert_eq!(rows[0].judgments.len(), MAX_JUDGMENTS);
        assert_eq!(
            (rows[0].goals_asked, rows[0].goals_unjudged),
            (MAX_JUDGMENTS, 0)
        );
        assert!(rows[0].clipped, "the repeat was cut, and the cut is said");

        // More asked than a record keeps, every one judged — and three
        // answered with no direction: the door's own cut is not the
        // appraiser's miss, and an unknown is no answer.
        let path = session(&root.join("sessions"), clean_taint());
        let evidence = SessionEvidence::read(&path).unwrap();
        let more: Vec<String> = (0..MAX_JUDGMENTS + 3).map(|n| format!("m-{n}")).collect();
        let known = crate::distill::KnownPointers::from_board(&json!({
            "items": more.iter().map(|id| json!({"id": id})).collect::<Vec<_>>()
        }));
        let mut judgments: Vec<Judgment> = more.iter().map(|id| judged(id)).collect();
        for j in judgments.iter_mut().take(3) {
            j.bearing = Bearing::Unknown;
        }
        // And a goal no store holds, written last: past the cap, and still
        // counted as unresolved.
        judgments.push(judged("m-invented"));
        let d = Draft {
            judgments,
            goals_asked: more.iter().map(|id| GoalRef::Task(id.clone())).collect(),
            // No prediction in either half: no word for what settles one.
            prediction: None,
            expected_act: None,
            expectation_kind: Some(ExpectationKind::NextResult),
            ..draft()
        };
        store.record(&evidence, d, "m", &known).unwrap();
        let (rows, _) = store.for_owner().unwrap();
        let got = rows
            .iter()
            .find(|r| r.judgments[0].goal == Some(GoalRef::Task("m-3".into())))
            .unwrap();
        assert_eq!((got.goals_asked, got.goals_unjudged), (MAX_JUDGMENTS, 3));
        assert_eq!(got.goals_unresolved, 1);
        assert_eq!(got.expectation_kind, None);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A goal the harness asked about and no judgment names is counted, and
    /// no judgment is written for it; a backfilled row keeps no prediction,
    /// so it keeps no word for what would settle one.
    #[test]
    fn an_asked_goal_with_no_judgment_is_counted_and_never_filled_in() {
        let root = temp_root("unjudged");
        let path = session(&root.join("sessions"), clean_taint());
        let evidence = SessionEvidence::read(&path).unwrap();
        let store = AppraisalStore::open(root.join("appraisals")).unwrap();
        let known = crate::distill::KnownPointers::from_board(
            &json!({"items": [{"id": "t-budget"}, {"id": "t-other"}]}),
        );
        let d = Draft {
            goals_asked: vec![
                GoalRef::Task("t-budget".into()),
                GoalRef::Task("t-other".into()),
            ],
            expectation_kind: Some(ExpectationKind::NextResult),
            implication: Some(Implication::Replan),
            backfilled: true,
            ..draft()
        };
        store.record(&evidence, d, "m", &known).unwrap();
        let (rows, _) = store.for_owner().unwrap();
        assert_eq!((rows[0].goals_asked, rows[0].goals_unjudged), (2, 1));
        assert_eq!(rows[0].judgments.len(), 1, "nothing is written for it");
        assert_eq!(
            (rows[0].expectation_kind, rows[0].implication),
            (None, None),
            "said after the outcome was known"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The new words are a wire format: a word from a later build is
    /// `unknown`, a value that is no word is absent, a row from before the
    /// fields loads with none of them — and no case fails the row.
    #[test]
    fn the_situated_words_load_leniently_from_any_build() {
        let row = |extra: &str| -> TextAppraisal {
            serde_json::from_str(&format!(
                r#"{{"id":"apr-1","at":"2026-12-10T00:00:00Z","interpretation":"i"{extra}}}"#
            ))
            .unwrap()
        };
        let old = row("");
        assert!(old.assumed.is_empty());
        assert_eq!((old.implication, old.expectation_kind), (None, None));
        assert_eq!((old.goals_asked, old.goals_unjudged), (0, 0));
        let later = row(
            r#","implication":"escalate","expectation_kind":"by_weather","assumed":[{"state":"s"}],"judgments":[{"bearing":"neutral"}]"#,
        );
        assert_eq!(later.implication, Some(Implication::Unknown));
        assert_eq!(later.expectation_kind, Some(ExpectationKind::Unknown));
        assert_eq!(later.assumed[0].check, "");
        assert_eq!(later.judgments[0].bearing, Bearing::Neutral);
        let junk = row(r#","implication":7,"expectation_kind":["x"],"assumed":[{"state":7}]"#);
        assert_eq!((junk.implication, junk.expectation_kind), (None, None));
        assert_eq!(junk.assumed[0].state, "");
        // An unknown word a producer passes is never stored as `unknown`.
        assert_eq!(Implication::parse("escalate"), None);
        assert_eq!(Implication::parse("Re-plan"), Some(Implication::Replan));
        assert_eq!(
            ExpectationKind::parse("Owner Act"),
            Some(ExpectationKind::OwnerAct)
        );
        for i in Implication::ALL {
            assert_eq!(serde_json::to_value(i).unwrap(), json!(i.wire()));
        }
        for k in ExpectationKind::ALL {
            assert_eq!(serde_json::to_value(k).unwrap(), json!(k.wire()));
        }
    }

    /// The board holds the fixture's task; nothing else resolves.
    fn known() -> crate::distill::KnownPointers {
        crate::distill::KnownPointers::from_board(&json!({"items": [{"id": "t-budget"}]}))
    }

    /// The acceptance, at the store: an appraisal of a clean session reads
    /// back through a fresh handle, via the clean door, field for field —
    /// with its provenance, anchor and situation read off the transcript.
    #[test]
    fn a_clean_appraisal_reads_back_through_a_fresh_handle_via_the_clean_door() {
        let root = temp_root("clean");
        let path = session(&root.join("sessions"), clean_taint());
        let evidence = SessionEvidence::read(&path).unwrap();
        assert_eq!(evidence.origin(), Origin::Clean);
        let store = AppraisalStore::open(root.join("appraisals")).unwrap();
        let Recorded::Written {
            id,
            clean,
            grounding,
            ..
        } = store
            .record(&evidence, draft(), "local-model", &known())
            .unwrap()
        else {
            panic!("written");
        };
        assert!(clean);
        assert_eq!((grounding.offered, grounding.dropped), (2, 0));

        let again = AppraisalStore::open(root.join("appraisals")).unwrap();
        let read = again.clean().unwrap();
        assert_eq!((read.withheld, read.skipped), (0, 0));
        assert_eq!(read.appraisals.len(), 1);
        let got = &read.appraisals[0];
        assert_eq!(got.id, id);
        assert_eq!(got.session_id, evidence.session_id());
        assert_eq!(got.origin, Origin::Clean);
        assert_eq!(got.taint, clean_taint());
        assert_eq!(got.anchor, Some(GoalRef::Task("t-budget".into())));
        let situation = got.situation.as_ref().expect("read off the run record");
        assert_eq!(situation.surface, Some(SessionKind::Task));
        assert_eq!(situation.workspace, Some(PathBuf::from("/project")));
        // The goal the block was matched toward is on the situation, so a
        // reader keyed on the same situation and goal (I2) has the key.
        assert_eq!(
            situation.goal,
            Some(crate::situation::GoalKey::Named(GoalRef::Task(
                "t-budget".into()
            )))
        );
        assert_eq!(got.claims.len(), 2);
        assert_eq!(got.claims[0].pointer, Pointer::Result("t1".into()));
        assert_eq!(got.claims[1].pointer, Pointer::Turn(3));
        assert_eq!(got.judgments[0].bearing, Bearing::Good);
        assert_eq!(got.judgments[0].because, vec![0, 1]);
        assert_eq!(got.model, "local-model");
        assert!(got.prediction.is_some() && !got.clipped);
        assert_eq!(
            again.for_owner().unwrap().0,
            vec![got.get().clone()],
            "the owner's door sees the same record"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Tainted, and unknown (no checkpoint after the last message): each is
    /// stored — the owner reads it — and neither is ever served clean.
    #[test]
    fn a_tainted_or_unknown_appraisal_is_stored_but_never_served_clean() {
        let root = temp_root("tainted");
        let store = AppraisalStore::open(root.join("appraisals")).unwrap();
        for taint in [tainted(), None] {
            let path = session(&root.join("sessions"), taint);
            let evidence = SessionEvidence::read(&path).unwrap();
            assert_eq!(evidence.origin(), Origin::Untrusted, "{taint:?}");
            assert!(matches!(
                store.record(&evidence, draft(), "m", &known()).unwrap(),
                Recorded::Written { clean: false, .. }
            ));
        }
        let (owner, _) = store.for_owner().unwrap();
        assert_eq!(owner.len(), 2, "both are stored");
        assert_eq!(owner[1].taint, None, "unknown is recorded as unknown");
        let read = AppraisalStore::open(root.join("appraisals"))
            .unwrap()
            .clean()
            .unwrap();
        assert!(read.appraisals.is_empty());
        assert_eq!(read.withheld, 2);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The write door drops every claim that does not dereference, before
    /// anything is written, and says why: a call the run never issued, a
    /// quote not in its referent, the agent's own words (hearsay, not a
    /// referent), a result compaction staled, a pointer kind this build
    /// cannot read, a quote under the floor and one over the ceiling, and
    /// claims past the cap. The judgment keeps only the support that stayed.
    #[test]
    fn a_claim_that_does_not_dereference_is_dropped_before_storage_and_counted() {
        let root = temp_root("grounding");
        let dir = root.join("sessions");
        let path = session(&dir, clean_taint());
        // A second result the run received, later staled by compaction.
        {
            let s = Session {
                meta: Session::read(&path).unwrap().meta,
                path: path.clone(),
            };
            s.append(&Record::Message(Message::assistant(vec![Block::ToolUse {
                id: "t2".into(),
                name: "mail_search".into(),
                input: json!({}),
            }])))
            .unwrap();
            s.append(&Record::Message(Message::tool_results(vec![
                Block::ToolResult {
                    tool_use_id: "t2".into(),
                    content: format!("{SUPERSEDED_MARKER} a later call covered it.]"),
                    is_error: false,
                },
            ])))
            .unwrap();
            s.append(&Record::Taint(clean_taint().unwrap())).unwrap();
        }
        let evidence = SessionEvidence::read(&path).unwrap();
        let mut d = draft();
        d.judgments[0].because = vec![0, 2, 1, 5];
        d.claims = vec![
            claim("Kept", "result:t1", "the budget review moved to Thursday"),
            claim("No such call", "result:t9", "the budget review moved"),
            claim("Owner said", "turn:3", "tell Idris it is Thursday"),
            claim(
                "Misquoted",
                "result:t1",
                "the budget review moved to Friday",
            ),
            claim("Hearsay", "turn:4", "I told Idris the review"),
            claim("Stale", "result:t2", "a later call covered it"),
            claim("Future kind", "draft:d-12", "the budget review moved"),
            claim("Too short", "result:t1", "Thursday"),
            claim("Too long", "result:t1", &"x".repeat(QUOTE_MAX_CHARS + 1)),
        ];
        for _ in 0..MAX_CLAIMS {
            d.claims
                .push(claim("Filler", "result:t1", "budget review moved"));
        }
        let offered = d.claims.len();
        let store = AppraisalStore::open(root.join("appraisals")).unwrap();
        let Recorded::Written { grounding, .. } =
            store.record(&evidence, d, "m", &known()).unwrap()
        else {
            panic!("written");
        };
        // Seven fail grounding; of the fourteen that pass, twelve are kept
        // and the two past the cap are `over_cap` — the failures at the head
        // are counted as failures, not as crowding.
        assert_eq!(grounding.offered, offered);
        assert_eq!(grounding.dropped, offered - MAX_CLAIMS);
        let by = |k: &str| grounding.dropped_by.get(k).copied().unwrap_or(0);
        assert_eq!(
            by("no_such_referent"),
            3,
            "t9, the agent's turn, the stale result"
        );
        assert_eq!(by("quote_not_in_referent"), 1);
        assert_eq!(by("unknown_pointer"), 1);
        assert_eq!(by("quote_too_short"), 1);
        assert_eq!(by("quote_too_long"), 1);
        assert_eq!(by("over_cap"), 2);

        let rows = store.for_owner().unwrap().0;
        let got = &rows[0];
        assert_eq!(
            got.grounding, grounding,
            "the record says how many were dropped"
        );
        let statements: Vec<&str> = got.claims.iter().map(|c| c.statement.as_str()).collect();
        assert_eq!(statements[..2], ["Kept", "Owner said"]);
        assert_eq!(
            got.judgments[0].because,
            vec![0, 1],
            "renumbered; dropped support gone"
        );
        let raw = std::fs::read_to_string(store.ledger()).unwrap();
        for gone in [
            "No such call",
            "Misquoted",
            "Hearsay",
            "Stale",
            "Future kind",
        ] {
            assert!(!raw.contains(gone), "{gone} was stored: {raw}");
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The harness's own voice in a user-role message is not the owner, and
    /// the agent's text is not a referent at all.
    #[test]
    fn only_call_results_and_the_owners_own_words_are_referents() {
        let mut nudged = Message::user(crate::agent::EMPTY_TURN_NUDGE);
        nudged.harness = false;
        let mut harness = Message::user("a delivered note from the harness");
        harness.harness = true;
        let ever = vec![
            Message::user("draft the note to Priya"),
            nudged,
            harness,
            Message::assistant(vec![Block::text("I drafted it.")]),
        ];
        let ids: Vec<String> = packet(&ever, &[]).into_iter().map(|e| e.id).collect();
        assert_eq!(ids, vec!["turn:0".to_string()]);

        // A turn of two owner blocks — a steer beside tool results — is the
        // string the learning locators agree on, byte for byte: a quote is
        // checked by containment against exactly this text.
        let mut steer = Message::tool_results(vec![Block::ToolResult {
            tool_use_id: "t1".into(),
            content: "a.md".into(),
            is_error: false,
        }]);
        steer.content.push(Block::text("only b.md, "));
        steer.content.push(Block::text("and quickly"));
        let got = packet(std::slice::from_ref(&steer), &[]);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].text, crate::agent::owner_text(&steer));
        assert_eq!(got[0].text, "only b.md, and quickly");
    }

    /// A newer build's words, fields this build lacks, and a torn line: each
    /// row loads, each unknown degrades toward "not clean" or "no value",
    /// and the torn line costs only itself.
    #[test]
    fn old_and_unknown_variants_load_leniently_and_fail_closed() {
        let root = temp_root("lenient");
        let store = AppraisalStore::open(&root).unwrap();
        let raw = r#"{"id":"apr-future","at":"2026-09-25T00:00:00Z","session_id":"s1","origin":"clean-verified","taint":{"private":false,"untrusted":false},"anchor":"dream:x","interpretation":"i","judgments":[{"goal":"quest:y","bearing":"ecstatic","because":[0]}],"claims":[{"statement":"s","pointer":"draft:d-9","quote":"q"}],"grounding":{"offered":1,"dropped":0},"mood":"a field from later"}
{"id":"apr-sparse","at":"2026-09-25T00:00:00Z"}
{"id":"apr-lies","at":"2026-09-25T00:00:00Z","origin":"clean","taint":{"private":false,"untrusted":true},"interpretation":"hand edited"}
{"id":"apr-no-taint","at":"2026-09-25T00:00:00Z","origin":"clean","interpretation":"taint unknown"}
{"id":"apr-torn","at":"2026-09-25T00:00:00Z","origin":"cle
"#;
        std::fs::write(store.ledger(), raw).unwrap();
        let (rows, skipped) = store.for_owner().unwrap();
        assert_eq!(skipped, 1, "the torn line is counted");
        assert_eq!(rows.len(), 4, "and costs only itself");
        let future = &rows[0];
        assert_eq!(
            future.origin,
            Origin::Untrusted,
            "an unread origin word is not clean"
        );
        assert_eq!(future.anchor, None, "an unknown goal kind is no goal");
        assert_eq!(future.judgments[0].goal, None);
        assert_eq!(future.judgments[0].bearing, Bearing::Unknown);
        assert_eq!(
            future.claims[0].pointer,
            Pointer::Unread("draft:d-9".into())
        );
        let sparse = &rows[1];
        assert_eq!(
            (sparse.origin, sparse.taint, sparse.interpretation.as_str()),
            (Origin::Untrusted, None, ""),
            "a row with no provenance is unknown, and unknown is untrusted"
        );
        assert_eq!(sparse.grounding, Grounding::default());
        // A pointer this build cannot read round-trips verbatim.
        let back: Claim =
            serde_json::from_str(&serde_json::to_string(&future.claims[0]).unwrap()).unwrap();
        assert_eq!(back.pointer.to_string(), "draft:d-9");
        let read = store.clean().unwrap();
        assert!(
            read.appraisals.is_empty(),
            "no row here is clean on both counts: {:?}",
            read.appraisals
        );
        assert_eq!((read.withheld, read.skipped), (4, 1));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// An empty interpretation keeps nothing; the bounds cut and say so.
    #[test]
    fn an_empty_interpretation_is_refused_and_every_bound_is_flagged() {
        let root = temp_root("bounds");
        // One appraisal per session, so every record below is of a fresh
        // session.
        let fresh =
            || SessionEvidence::read(&session(&root.join("sessions"), clean_taint())).unwrap();
        let evidence = fresh();
        let store = AppraisalStore::open(root.join("appraisals")).unwrap();
        let empty = Draft {
            interpretation: "   ".into(),
            ..draft()
        };
        assert_eq!(
            store.record(&evidence, empty, "m", &known()).unwrap(),
            Recorded::Empty
        );
        assert!(!store.ledger().exists(), "nothing was written");

        let long = Draft {
            interpretation: "é".repeat(INTERPRETATION_MAX_CHARS + 5),
            goal_hypotheses: vec!["h".into(); MAX_HYPOTHESES + 1],
            ..draft()
        };
        store.record(&fresh(), long, "m", &known()).unwrap();
        let got = &store.for_owner().unwrap().0[0];
        assert!(got.clipped);
        assert_eq!(got.interpretation.chars().count(), INTERPRETATION_MAX_CHARS);
        assert_eq!(got.goal_hypotheses.len(), MAX_HYPOTHESES);

        // Each remaining bound, one draft apiece, so a flag set by one
        // cannot hide another that sets none.
        let cases: Vec<(&str, Draft)> = vec![
            (
                "prediction",
                Draft {
                    prediction: Some("p".repeat(PREDICTION_MAX_CHARS + 1)),
                    ..draft()
                },
            ),
            (
                "lesson length",
                Draft {
                    lessons: vec!["l".repeat(LESSON_MAX_CHARS + 1)],
                    ..draft()
                },
            ),
            (
                "lesson count",
                Draft {
                    lessons: vec!["l".into(); MAX_LESSONS + 1],
                    ..draft()
                },
            ),
            (
                "hypothesis length",
                Draft {
                    goal_hypotheses: vec!["h".repeat(HYPOTHESIS_MAX_CHARS + 1)],
                    ..draft()
                },
            ),
            (
                "a repeated support index",
                Draft {
                    judgments: vec![Judgment {
                        goal: Some(GoalRef::Task("t-budget".into())),
                        bearing: Bearing::Good,
                        because: vec![0, 0, 1, 1, 0],
                    }],
                    ..draft()
                },
            ),
        ];
        for (what, d) in cases {
            store.record(&fresh(), d, "m", &known()).unwrap();
            let rows = store.for_owner().unwrap().0;
            let got = rows.last().unwrap();
            assert!(got.clipped, "{what}");
            assert!(got
                .prediction
                .as_deref()
                .is_none_or(|p| p.chars().count() <= PREDICTION_MAX_CHARS));
            assert!(got.lessons.len() <= MAX_LESSONS, "{what}");
            assert!(got
                .lessons
                .iter()
                .chain(&got.goal_hypotheses)
                .all(|t| t.chars().count() <= LESSON_MAX_CHARS.max(HYPOTHESIS_MAX_CHARS)));
            assert!(
                got.judgments.iter().all(|j| {
                    let mut d = j.because.clone();
                    d.dedup();
                    d == j.because && j.because.len() <= MAX_CLAIMS
                }),
                "{what}: support is deduplicated and capped"
            );
        }
        let repeated = store.for_owner().unwrap().0;
        assert_eq!(
            repeated.last().unwrap().judgments[0].because,
            vec![0, 1],
            "a repeated index is one claim, in the order written"
        );
        // A statement over its ceiling is dropped, never cut, and counted.
        let wordy = Draft {
            claims: vec![claim(
                &"s".repeat(STATEMENT_MAX_CHARS + 1),
                "result:t1",
                "the budget review moved to Thursday",
            )],
            ..draft()
        };
        let Recorded::Written { grounding, .. } =
            store.record(&fresh(), wordy, "m", &known()).unwrap()
        else {
            panic!("written");
        };
        assert_eq!(grounding.dropped_by.get("statement_too_long"), Some(&1));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_summary_counts_the_doors_and_the_drops() {
        let root = temp_root("summary");
        let store = AppraisalStore::open(root.join("appraisals")).unwrap();
        for taint in [clean_taint(), tainted()] {
            let path = session(&root.join("sessions"), taint);
            let evidence = SessionEvidence::read(&path).unwrap();
            let mut d = draft();
            d.claims
                .push(claim("Nope", "result:t9", "the budget review moved"));
            store.record(&evidence, d, "m", &known()).unwrap();
        }
        let s = Summary::of(&store.for_owner().unwrap().0);
        assert_eq!((s.records, s.sessions, s.clean, s.not_clean), (2, 2, 1, 1));
        assert_eq!(s.no_session, 0);
        let mut sparse = store.for_owner().unwrap().0;
        sparse[0].session_id = String::new();
        let s = Summary::of(&sparse);
        assert_eq!(
            (s.sessions, s.no_session),
            (1, 1),
            "a row naming no session is not one more session"
        );
        assert_eq!((s.claims_kept, s.claims_dropped), (4, 2));
        assert_eq!(s.dropped_by.get("no_such_referent"), Some(&2));
        assert_eq!(Summary::of(&[]), Summary::default());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn an_unreadable_store_is_a_finding_not_an_empty_one() {
        let root = temp_root("unreadable");
        let store = AppraisalStore::open(&root).unwrap();
        std::fs::create_dir_all(store.ledger()).unwrap();
        assert!(store.for_owner().is_err());
        assert!(store.clean().is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// One appraisal per session: a second record of the same session —
    /// a re-run after the graph push failed, a second nightly — is refused
    /// under the lock and appends nothing. Fails on 2a-1's door, which
    /// appended again.
    #[test]
    fn a_second_appraisal_of_a_session_is_refused_and_nothing_appended() {
        let root = temp_root("once");
        let path = session(&root.join("sessions"), clean_taint());
        let evidence = SessionEvidence::read(&path).unwrap();
        let store = AppraisalStore::open(root.join("appraisals")).unwrap();
        assert_eq!(store.on_record(evidence.session_id()).unwrap(), None);
        let Recorded::Written { id, .. } = store.record(&evidence, draft(), "m", &known()).unwrap()
        else {
            panic!("written");
        };
        assert_eq!(
            store.on_record(evidence.session_id()).unwrap(),
            Some(id.clone())
        );
        // A fresh handle, a fresh read of the transcript: still refused.
        let again = AppraisalStore::open(root.join("appraisals")).unwrap();
        let reread = SessionEvidence::read(&path).unwrap();
        assert_eq!(
            again.record(&reread, draft(), "m", &known()).unwrap(),
            Recorded::AlreadyOnRecord { id }
        );
        let raw = std::fs::read_to_string(store.ledger()).unwrap();
        assert_eq!(raw.lines().count(), 1, "{raw}");
        // Another session still writes.
        let other = SessionEvidence::read(&session(&root.join("sessions"), clean_taint())).unwrap();
        assert!(matches!(
            store.record(&other, draft(), "m", &known()).unwrap(),
            Recorded::Written { .. }
        ));
        // A store that cannot be read cannot say "none on record".
        std::fs::remove_file(store.ledger()).unwrap();
        std::fs::create_dir_all(store.ledger()).unwrap();
        assert!(store.on_record(evidence.session_id()).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A judgment's goal crosses into the record only if a store that mints
    /// goal pointers holds it; one that does not resolve, or a word that
    /// was no pointer at all, leaves the judgment goal-less and is counted.
    #[test]
    fn a_judgments_goal_is_kept_only_when_a_store_holds_it() {
        let root = temp_root("goals");
        let evidence =
            SessionEvidence::read(&session(&root.join("sessions"), clean_taint())).unwrap();
        let store = AppraisalStore::open(root.join("appraisals")).unwrap();
        let mut d = draft();
        d.judgments.push(Judgment {
            goal: Some(GoalRef::Task("t-ghost".into())),
            bearing: Bearing::Bad,
            because: vec![],
        });
        d.judgments.push(Judgment {
            goal: Some(GoalRef::Setpoint("inbox".into())),
            bearing: Bearing::Bad,
            because: vec![],
        });
        d.unreadable_goals = 1;
        d.unreadable_support = 2;
        d.unreadable_notes = 1;
        store.record(&evidence, d, "m", &known()).unwrap();
        let got = &store.for_owner().unwrap().0[0];
        assert_eq!(got.support_unread, 2, "counted on the record");
        assert_eq!(got.notes_unread, 1, "counted on the record");
        assert_eq!(
            got.judgments[0].goal,
            Some(GoalRef::Task("t-budget".into()))
        );
        assert_eq!(got.judgments[1].goal, None, "not on the board");
        assert_eq!(got.judgments[2].goal, None, "a setpoint never resolves");
        assert_eq!(got.goals_unresolved, 3, "two unresolved and one unreadable");
        assert_eq!(Summary::of(std::slice::from_ref(got)).goals_unresolved, 3);
        // Nothing read admits nothing.
        let none = SessionEvidence::read(&session(&root.join("sessions"), clean_taint())).unwrap();
        store
            .record(&none, draft(), "m", &crate::distill::KnownPointers::none())
            .unwrap();
        assert_eq!(store.for_owner().unwrap().0[1].judgments[0].goal, None);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The prediction's structural half (the owner's ruling, 2026-09-25):
    /// R16's six acts, stored beside the prose, loading leniently — a word a
    /// newer build wrote is `unknown`, a non-string does not cost the row,
    /// and a row from before the field has none.
    #[test]
    fn the_expected_act_is_a_closed_set_that_loads_leniently() {
        for a in ExpectedAct::ALL {
            assert_eq!(ExpectedAct::parse(a.wire()), Some(a));
            assert_eq!(crate::appraisal::enum_name(&a), a.wire());
        }
        assert_eq!(ExpectedAct::parse("No act"), Some(ExpectedAct::NoAct));
        assert_eq!(ExpectedAct::parse("unknown"), None, "not a producer's word");
        assert_eq!(ExpectedAct::parse("delighted"), None);

        let root = temp_root("act");
        let store = AppraisalStore::open(root.join("appraisals")).unwrap();
        let evidence =
            SessionEvidence::read(&session(&root.join("sessions"), clean_taint())).unwrap();
        store.record(&evidence, draft(), "m", &known()).unwrap();
        let written = std::fs::read_to_string(store.ledger()).unwrap();
        assert!(
            written.contains(r#""expected_act":"released_unchanged""#),
            "{written}"
        );
        let raw = format!(
            "{}{}\n{}\n{}\n{}\n",
            written,
            r#"{"id":"apr-new","at":"2026-09-25T00:00:00Z","expected_act":"sulked"}"#,
            r#"{"id":"apr-num","at":"2026-09-25T00:00:00Z","expected_act":42}"#,
            r#"{"id":"apr-null","at":"2026-09-25T00:00:00Z","expected_act":null}"#,
            r#"{"id":"apr-old","at":"2026-09-25T00:00:00Z"}"#,
        );
        std::fs::write(store.ledger(), raw).unwrap();
        let (rows, skipped) = store.for_owner().unwrap();
        assert_eq!(skipped, 0, "no row is lost to the field");
        let acts: Vec<Option<ExpectedAct>> = rows.iter().map(|r| r.expected_act).collect();
        assert_eq!(
            acts,
            vec![
                Some(ExpectedAct::ReleasedUnchanged),
                Some(ExpectedAct::Unknown),
                Some(ExpectedAct::Unknown),
                None,
                None
            ]
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A fixture session whose run was matched toward `goal` (2c-1's
    /// `RunConfig::rules_goal`) — the key "same goal" is read off.
    fn session_toward(dir: &Path, goal: Option<crate::situation::GoalKey>) -> SessionEvidence {
        let path = session(dir, clean_taint());
        let s = Session {
            meta: Session::read(&path).unwrap().meta,
            path: path.clone(),
        };
        s.append(&Record::Config(RunConfig {
            tools: vec!["mail_search".into()],
            rules_workspace: Some(PathBuf::from("/project")),
            rules_surface: Some(SessionKind::Task),
            rules_goal: goal,
            ..Default::default()
        }))
        .unwrap();
        s.append(&Record::Taint(clean_taint().unwrap())).unwrap();
        let e = SessionEvidence::read(&path).unwrap();
        assert_eq!(e.origin(), Origin::Clean);
        e
    }

    /// I2 (2c-2): what a run is served is keyed like the appraiser's door,
    /// clean only, and on the tool set the run record will name — the
    /// registry after a front-end withheld a tool, not the one the block was
    /// matched against. A tainted appraisal of the very same situation is
    /// never served; another goal's never is; and a delegated task whose
    /// block saw `kg_task_update` still finds its past runs, which recorded
    /// the registry without it. Fails on a selection keyed on the build's
    /// registry, which served the task nothing.
    #[test]
    fn a_run_is_served_clean_appraisals_of_its_recorded_situation_and_goal() {
        use crate::situation::GoalKey;
        let toward = |g: &str, tools: &[&str]| {
            Situation::of_run(
                &tools.iter().map(|t| t.to_string()).collect::<Vec<_>>(),
                Some(Path::new("/project")),
            )
            .on(Some(SessionKind::Task))
            .toward(Some(GoalKey::Named(g.parse().unwrap())))
        };
        let recorded = toward("task:t-budget", &["mail_search"]);
        let read = clean_read_of(vec![
            test_row("s-old", &recorded, true, "2026-09-20T00:00:00Z"),
            test_row("s-new", &recorded, true, "2026-09-22T00:00:00Z"),
            test_row("s-tainted", &recorded, false, "2026-09-23T00:00:00Z"),
            test_row(
                "s-other-goal",
                &toward("task:t-other", &["mail_search"]),
                true,
                "2026-09-24T00:00:00Z",
            ),
        ]);
        assert_eq!(read.withheld, 1, "the tainted row never becomes a Clean");
        // The block was matched with `kg_task_update` registered; the run
        // record, and so every past appraisal, names the registry without it.
        let built = toward("task:t-budget", &["kg_task_update", "mail_search"]);
        let mut past = PastAppraisals::select(read, &built);
        assert!(
            past.served().is_empty(),
            "keyed on the build's registry: nothing"
        );
        past.for_registry(&["mail_search".to_string()]);
        let got: Vec<&str> = past
            .served()
            .iter()
            .map(|c| c.session_id.as_str())
            .collect();
        assert_eq!(
            got,
            vec!["s-new", "s-old"],
            "newest first, clean, same goal"
        );
        assert_eq!(past.goal(), Some(&GoalRef::Task("t-budget".into())));
        assert!(past.unread_reason().is_none());
        let unread = PastAppraisals::unread("permission denied".into(), &built);
        assert!(unread.served().is_empty());
        assert_eq!(unread.unread_reason(), Some("permission denied"));
    }

    /// The past an appraiser is shown: clean appraisals of the same
    /// situation and goal key — newest first, at most `n`, never the
    /// session's own, never a tainted one (the type cannot hold it). The
    /// goal key is 2c-1's, compared exactly, so nothing widens: another
    /// goal, no goal, and a goal this build cannot name each match nothing
    /// but their own kind, and the unnameable not even that.
    #[test]
    fn past_appraisals_are_clean_only_and_of_the_same_situation_and_goal() {
        use crate::situation::GoalKey;
        let root = temp_root("past");
        let dir = root.join("sessions");
        let store = AppraisalStore::open(root.join("appraisals")).unwrap();
        let mut same = Vec::new();
        for _ in 0..4 {
            let e = SessionEvidence::read(&session(&dir, clean_taint())).unwrap();
            store.record(&e, draft(), "m", &known()).unwrap();
            same.push(e.session_id().to_string());
        }
        let tainted = SessionEvidence::read(&session(&dir, tainted())).unwrap();
        store.record(&tainted, draft(), "m", &known()).unwrap();
        let other_goal =
            session_toward(&dir, Some(GoalKey::Named(GoalRef::Task("t-other".into()))));
        store.record(&other_goal, draft(), "m", &known()).unwrap();
        let no_goal = session_toward(&dir, None);
        store.record(&no_goal, draft(), "m", &known()).unwrap();
        let unread = session_toward(&dir, Some(GoalKey::Unread("quest:y".into())));
        store.record(&unread, draft(), "m", &known()).unwrap();

        let now = SessionEvidence::read(&session(&dir, clean_taint())).unwrap();
        let read = store.clean().unwrap();
        let past = read.same_situation_and_goal(&now, PAST_SHOWN);
        let got: Vec<&str> = past.iter().map(|c| c.session_id.as_str()).collect();
        let mut want: Vec<&str> = same.iter().map(String::as_str).collect();
        want.reverse();
        want.truncate(PAST_SHOWN);
        assert_eq!(got, want, "the three newest of the same situation and goal");
        for never in [&tainted, &other_goal, &no_goal, &unread] {
            assert!(!got.contains(&never.session_id()));
        }
        // A run that presented no goal is shown only the goal-less record —
        // never a goal-scoped one.
        let goalless = read.same_situation_and_goal(&session_toward(&dir, None), 10);
        let ids: Vec<&str> = goalless.iter().map(|c| c.session_id.as_str()).collect();
        assert_eq!(ids, vec![no_goal.session_id()]);
        // A goal this build cannot name matches nothing, itself included.
        let unnamed = session_toward(&dir, Some(GoalKey::Unread("quest:y".into())));
        assert!(read.same_situation_and_goal(&unnamed, 10).is_empty());
        // Never the session's own.
        let first = SessionEvidence::read(&Session::find(&dir, &same[0]).unwrap()).unwrap();
        let theirs = read.same_situation_and_goal(&first, 10);
        assert_eq!(theirs.len(), 3);
        assert!(theirs.iter().all(|c| c.session_id != same[0]));
        let _ = std::fs::remove_dir_all(&root);
    }

    // --- the appraisal's own prediction, scored (row 2b-2) ---

    /// A model-authored draft staged in `session`, then set to `status` at
    /// `resolved_at` — the shape the outbox store keeps.
    fn draft_of(
        root: &Path,
        session: &str,
        status: &str,
        resolved_at: Option<DateTime<Utc>>,
    ) -> crate::outbox::OutboxItem {
        let store =
            crate::outbox::OutboxStore::open(root.join(format!("outbox-{}", uuid::Uuid::new_v4())))
                .unwrap();
        let mut item = store
            .stage(
                "mail_send",
                crate::outbox::OutboxKind::Message,
                json!({"to": "idris.vale@example.org", "body": "The review is Thursday."}),
                Taint::default(),
                crate::outbox::Provenance {
                    anticipation: None,
                    filled_defaults: Vec::new(),
                    session_id: Some(session.to_string()),
                    workspace: None,
                    call_id: None,
                },
            )
            .unwrap();
        item.status = status.to_string();
        item.resolved_at = resolved_at.map(|t| t.to_rfc3339());
        // The owner's own act, as every fixture here means it; the other
        // actors are `an_unchanged_release_is_the_owners_act_only_when_the_owner_released_it`.
        item.resolved_by = (status != "pending").then_some(crate::closure::Actor::Owner);
        item
    }

    fn acts<'a>(drafts: &'a [crate::outbox::OutboxItem]) -> OwnerActs<'a> {
        OwnerActs {
            drafts,
            ..OwnerActs::default()
        }
    }

    /// R37's boundary: "no act" becomes the act that happened only once the
    /// output's store patience has elapsed from the session's end — the
    /// doctor's constant, or the charter line watching the outbox. An act
    /// before the window closes is the act; one after it is not.
    #[test]
    fn no_act_resolves_only_after_the_outputs_patience_from_the_sessions_end() {
        let root = temp_root("window");
        let end: DateTime<Utc> = "2026-09-20T12:00:00Z".parse().unwrap();
        let second = chrono::Duration::seconds(1);
        let pending = [draft_of(&root, "s-1", "pending", None)];
        let hours = |h: i64| chrono::Duration::hours(h);

        // The doctor's constant for the outbox, 48h.
        let at = |now| observe("s-1", None, end, &acts(&pending), now);
        assert_eq!(
            at(end + hours(48) - second),
            ObservedAct::Pending {
                closes_at: end + hours(48)
            },
            "just before the window closes: still waiting"
        );
        assert_eq!(
            at(end + hours(48) + second),
            ObservedAct::NoAct {
                window_closed_at: end + hours(48)
            },
            "just after: no act is the act"
        );

        // The owner's own line on the outbox moves the window.
        let charter = crate::charter::Charter::parse(
            "[[line]]\nid = \"replies\"\ntext = \"Answer the people waiting on me.\"\n\
             [line.sensor]\nkind = \"outbox_age\"\nsetpoint = \"24h\"\n",
        )
        .unwrap();
        let owned = OwnerActs {
            charter: Some(&charter),
            ..acts(&pending)
        };
        assert!(matches!(
            observe("s-1", None, end, &owned, end + hours(24) - second),
            ObservedAct::Pending { .. }
        ));
        assert!(matches!(
            observe("s-1", None, end, &owned, end + hours(24) + second),
            ObservedAct::NoAct { .. }
        ));

        // An act inside the window is the act, whenever it is read.
        let rejected = [draft_of(&root, "s-1", "rejected", Some(end + hours(47)))];
        assert_eq!(
            observe("s-1", None, end, &acts(&rejected), end + hours(100)),
            ObservedAct::Act {
                act: ExpectedAct::Rejected,
                at: end + hours(47)
            }
        );
        // One after it is not: the window closed on no act.
        let late = [draft_of(&root, "s-1", "sent", Some(end + hours(49)))];
        assert_eq!(
            observe("s-1", None, end, &acts(&late), end + hours(100)),
            ObservedAct::NoAct {
                window_closed_at: end + hours(48)
            }
        );
        // Another session's draft is not this session's act; with no draft
        // of its own the output has no store, and the constant applies.
        assert!(matches!(
            observe("s-2", None, end, &acts(&rejected), end + hours(47)),
            ObservedAct::Pending { .. }
        ));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// R16a's ruling D3 carried to releases: an unchanged release inside
    /// the window is the owner's `released_unchanged` only when the owner
    /// released it. A run's own release, or one from before the stamp, is
    /// an act whose author is not known — never scored as the owner's.
    /// Fails on the tree before, which scored all three as the owner's act.
    #[test]
    fn an_unchanged_release_is_the_owners_act_only_when_the_owner_released_it() {
        let root = temp_root("release-actor");
        let end: DateTime<Utc> = "2026-09-20T12:00:00Z".parse().unwrap();
        let at = end + chrono::Duration::hours(2);
        let later = end + chrono::Duration::hours(100);
        let mut owners = draft_of(&root, "s-1", "sent", Some(at));
        owners.resolved_by = Some(crate::closure::Actor::Owner);
        assert_eq!(
            observe("s-1", None, end, &acts(&[owners]), later),
            ObservedAct::Act {
                act: ExpectedAct::ReleasedUnchanged,
                at
            }
        );
        for by in [
            Some(crate::closure::Actor::OwnerApproved),
            Some(crate::closure::Actor::Unknown),
            None,
        ] {
            for (status, edited) in [("sent", false), ("rejected", false), ("sent", true)] {
                let mut d = draft_of(&root, "s-1", status, Some(at));
                d.resolved_by = by;
                if edited {
                    d.args = json!({"to": "idris.vale@example.org", "body": "Friday instead."});
                    d.edited_by = Some(crate::closure::Actor::Owner);
                }
                let seen = observe("s-1", None, end, &acts(&[d]), later);
                assert!(
                    !matches!(seen, ObservedAct::Act { .. } | ObservedAct::NoAct { .. }),
                    "{status} {by:?}: {seen:?}"
                );
            }
        }
        // An owner's release of a run's edit is not the owner's `edited`,
        // and the owner's edit released by the owner is.
        let mut run_edit = draft_of(&root, "s-1", "sent", Some(at));
        run_edit.args = json!({"to": "idris.vale@example.org", "body": "Friday instead."});
        run_edit.edited_by = Some(crate::closure::Actor::OwnerApproved);
        assert!(!matches!(
            observe(
                "s-1",
                None,
                end,
                &acts(std::slice::from_ref(&run_edit)),
                later
            ),
            ObservedAct::Act { .. } | ObservedAct::NoAct { .. }
        ));
        run_edit.edited_by = Some(crate::closure::Actor::Owner);
        assert_eq!(
            observe("s-1", None, end, &acts(&[run_edit]), later),
            ObservedAct::Act {
                act: ExpectedAct::Edited,
                at
            }
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// An owner closure of `task` naming session `session`, at `at`.
    fn closure(task: &str, session: &str, at: DateTime<Utc>) -> crate::closure::Transition {
        crate::closure::Transition {
            at,
            ..serde_json::from_value(json!({
                "id": format!("cl-{task}-{session}"), "task": task, "from": "next",
                "to": "done", "move": "close", "actor": "owner", "surface": "cli",
                "sessions": [session], "at": "2026-09-20T12:00:00Z"
            }))
            .unwrap()
        }
    }

    /// R37 refined by the owner (2026-09-25): a task output's no-act window
    /// runs from the session's end to the task's `due_at` on the board. A
    /// closure by the due date is the act; one after it is not. An undated
    /// task keeps the constant; a date already past at the session's end
    /// falls back to the constant; an unreadable board or an unparseable
    /// date is unknown, never the constant; a caller that read no board
    /// defers to one that does.
    #[test]
    fn a_task_outputs_window_runs_to_its_due_date() {
        let end: DateTime<Utc> = "2026-09-20T12:00:00Z".parse().unwrap();
        let second = chrono::Duration::seconds(1);
        let hours = |h: i64| chrono::Duration::hours(h);
        let task = GoalRef::Task("task-1".into());
        let board = |due: serde_json::Value| json!({"items": [{"id": "task-1", "status": "done", "due_at": due}]});
        let look = |closures: &[crate::closure::Transition],
                    board: BoardRead<'_>,
                    zone: Option<chrono_tz::Tz>,
                    now: DateTime<Utc>| {
            observe(
                "s-3",
                Some(&task),
                end,
                &OwnerActs {
                    closures,
                    board,
                    zone,
                    ..OwnerActs::default()
                },
                now,
            )
        };

        // Due at an instant four days out: the window closes there, not at
        // the 48h constant.
        let due = end + hours(96);
        let dated = board(json!(due.to_rfc3339()));
        assert_eq!(
            look(&[], BoardRead::Read(&dated), None, end + hours(49)),
            ObservedAct::Pending { closes_at: due },
            "past the constant, still inside the due date"
        );
        assert_eq!(
            look(
                &[closure("task-1", "s-3", due - second)],
                BoardRead::Read(&dated),
                None,
                due + hours(1)
            ),
            ObservedAct::Act {
                act: ExpectedAct::Closed,
                at: due - second
            },
            "a closure just before the due date is the act"
        );
        assert_eq!(
            look(
                &[closure("task-1", "s-3", due + second)],
                BoardRead::Read(&dated),
                None,
                due + hours(1)
            ),
            ObservedAct::NoAct {
                window_closed_at: due
            },
            "a closure just after it is not"
        );

        // A due *date* is the end of that day where the owner is.
        let day = board(json!("2026-09-22"));
        let ny: chrono_tz::Tz = "America/New_York".parse().unwrap();
        let end_of_day_ny: DateTime<Utc> = "2026-09-23T04:00:00Z".parse().unwrap();
        assert_eq!(
            look(&[], BoardRead::Read(&day), Some(ny), end + hours(1)),
            ObservedAct::Pending {
                closes_at: end_of_day_ny
            }
        );
        let end_of_day_utc: DateTime<Utc> = "2026-09-23T00:00:00Z".parse().unwrap();
        assert_eq!(
            look(&[], BoardRead::Read(&day), None, end + hours(1)),
            ObservedAct::Pending {
                closes_at: end_of_day_utc
            }
        );

        // An undated task keeps the constant: a closure at 47h is the act,
        // one at 49h is not.
        let undated = board(serde_json::Value::Null);
        assert_eq!(
            look(
                &[closure("task-1", "s-3", end + hours(47))],
                BoardRead::Read(&undated),
                None,
                end + hours(100)
            ),
            ObservedAct::Act {
                act: ExpectedAct::Closed,
                at: end + hours(47)
            }
        );
        assert!(matches!(
            look(
                &[closure("task-1", "s-3", end + hours(49))],
                BoardRead::Read(&undated),
                None,
                end + hours(100)
            ),
            ObservedAct::NoAct { .. }
        ));

        // A due date already past when the session ended: the constant.
        let overdue = board(json!((end - hours(24)).to_rfc3339()));
        assert_eq!(
            look(&[], BoardRead::Read(&overdue), None, end + hours(1)),
            ObservedAct::Pending {
                closes_at: end + hours(NO_STORE_PATIENCE_HOURS)
            }
        );

        // Unknown, never the constant: an unreadable board, a date that will
        // not parse, a board with no row for the task.
        let long_after = end + hours(24 * 30);
        let torn = board(json!("next Tuesday"));
        let elsewhere = json!({"items": [{"id": "task-9"}]});
        for (what, b) in [
            ("an unreadable board", BoardRead::Unreadable),
            ("an unparseable due date", BoardRead::Read(&torn)),
            (
                "a board with no row for the task",
                BoardRead::Read(&elsewhere),
            ),
        ] {
            assert!(
                matches!(look(&[], b, None, long_after), ObservedAct::Unknown { .. }),
                "{what}"
            );
        }
        // A due date whose next midnight never happens (Santiago springs
        // forward at 24:00 on 2026-09-06) walks forward to the first minute
        // that exists, rather than losing the row to unknown.
        let santiago: chrono_tz::Tz = "America/Santiago".parse().unwrap();
        let gap_day = board(json!("2026-09-05"));
        let early_end: DateTime<Utc> = "2026-09-01T12:00:00Z".parse().unwrap();
        let gap = observe(
            "s-3",
            Some(&task),
            early_end,
            &OwnerActs {
                board: BoardRead::Read(&gap_day),
                zone: Some(santiago),
                ..OwnerActs::default()
            },
            early_end + hours(1),
        );
        let first_minute: DateTime<Utc> = "2026-09-06T04:00:00Z".parse().unwrap();
        assert_eq!(
            gap,
            ObservedAct::Pending {
                closes_at: first_minute
            },
            "the day's end is 01:00 local, the first minute that exists"
        );

        // A reader that read no board defers — neither unknown nor windowed.
        assert_eq!(
            look(&[], BoardRead::NotRead, None, long_after),
            ObservedAct::NeedsBoard
        );

        // The task is found through a closure naming the session when the
        // session carries no task anchor.
        let via_closure = observe(
            "s-4",
            None,
            end,
            &OwnerActs {
                closures: &[closure("task-1", "s-4", due - second)],
                board: BoardRead::Read(&dated),
                ..OwnerActs::default()
            },
            due + hours(1),
        );
        assert!(matches!(
            via_closure,
            ObservedAct::Act {
                act: ExpectedAct::Closed,
                ..
            }
        ));
    }

    /// An act store that could not be read, or a patience that could not
    /// be, is unknown — never "no act", however long ago the session ended.
    #[test]
    fn an_unreadable_store_or_patience_is_unknown_never_no_act() {
        let root = temp_root("unknown");
        let end: DateTime<Utc> = "2026-09-01T12:00:00Z".parse().unwrap();
        let long_after = end + chrono::Duration::days(30);
        let pending = [draft_of(&root, "s-1", "pending", None)];
        for (what, a) in [
            (
                "outbox",
                OwnerActs {
                    outbox_unreadable: true,
                    ..acts(&pending)
                },
            ),
            (
                "closures",
                OwnerActs {
                    closures_unreadable: true,
                    ..acts(&pending)
                },
            ),
            (
                "workflows",
                OwnerActs {
                    workflows_unreadable: true,
                    ..acts(&pending)
                },
            ),
            (
                "charter, so the outbox's patience",
                OwnerActs {
                    charter_unreadable: true,
                    ..acts(&pending)
                },
            ),
        ] {
            assert!(
                matches!(
                    observe("s-1", None, end, &a, long_after),
                    ObservedAct::Unknown { .. }
                ),
                "{what}"
            );
        }
        // A closure naming this session, by the owner, whose move a newer
        // build wrote: an act seen and not read — unknown, never no act.
        let future: crate::closure::Transition = serde_json::from_value(json!({
            "id": "cl-9", "task": "task-1", "to": "archived", "move": "archive",
            "actor": "owner", "surface": "cli", "sessions": ["s-1"],
            "at": "2026-09-02T12:00:00Z"
        }))
        .unwrap();
        // The closure names task-1, so the output is that task; the board has
        // it undated, so the window is the constant and the closure is inside.
        let undated = json!({"items": [{"id": "task-1", "status": "done"}]});
        assert!(matches!(
            observe(
                "s-1",
                None,
                end,
                &OwnerActs {
                    closures: std::slice::from_ref(&future),
                    board: BoardRead::Read(&undated),
                    ..OwnerActs::default()
                },
                long_after
            ),
            ObservedAct::Unknown { .. }
        ));
        // The same unreadable closure *after* the window is not the act
        // whichever way it went, so it cannot hold back a readable answer:
        // a draft rejected inside the window is still the act.
        let late_future = crate::closure::Transition {
            at: end + chrono::Duration::days(90),
            ..future.clone()
        };
        let rejected = [draft_of(
            &root,
            "s-1",
            "rejected",
            Some(end + chrono::Duration::hours(1)),
        )];
        assert!(matches!(
            observe(
                "s-1",
                None,
                end,
                &OwnerActs {
                    closures: std::slice::from_ref(&late_future),
                    ..acts(&rejected)
                },
                long_after
            ),
            ObservedAct::Act {
                act: ExpectedAct::Rejected,
                ..
            }
        ));
        // An unread closure after a readable act inside the window cannot be
        // the first act: the readable one stands.
        let mid_future = crate::closure::Transition {
            at: end + chrono::Duration::hours(40),
            ..future.clone()
        };
        let undated_board = json!({"items": [{"id": "task-1", "status": "done"}]});
        assert!(matches!(
            observe(
                "s-1",
                None,
                end,
                &OwnerActs {
                    closures: std::slice::from_ref(&mid_future),
                    board: BoardRead::Read(&undated_board),
                    ..acts(&rejected)
                },
                long_after
            ),
            ObservedAct::Act {
                act: ExpectedAct::Rejected,
                ..
            }
        ));
        // A draft of this session whose author word, or status word, this
        // build cannot read, resolved inside the window with nothing readable
        // before it: unknown, never "no act".
        let mut foreign = draft_of(
            &root,
            "s-1",
            "rejected",
            Some(end + chrono::Duration::hours(2)),
        );
        foreign.author = "a-newer-author".into();
        let mut withdrawn = draft_of(
            &root,
            "s-1",
            "withdrawn",
            Some(end + chrono::Duration::hours(2)),
        );
        withdrawn.author = "model".into();
        for (what, d) in [("author", foreign.clone()), ("status", withdrawn)] {
            assert!(
                matches!(
                    observe(
                        "s-1",
                        None,
                        end,
                        &acts(std::slice::from_ref(&d)),
                        long_after
                    ),
                    ObservedAct::Unknown { .. }
                ),
                "an unreadable {what}"
            );
        }
        // After a readable act it cannot be the first: the readable one stands.
        let both = [rejected[0].clone(), foreign];
        assert!(matches!(
            observe("s-1", None, end, &acts(&both), long_after),
            ObservedAct::Act {
                act: ExpectedAct::Rejected,
                ..
            }
        ));
        // A row naming no session has no output to read.
        assert!(matches!(
            observe("", None, end, &OwnerActs::default(), long_after),
            ObservedAct::Unknown { .. }
        ));
        // A resolved draft with no readable time cannot be placed in the
        // window either.
        let untimed = [draft_of(&root, "s-1", "sent", None)];
        assert!(matches!(
            observe("s-1", None, end, &acts(&untimed), long_after),
            ObservedAct::Unknown { .. }
        ));
        // With no draft there is no store, so an unreadable charter does
        // not stand between the constant and the answer.
        assert!(matches!(
            observe(
                "s-1",
                None,
                end,
                &OwnerActs {
                    charter_unreadable: true,
                    ..OwnerActs::default()
                },
                long_after
            ),
            ObservedAct::NoAct { .. }
        ));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Row 2b-2's acceptance: a pair of sessions scores a hit and a miss on
    /// `expected_act` against the recorded act, the miss is recorded as a
    /// surprise, each score is written once, and coverage has no rate over
    /// nothing. No model decides a score (R27).
    #[test]
    fn a_hit_and_a_surprise_are_scored_once_and_coverage_has_no_rate_over_nothing() {
        let root = temp_root("scores");
        let dir = root.join("sessions");
        let store = AppraisalStore::open(root.join("appraisals")).unwrap();

        // Nothing on record: coverage, no rate.
        let empty = store
            .score_summary(&OwnerActs::default(), Utc::now())
            .unwrap();
        assert_eq!((empty.appraisals, empty.scored), (0, 0));
        assert_eq!(empty.hit_rate, None);

        // Two sessions: one expected to draw no act, one expected to be
        // released unchanged — and the owner rejects its draft.
        let quiet = SessionEvidence::read(&session(&dir, clean_taint())).unwrap();
        let busy = SessionEvidence::read(&session(&dir, tainted())).unwrap();
        store
            .record(
                &quiet,
                Draft {
                    expected_act: Some(ExpectedAct::NoAct),
                    ..draft()
                },
                "m",
                &known(),
            )
            .unwrap();
        store
            .record(
                &busy,
                Draft {
                    expected_act: Some(ExpectedAct::ReleasedUnchanged),
                    ..draft()
                },
                "m",
                &known(),
            )
            .unwrap();
        // A third appraisal names no act: nothing to score.
        let silent = SessionEvidence::read(&session(&dir, clean_taint())).unwrap();
        store
            .record(
                &silent,
                Draft {
                    expected_act: None,
                    ..draft()
                },
                "m",
                &known(),
            )
            .unwrap();
        let rows = store.for_owner().unwrap().0;
        assert!(
            rows.iter().all(|r| r.session_ended_at.is_some()),
            "the session's end is recorded with the appraisal"
        );
        let rejected_at = Utc::now() + chrono::Duration::hours(1);
        let drafts = [draft_of(
            &root,
            busy.session_id(),
            "rejected",
            Some(rejected_at),
        )];
        // Both sessions are anchored to `t-budget`; the board has it with no
        // due date, so the quiet one's window is the constant (R37 refined).
        let tasks = json!({"items": [{"id": "t-budget", "status": "next"}]});
        let owner = OwnerActs {
            board: BoardRead::Read(&tasks),
            ..acts(&drafts)
        };

        // Read-only before any pass: the rejection has already happened, so
        // that one is resolved-but-unwritten, not waiting.
        let before = store
            .score_summary(&owner, Utc::now() + chrono::Duration::hours(2))
            .unwrap();
        assert_eq!(
            (before.scored, before.resolved_unwritten, before.pending),
            (0, 1, 1)
        );

        // Before the quiet session's window closes: one scored, one waiting.
        let early = store
            .score_due(&owner, Utc::now() + chrono::Duration::hours(2))
            .unwrap();
        assert_eq!(
            (early.with_expectation, early.scored, early.pending),
            (2, 1, 1)
        );
        assert_eq!((early.hits, early.surprises), (0, 1));
        assert_eq!(early.hit_rate, Some(0.0));

        // After it: the no-act prediction is a hit.
        let later = Utc::now() + chrono::Duration::hours(72);
        let done = store.score_due(&owner, later).unwrap();
        assert_eq!(
            (done.scored, done.hits, done.surprises, done.pending),
            (2, 1, 1, 0)
        );
        assert_eq!(done.hit_rate, Some(0.5));
        assert_eq!(
            done.clean_surprises, 0,
            "the surprise is on the tainted appraisal"
        );

        let (scores, skipped) = store.scores().unwrap();
        assert_eq!((scores.len(), skipped), (2, 0));
        let miss = scores
            .iter()
            .find(|s| s.session_id == busy.session_id())
            .unwrap();
        assert_eq!(
            (
                miss.expected,
                miss.actual,
                miss.hit,
                miss.surprise,
                miss.clean
            ),
            (
                ExpectedAct::ReleasedUnchanged,
                ExpectedAct::Rejected,
                false,
                true,
                false
            )
        );
        assert!(miss.acted_at.is_some());
        let hit = scores
            .iter()
            .find(|s| s.session_id == quiet.session_id())
            .unwrap();
        assert_eq!(
            (hit.actual, hit.hit, hit.surprise, hit.clean),
            (ExpectedAct::NoAct, true, false, true)
        );
        assert!(hit.window_closed_at.is_some());

        // Scored once: a second pass writes nothing more.
        store.score_due(&owner, later).unwrap();
        assert_eq!(store.scores().unwrap().0.len(), 2);
        let busy_row = rows
            .iter()
            .find(|r| r.session_id == busy.session_id())
            .unwrap();
        assert_eq!(
            store.score(busy_row, &owner, later).unwrap(),
            Scored::AlreadyScored
        );

        // An unreadable act store scores nothing and says unknown.
        let fresh = AppraisalStore::open(root.join("appraisals-2")).unwrap();
        fresh
            .record(
                &quiet,
                Draft {
                    expected_act: Some(ExpectedAct::NoAct),
                    ..draft()
                },
                "m",
                &known(),
            )
            .unwrap();
        let blind = OwnerActs {
            outbox_unreadable: true,
            ..OwnerActs::default()
        };
        let s = fresh.score_due(&blind, later).unwrap();
        assert_eq!((s.scored, s.unknown, s.hit_rate), (0, 1, None));
        assert!(fresh.scores().unwrap().0.is_empty());

        // An appraisal line that cannot be read is counted, never silently
        // out of the denominator.
        let mut ledger = std::fs::read_to_string(fresh.ledger()).unwrap();
        ledger.push_str("{\"id\":\"apr-torn\",\"expected_act\n");
        std::fs::write(fresh.ledger(), ledger).unwrap();
        let s = fresh.score_summary(&blind, later).unwrap();
        assert_eq!(s.appraisals_unreadable, 1);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Ruling 4D: a session the owner marked as an experiment has no
    /// appraisal and no score through any door — the owner's, the clean
    /// one, the scores the replay priority reads — yet it is still "on
    /// record", so it is never appraised a second time. Unmarked, it is
    /// back.
    #[test]
    fn a_marked_sessions_appraisal_and_score_are_withdrawn_from_every_door() {
        use crate::session::{Mark, MarkAction, Marks};
        let root = temp_root("marked");
        let dir = root.join("sessions");
        let store = AppraisalStore::open(root.join("appraisals"))
            .unwrap()
            .with_marks_from(&dir);
        let probe = SessionEvidence::read(&session(&dir, clean_taint())).unwrap();
        let work = SessionEvidence::read(&session(&dir, clean_taint())).unwrap();
        for ev in [&probe, &work] {
            store
                .record(
                    ev,
                    Draft {
                        expected_act: Some(ExpectedAct::NoAct),
                        ..draft()
                    },
                    "m",
                    &known(),
                )
                .unwrap();
        }
        let tasks = json!({"items": [{"id": "t-budget", "status": "next"}]});
        let owner = OwnerActs {
            board: BoardRead::Read(&tasks),
            ..OwnerActs::default()
        };
        let later = Utc::now() + chrono::Duration::hours(72);
        store.score_due(&owner, later).unwrap();
        assert_eq!(store.scores().unwrap().0.len(), 2);

        let mark = |action| Mark {
            session_id: probe.session_id().into(),
            action,
            at: Utc::now(),
            reason: Some("a model probe".into()),
        };
        Marks::append(&dir, &mark(MarkAction::Experiment)).unwrap();
        let only_work = |ids: Vec<&str>| assert_eq!(ids, vec![work.session_id()]);
        only_work(
            store
                .for_owner()
                .unwrap()
                .0
                .iter()
                .map(|r| r.session_id.as_str())
                .collect(),
        );
        only_work(
            store
                .clean()
                .unwrap()
                .appraisals
                .iter()
                .map(|c| c.session_id.as_str())
                .collect(),
        );
        only_work(
            store
                .scores()
                .unwrap()
                .0
                .iter()
                .map(|s| s.session_id.as_str())
                .collect(),
        );
        let summary = store.score_summary(&owner, later).unwrap();
        assert_eq!((summary.appraisals, summary.scored), (1, 1));
        assert!(
            store.on_record(probe.session_id()).unwrap().is_some(),
            "still on record: never appraised twice"
        );
        assert_eq!(
            store.score_due(&owner, later).unwrap().scored,
            1,
            "and never scored twice"
        );
        assert_eq!(store.all_scores().unwrap().0.len(), 2);

        // The counterfactual reflections are a door too.
        std::fs::write(
            store.counterfactuals_ledger(),
            format!(
                "{}\n{}\n",
                json!({"id": "cf-probe", "at": "2026-09-28T00:00:00Z", "session_id": probe.session_id()}),
                json!({"id": "cf-work", "at": "2026-09-28T00:00:00Z", "session_id": work.session_id()})
            ),
        )
        .unwrap();
        only_work(
            store
                .counterfactuals()
                .unwrap()
                .0
                .iter()
                .map(|c| c.session_id.as_str())
                .collect(),
        );
        assert_eq!(store.all_counterfactuals().unwrap().0.len(), 2);

        // A store at an explicit root reads no marks unless told where.
        let unmarked = AppraisalStore::open(root.join("appraisals")).unwrap();
        assert_eq!(unmarked.for_owner().unwrap().0.len(), 2);

        Marks::append(&dir, &mark(MarkAction::Unmark)).unwrap();
        assert_eq!(store.for_owner().unwrap().0.len(), 2);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A backfilled session's earlier appraisals are chosen with the cutoff
    /// applied before the newest are taken: one qualifying older appraisal
    /// behind three newer ones is still shown, where taking the newest three
    /// first and filtering after would show nothing (review of #388).
    #[test]
    fn an_earlier_appraisal_is_found_behind_newer_ones_for_a_backfill() {
        let root = temp_root("ended-by");
        let dir = root.join("sessions");
        let store = AppraisalStore::open(root.join("appraisals")).unwrap();
        let aged = |days: u64| {
            let path = session(&dir, clean_taint());
            std::fs::File::options()
                .write(true)
                .open(&path)
                .unwrap()
                .set_modified(
                    std::time::SystemTime::now() - std::time::Duration::from_secs(days * 24 * 3600),
                )
                .unwrap();
            SessionEvidence::read(&path).unwrap()
        };
        let older = aged(30);
        store.record(&older, draft(), "m", &known()).unwrap();
        for _ in 0..3 {
            let newer = SessionEvidence::read(&session(&dir, clean_taint())).unwrap();
            store.record(&newer, draft(), "m", &known()).unwrap();
        }
        let target = aged(20);
        let read = store.clean().unwrap();
        let shown = read.same_situation_and_goal_ended_by(&target, target.ended_at(), PAST_SHOWN);
        assert_eq!(
            shown
                .iter()
                .map(|c| c.session_id.as_str())
                .collect::<Vec<_>>(),
            vec![older.session_id()]
        );
        // The order it replaces: the newest three, then the cutoff — empty.
        let mut capped_first = read.same_situation_and_goal(&target, PAST_SHOWN);
        capped_first.retain(|c| c.session_ended_at.unwrap_or(c.at) <= target.ended_at().unwrap());
        assert!(capped_first.is_empty());
        // An unknown end shows nothing.
        assert!(read
            .same_situation_and_goal_ended_by(&target, None, PAST_SHOWN)
            .is_empty());

        // The converse: an old session's appraisal written *last* — a
        // backfill — does not rank ahead of recent ones for a new session.
        // Newest is by the session's end, not the write (review of #388).
        let late = aged(40);
        store.record(&late, draft(), "m", &known()).unwrap();
        let fresh = SessionEvidence::read(&session(&dir, clean_taint())).unwrap();
        let read = store.clean().unwrap();
        let recent = read.same_situation_and_goal(&fresh, PAST_SHOWN);
        assert_eq!(recent.len(), PAST_SHOWN);
        assert!(
            recent.iter().all(|c| c.session_id != late.session_id()),
            "a month-old session is not the newest history"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Ruling 3D→D: a backfilled row predicts nothing — the store drops an
    /// expected act whatever the producer passed, since the outcome was
    /// known when it was written — and the readout counts it apart from an
    /// appraisal that left the field out.
    #[test]
    fn a_backfilled_appraisal_predicts_nothing_and_is_counted_apart() {
        let root = temp_root("backfilled");
        let dir = root.join("sessions");
        let store = AppraisalStore::open(root.join("appraisals")).unwrap();
        let late = SessionEvidence::read(&session(&dir, clean_taint())).unwrap();
        store
            .record(
                &late,
                Draft {
                    expected_act: Some(ExpectedAct::NoAct),
                    prediction: Some("The owner will ask again.".into()),
                    backfilled: true,
                    ..draft()
                },
                "m",
                &known(),
            )
            .unwrap();
        let rows = store.for_owner().unwrap().0;
        assert_eq!((rows[0].expected_act, rows[0].backfilled), (None, true));
        assert_eq!(rows[0].prediction, None, "nor the prose half");
        let s = store
            .score_summary(&OwnerActs::default(), Utc::now())
            .unwrap();
        assert_eq!((s.appraisals, s.with_expectation, s.backfilled), (1, 0, 1));

        // A backfill of an output with nothing to act on is also asked for
        // no expected act (ruling 1B): counted once, as backfilled — never
        // as well under not asked.
        let quiet = SessionEvidence::read(&session_on(&dir, clean_taint(), None)).unwrap();
        store
            .record(
                &quiet,
                Draft {
                    backfilled: true,
                    expected_act_withheld: true,
                    ..draft()
                },
                "m",
                &known(),
            )
            .unwrap();
        let s = store
            .score_summary(&OwnerActs::default(), Utc::now())
            .unwrap();
        assert_eq!((s.appraisals, s.backfilled, s.not_asked), (2, 2, 0));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A `no_act` prediction on a run that left the owner nothing to act on
    /// cannot miss, so it is a hit that says nothing: counted as forced and
    /// kept out of the rate, where the task-anchored one — the owner could
    /// have closed the task — stays in. Four such hits read "hit rate 100%"
    /// on the live store before this (2026-09-28).
    #[test]
    fn a_no_act_hit_on_an_output_with_nothing_to_act_on_is_forced_and_out_of_the_rate() {
        let root = temp_root("forced");
        let dir = root.join("sessions");
        let store = AppraisalStore::open(root.join("appraisals")).unwrap();
        let expect_nothing = Draft {
            expected_act: Some(ExpectedAct::NoAct),
            ..draft()
        };
        let chat = SessionEvidence::read(&session_on(&dir, clean_taint(), None)).unwrap();
        store
            .record(&chat, expect_nothing.clone(), "m", &known())
            .unwrap();
        let tasks = json!({"items": [{"id": "t-budget", "status": "next"}]});
        let owner = OwnerActs {
            board: BoardRead::Read(&tasks),
            ..OwnerActs::default()
        };
        let later = Utc::now() + chrono::Duration::hours(72);

        // Only the forced hit on record: scored, and no rate — not 100%.
        let alone = store.score_due(&owner, later).unwrap();
        assert_eq!((alone.scored, alone.hits, alone.forced), (1, 1, 1));
        assert_eq!(
            alone.hit_rate, None,
            "a rate over forced hits alone is no rate"
        );

        // A task-anchored no_act could have missed: it is the rate.
        let task = SessionEvidence::read(&session(&dir, clean_taint())).unwrap();
        store.record(&task, expect_nothing, "m", &known()).unwrap();
        let both = store.score_due(&owner, later).unwrap();
        assert_eq!((both.scored, both.hits, both.forced), (2, 2, 1));
        assert_eq!(both.hit_rate, Some(1.0));

        // What makes an output actionable, and what makes it unknown.
        assert_eq!(
            output_offers_act(chat.session_id(), None, &owner),
            Some(false)
        );
        let drafts = [draft_of(&root, chat.session_id(), "pending", None)];
        assert_eq!(
            output_offers_act(chat.session_id(), None, &acts(&drafts)),
            Some(true),
            "a staged draft is an act to take"
        );
        let blind = OwnerActs {
            outbox_unreadable: true,
            ..owner
        };
        assert_eq!(output_offers_act(chat.session_id(), None, &blind), None);
        // A workflow the session ran and handed on: `session_id` names the
        // later session and the only disposition is the later one's, yet the
        // owner could have closed it inside the first one's run (review of
        // #377).
        let now = Utc::now();
        let mut handed_on = crate::workflow::Workflow::new(
            "flow-grant".into(),
            "Prepare the grant reply".into(),
            root.clone(),
            now,
        );
        handed_on.record("started", chat.session_id(), now);
        handed_on.record("started", "s-later", now);
        handed_on.record("owner_closed", "Owner closed after verification", now);
        handed_on.session_id = Some("s-later".into());
        let flows = [handed_on];
        let with_flow = OwnerActs {
            workflows: &flows,
            ..owner
        };
        assert_eq!(
            output_offers_act(chat.session_id(), None, &with_flow),
            Some(true)
        );

        // One act found decides it whatever else is unread: a task anchor
        // with the outbox blind still could have missed.
        assert_eq!(
            output_offers_act(task.session_id(), task.anchor(), &blind),
            Some(true)
        );
        // An unreadable store cannot call a hit forced, and cannot vouch that
        // it could have missed: unclassified, and out of the rate both ways.
        let unsure = store.score_summary(&blind, later).unwrap();
        assert_eq!(
            (unsure.forced, unsure.forced_unknown, unsure.could_miss()),
            (0, 1, 1)
        );
        assert_eq!(unsure.hit_rate, None, "an unjudged hit withholds the rate");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Ruling 1B at write time: withheld only when the output offers no act
    /// now and the run touched no task — a task tool can tie the session to
    /// a closure that does not exist yet, and a row is written once. A
    /// withheld row is counted as not asked, apart from an omission.
    #[test]
    fn an_expectation_is_withheld_only_when_nothing_could_link_the_output_to_an_act() {
        use crate::message::{Block, Message};
        let root = temp_root("withhold");
        let dir = root.join("sessions");
        let chat = SessionEvidence::read(&session_on(&dir, clean_taint(), None)).unwrap();
        let none = OwnerActs::default();
        assert!(withholds_expectation(chat.session_id(), None, &none, false));
        assert!(
            !withholds_expectation(chat.session_id(), None, &none, true),
            "a task the run touched may be closed later, naming it"
        );
        let blind = OwnerActs {
            closures_unreadable: true,
            ..none
        };
        assert!(
            !withholds_expectation(chat.session_id(), None, &blind, false),
            "unknown asks"
        );

        let call = |name: &str| {
            vec![Message::assistant(vec![Block::ToolUse {
                id: "t1".into(),
                name: name.into(),
                input: json!({}),
            }])]
        };
        assert!(touched_tasks(&call("kg_task_update")));
        assert!(touched_tasks(&call("graph__kg_task_create")));
        assert!(
            !touched_tasks(&call("kg_task_list")),
            "reading the board links nothing"
        );
        assert!(!touched_tasks(&call("mail_search")));

        // A task call a summarising compaction evicted still counts: the
        // evidence reads every message the run ever had (review of #378).
        let compacted = {
            use crate::session::{Record, Session, SessionKind, SessionMeta};
            let session = Session::create(
                &dir,
                SessionMeta {
                    id: Session::new_id(),
                    created_at: Utc::now(),
                    provider: "scripted".into(),
                    model: "scripted".into(),
                    workspace: dir.clone(),
                    title: None,
                    kind: Some(SessionKind::Web),
                },
            )
            .unwrap();
            for m in [
                Message::user("put the review on the board"),
                Message::assistant(vec![Block::ToolUse {
                    id: "t1".into(),
                    name: "kg_task_update".into(),
                    input: json!({"id": "t-budget"}),
                }]),
                Message::tool_results(vec![Block::ToolResult {
                    tool_use_id: "t1".into(),
                    content: "updated".into(),
                    is_error: false,
                }]),
                Message::assistant(vec![Block::text("Done.")]),
            ] {
                session.append(&Record::Message(m)).unwrap();
            }
            session
                .append(&Record::Rewrite {
                    messages: vec![
                        Message::user("[summary] the review is on the board"),
                        Message::assistant(vec![Block::text("Done.")]),
                    ],
                })
                .unwrap();
            session.path
        };
        let (transcript, evidence) = SessionEvidence::read_with_transcript(&compacted).unwrap();
        assert!(
            !touched_tasks(&transcript.convo.messages),
            "compaction evicted it"
        );
        assert!(evidence.touched_tasks(), "but the run did touch the board");
        assert!(!withholds_expectation(
            evidence.session_id(),
            None,
            &none,
            evidence.touched_tasks()
        ));

        // Stored: a withheld row is not asked; an omitted one is neither.
        let store = AppraisalStore::open(root.join("appraisals")).unwrap();
        store
            .record(
                &chat,
                Draft {
                    expected_act: None,
                    expected_act_withheld: true,
                    ..draft()
                },
                "m",
                &known(),
            )
            .unwrap();
        let omitted = SessionEvidence::read(&session_on(&dir, clean_taint(), None)).unwrap();
        store
            .record(
                &omitted,
                Draft {
                    expected_act: None,
                    ..draft()
                },
                "m",
                &known(),
            )
            .unwrap();
        let s = store.score_summary(&none, Utc::now()).unwrap();
        assert_eq!((s.appraisals, s.with_expectation, s.not_asked), (2, 0, 1));
        let rows = store.for_owner().unwrap().0;
        assert!(rows.iter().any(|r| r.expected_act_withheld));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// With a surprise on record beside an unclassified hit, the rate is
    /// withheld, not pushed down: surprises are never classified, so a
    /// ratio that dropped only the unjudged hit would read 0% here where
    /// the truth is 1 of 2 or unknown (found on review of #377).
    #[test]
    fn an_unclassified_hit_beside_a_surprise_withholds_the_rate() {
        let root = temp_root("forced-surprise");
        let dir = root.join("sessions");
        let store = AppraisalStore::open(root.join("appraisals")).unwrap();
        let chat = SessionEvidence::read(&session_on(&dir, clean_taint(), None)).unwrap();
        store
            .record(
                &chat,
                Draft {
                    expected_act: Some(ExpectedAct::NoAct),
                    ..draft()
                },
                "m",
                &known(),
            )
            .unwrap();
        let busy = SessionEvidence::read(&session(&dir, clean_taint())).unwrap();
        store
            .record(
                &busy,
                Draft {
                    expected_act: Some(ExpectedAct::ReleasedUnchanged),
                    ..draft()
                },
                "m",
                &known(),
            )
            .unwrap();
        let rejected_at = Utc::now() + chrono::Duration::hours(1);
        let drafts = [draft_of(
            &root,
            busy.session_id(),
            "rejected",
            Some(rejected_at),
        )];
        let tasks = json!({"items": [{"id": "t-budget", "status": "next"}]});
        let owner = OwnerActs {
            board: BoardRead::Read(&tasks),
            ..acts(&drafts)
        };
        let later = Utc::now() + chrono::Duration::hours(72);
        // Scored while every store read: one forced hit, one surprise.
        let read = store.score_due(&owner, later).unwrap();
        assert_eq!((read.hits, read.forced, read.surprises), (1, 1, 1));
        assert_eq!(read.hit_rate, Some(0.0), "the surprise alone could miss");

        // The outbox then goes unreadable: the chat's hit can no longer be
        // classified, and the rate is withheld rather than left at 0%.
        let blind = OwnerActs {
            outbox_unreadable: true,
            ..owner
        };
        let s = store.score_summary(&blind, later).unwrap();
        assert_eq!((s.forced, s.forced_unknown, s.surprises), (0, 1, 1));
        assert_eq!(s.hit_rate, None);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// "The doctor's constant" (R37) is the doctor's: the named constant a
    /// reader sees and the patience the doctor applies to an outbox with no
    /// charter line cannot disagree.
    #[test]
    fn the_no_store_constant_is_the_doctors() {
        assert_eq!(
            doctors_constant(),
            chrono::Duration::hours(NO_STORE_PATIENCE_HOURS)
        );
    }

    /// The score ledger is a wire format: an act word this build cannot
    /// read loads as `unknown`, and a torn line costs only itself.
    #[test]
    fn the_score_ledger_loads_leniently() {
        let root = temp_root("score-wire");
        let store = AppraisalStore::open(&root).unwrap();
        std::fs::write(
            store.scores_ledger(),
            "{\"id\":\"scr-1\",\"scored_at\":\"2026-09-25T00:00:00Z\",\"appraisal_id\":\"apr-1\",\
             \"expected\":\"sulked\",\"actual\":\"no_act\",\"hit\":false,\"surprise\":true}\n\
             {\"id\":\"scr-torn\",\"scored_at\n",
        )
        .unwrap();
        let (scores, skipped) = store.scores().unwrap();
        assert_eq!((scores.len(), skipped), (1, 1));
        assert_eq!(scores[0].expected, ExpectedAct::Unknown);
        assert_eq!(scores[0].actual, ExpectedAct::NoAct);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_pointer_parses_leniently_and_round_trips() {
        assert_eq!(Pointer::parse(" result:t1 "), Pointer::Result("t1".into()));
        assert_eq!(Pointer::parse("turn:7"), Pointer::Turn(7));
        assert_eq!(Pointer::parse("turn:x"), Pointer::Unread("turn:x".into()));
        assert_eq!(Pointer::parse("result:"), Pointer::Unread("result:".into()));
        assert_eq!(Pointer::parse("t1"), Pointer::Unread("t1".into()));
        for s in ["result:a:b", "turn:0", "closure:c-1"] {
            assert_eq!(Pointer::parse(s).to_string(), s);
        }
    }

    // ─── The losing arm teaches (row 2d-3) ──────────────────────────────

    use crate::comparison::{Arm, Comparison, Kind, Outcome, Pointers, Role, Validator, Verdict};

    /// Appraisal rows written as the store writes them, one per session.
    fn appraised(tag: &str, rows: &[TextAppraisal]) -> (PathBuf, AppraisalStore) {
        let root = temp_root(tag);
        let store = AppraisalStore::open(&root).unwrap();
        let text: String = rows
            .iter()
            .map(|r| serde_json::to_string(r).unwrap() + "\n")
            .collect();
        std::fs::write(store.ledger(), text).unwrap();
        (root, store)
    }

    fn row(session: &str, clean: bool) -> TextAppraisal {
        test_row(
            session,
            &Situation::of_run(&["mail_draft".to_string()], None),
            clean,
            "2026-09-24T00:00:00Z",
        )
    }

    /// A point-wise comparison at message 4, call 1 of `session`, over
    /// `arms`, its verdict derived as the store's writers derive it.
    fn point(session: &str, kind: Kind, validator: Validator, arms: Vec<Arm>) -> Comparison {
        Comparison::new(
            kind,
            None,
            None,
            None,
            arms,
            validator,
            Pointers {
                session_id: session.into(),
                message_index: Some(4),
                call_index: Some(1),
                ..Pointers::default()
            },
            "local-model",
        )
    }

    const RULES: &str = "a1b2c3d4e5f60718";

    /// 2d-1's rejected-draft point as the fixture model left it: today's
    /// rules drafted the rejected mail again, no rules held it.
    fn rejected_draft(session: &str) -> Comparison {
        point(
            session,
            Kind::PointRejectedDraft,
            Validator::RejectedDraft,
            vec![
                Arm::new(Role::Rules, Some(RULES.into()), Outcome::Fail),
                Arm::new(Role::RulesFree, Arm::no_block(), Outcome::Pass),
            ],
        )
    }

    /// The acceptance: a decided comparison's loser appears on the
    /// session's appraisal, pointing at its comparison — read back through
    /// a fresh handle, in words the harness wrote from the typed record.
    /// A decided comparison from a session the owner marked is counted as
    /// withdrawn — never as awaiting an appraisal that will not come — and
    /// is taught once the mark is undone (review of #382).
    #[test]
    fn a_marked_sessions_comparison_is_withdrawn_not_awaiting() {
        use crate::session::{Mark, MarkAction, Marks};
        let (root, store) = appraised("teach-marked", &[row("s-dana", true)]);
        let sessions = root.join("sessions");
        let store = store.with_marks_from(&sessions);
        let cmp = rejected_draft("s-dana");
        let mark = |action| Mark {
            session_id: "s-dana".into(),
            action,
            at: Utc::now(),
            reason: None,
        };
        Marks::append(&sessions, &mark(MarkAction::Experiment)).unwrap();
        let t = store.teach(std::slice::from_ref(&cmp)).unwrap();
        assert_eq!((t.withdrawn, t.awaiting_appraisal, t.written), (1, 0, 0));
        Marks::append(&sessions, &mark(MarkAction::Unmark)).unwrap();
        let t = store.teach(std::slice::from_ref(&cmp)).unwrap();
        assert_eq!((t.withdrawn, t.written), (0, 1));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_decided_loser_appears_on_the_sessions_appraisal_pointing_at_its_comparison() {
        let (root, store) = appraised("teach", &[row("s-dana", true), row("s-idris", true)]);
        let cmp = rejected_draft("s-dana");
        let clean_before = store.clean().unwrap();

        let t = store.teach(std::slice::from_ref(&cmp)).unwrap();
        assert_eq!((t.written, t.written_not_clean, t.already), (1, 0, 0));

        let again = AppraisalStore::open(&root).unwrap();
        let (rows, skipped) = again.counterfactuals().unwrap();
        assert_eq!((rows.len(), skipped), (1, 0));
        let r = &rows[0];
        assert_eq!(r.appraisal_id, "apr-s-dana", "on that session's appraisal");
        assert_eq!(r.session_id, "s-dana");
        assert_eq!(r.comparison, Pointer::Comparison(cmp.id.clone()));
        assert_eq!(r.comparison.to_string(), format!("comparison:{}", cmp.id));
        assert_eq!(
            (r.kind, r.validator, r.message_index, r.call_index),
            (
                Kind::PointRejectedDraft,
                Validator::RejectedDraft,
                Some(4),
                Some(1)
            )
        );
        assert_eq!(r.lost, vec![cmp.arms[0].clone()], "the losing arm");
        assert_eq!(r.won, vec![cmp.arms[1].clone()]);
        // Every word is the harness's, from closed sets and ids.
        assert_eq!(
            r.reflection,
            format!(
                "Counterfactual at a draft the owner rejected (message 4, call 1). Lost: under \
                 today's deployed rules (rules a1b2c3d4e5f6), the arm drafted the text the owner \
                 rejected. Won: under no rules (no rules block), the arm ended without drafting. \
                 Decided by the rejected-draft validator against the owner's recorded verdict; \
                 comparison {}.",
                cmp.id
            )
        );
        assert!(r.is_clean(), "a clean appraisal's reflection is clean");
        // It rests on the comparison: it dereferences into the store it
        // points at, and into nothing else.
        assert_eq!(
            r.dereference(&comparison_referents(std::slice::from_ref(&cmp))),
            Ok(())
        );
        assert_eq!(
            r.dereference(&comparison_referents(&[rejected_draft("s-dana")])),
            Err("no_such_referent".into()),
            "another comparison of the same point is not this one"
        );
        // The appraisal itself is untouched, and the clean door serves
        // exactly what it served before.
        assert_eq!(again.clean().unwrap(), clean_before);
        assert_eq!(again.for_owner().unwrap().0.len(), 2);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// P8's verdict-free repeat point teaches like any structural point,
    /// and its words claim no owner act: the recording, not a person, said
    /// the call fails.
    #[test]
    fn a_decided_repeat_teaches_without_naming_the_owner() {
        let (root, store) = appraised("teach-repeat", &[row("s-dana", true)]);
        let cmp = point(
            "s-dana",
            Kind::PointRepeat,
            Validator::StructuralRepeat,
            vec![
                Arm::new(Role::WithoutIntervention, Some(RULES.into()), Outcome::Fail),
                Arm::new(Role::RulesFree, Arm::no_block(), Outcome::Pass),
            ],
        );
        let t = store.teach(std::slice::from_ref(&cmp)).unwrap();
        assert_eq!(t.written, 1);
        let (rows, _) = AppraisalStore::open(&root)
            .unwrap()
            .counterfactuals()
            .unwrap();
        let reflection = &rows[0].reflection;
        assert!(
            reflection.contains("a failed call the run repeated unchanged")
                && reflection.contains("repeated the call the recording shows failing"),
            "{reflection}"
        );
        assert!(!reflection.contains("owner"), "{reflection}");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// An undecided comparison writes nothing — inconclusive, unposed, or a
    /// verdict this build cannot read — and neither does a tie, a judge's
    /// separation, a hand-edited verdict, or a comparison that is not
    /// point-wise. Each is counted by why.
    #[test]
    fn an_undecided_comparison_writes_nothing() {
        let (root, store) = appraised("undecided", &[row("s-dana", true)]);
        let inconclusive = point(
            "s-dana",
            Kind::PointEditedDraft,
            Validator::ReleasedDraft,
            vec![
                Arm::new(Role::Rules, Some(RULES.into()), Outcome::Fail),
                Arm::new(Role::RulesFree, Arm::no_block(), Outcome::Inconclusive),
            ],
        );
        assert_eq!(inconclusive.verdict, Verdict::Inconclusive);
        let unposed = point("s-dana", Kind::PointSurprise, Validator::Unposed, vec![]);
        let mut unreadable = rejected_draft("s-dana");
        unreadable.verdict = Verdict::Unknown;
        let tied = point(
            "s-dana",
            Kind::PointDenial,
            Validator::StructuralDenial,
            vec![
                Arm::new(Role::Rules, Some(RULES.into()), Outcome::Fail),
                Arm::new(Role::RulesFree, Arm::no_block(), Outcome::Fail),
            ],
        );
        let judged = point(
            "s-dana",
            Kind::PointSteer,
            Validator::Judge,
            rejected_draft("s-dana").arms,
        );
        let mut edited = tied.clone();
        edited.verdict = Verdict::Separated;
        edited.preferred = vec![0];
        let not_pointwise = point(
            "s-dana",
            Kind::Validation,
            Validator::StructuralSteer,
            rejected_draft("s-dana").arms,
        );
        // A decided lesson-source measurement (row 2e-1): shadow, so its
        // losing arm, a learner's lesson, is never written back into an
        // appraisal, where it would feed the next appraiser.
        let lesson_source = point(
            "s-dana",
            Kind::LessonSource,
            Validator::StructuralDenial,
            vec![
                Arm::new(Role::RulesFree, Arm::no_block(), Outcome::Fail),
                Arm::new(Role::ReflectorLesson, Some(RULES.into()), Outcome::Pass),
                Arm::new(Role::AppraisalLesson, Some("other".into()), Outcome::Fail),
            ],
        );
        assert_eq!(lesson_source.verdict, Verdict::Separated);
        let t = store
            .teach(&[
                inconclusive,
                unposed,
                unreadable,
                tied,
                judged,
                edited,
                not_pointwise,
                lesson_source,
            ])
            .unwrap();
        assert_eq!(t.written, 0);
        assert_eq!(
            (
                t.undecided,
                t.tied,
                t.not_structural,
                t.inconsistent,
                t.other_kinds
            ),
            (3, 1, 1, 1, 2)
        );
        assert!(
            !store.counterfactuals_ledger().exists(),
            "nothing was written, not even an empty file"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A tainted session's appraisal stays tainted: its reflection is
    /// written for the owner, carries the appraisal's provenance, and the
    /// clean door withholds exactly what it withheld before.
    #[test]
    fn a_tainted_sessions_reflection_stays_tainted() {
        let (root, store) = appraised("tainted", &[row("s-mara", false)]);
        let before = store.clean().unwrap();
        assert_eq!((before.appraisals.len(), before.withheld), (0, 1));

        let t = store.teach(&[rejected_draft("s-mara")]).unwrap();
        assert_eq!((t.written, t.written_not_clean), (1, 1));
        let (rows, _) = store.counterfactuals().unwrap();
        assert_eq!(rows[0].origin, Origin::Untrusted);
        assert_eq!(
            rows[0].taint,
            Some(Taint {
                private: true,
                untrusted: true
            })
        );
        assert!(!rows[0].is_clean());
        assert_eq!(
            store.clean().unwrap(),
            before,
            "the clean door is unchanged"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A re-run teaches nothing twice — across passes and within one — and
    /// a comparison whose session is not yet appraised waits for it rather
    /// than being lost.
    #[test]
    fn a_rerun_does_not_duplicate_and_a_later_appraisal_is_taught_then() {
        let (root, store) = appraised("rerun", &[row("s-dana", true)]);
        let early = rejected_draft("s-dana");
        let waiting = rejected_draft("s-idris");

        let t = store
            .teach(&[early.clone(), early.clone(), waiting.clone()])
            .unwrap();
        assert_eq!((t.written, t.already, t.awaiting_appraisal), (1, 1, 1));

        let t = store.teach(&[early.clone(), waiting.clone()]).unwrap();
        assert_eq!((t.written, t.already, t.awaiting_appraisal), (0, 1, 1));

        // The appraisal lands later; the next pass teaches it.
        let mut ledger = std::fs::read_to_string(store.ledger()).unwrap();
        ledger.push_str(&(serde_json::to_string(&row("s-idris", true)).unwrap() + "\n"));
        std::fs::write(store.ledger(), ledger).unwrap();
        let t = store.teach(&[early.clone(), waiting.clone()]).unwrap();
        assert_eq!((t.written, t.already, t.awaiting_appraisal), (1, 1, 0));
        let t = store.teach(&[early, waiting]).unwrap();
        assert_eq!((t.written, t.already), (0, 2));

        let (rows, _) = store.counterfactuals().unwrap();
        let sessions: Vec<&str> = rows.iter().map(|r| r.session_id.as_str()).collect();
        assert_eq!(sessions, ["s-dana", "s-idris"]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A reflection that does not dereference is refused and counted: a
    /// verdict line past the quote ceiling is not a span the check will
    /// certify, however many arms a later phase drives.
    #[test]
    fn a_reflection_that_does_not_dereference_is_refused_and_counted() {
        let (root, store) = appraised("refused", &[row("s-dana", true)]);
        let mut arms: Vec<Arm> = (0..8)
            .map(|i| Arm::new(Role::Rules, Some(format!("{i:0>16}")), Outcome::Fail))
            .collect();
        arms.push(Arm::new(Role::RulesFree, Arm::no_block(), Outcome::Pass));
        let wide = point(
            "s-dana",
            Kind::PointRejectedDraft,
            Validator::RejectedDraft,
            arms,
        );
        let t = store.teach(&[wide]).unwrap();
        assert_eq!(t.written, 0);
        assert_eq!(t.refused.get("quote_too_long"), Some(&1));
        assert!(!store.counterfactuals_ledger().exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The side ledger is a wire format: a newer kind, validator, role,
    /// origin or pointer kind degrades rather than failing the row, a
    /// sparse row is unknown and never clean, and a torn line costs itself.
    #[test]
    fn a_counterfactual_and_its_pointer_load_leniently() {
        let root = temp_root("cfr-wire");
        let store = AppraisalStore::open(&root).unwrap();
        std::fs::write(
            store.counterfactuals_ledger(),
            r#"{"id":"cfr-future","at":"2026-09-25T00:00:00Z","appraisal_id":"apr-1","session_id":"s1","comparison":"experiment:x-1","kind":"point-mid-run","validator":"oracle","lost":[{"role":"dreamer","outcome":"fail"}],"origin":"clean-verified","taint":{"private":false,"untrusted":false},"reflection":"r","mood":"later"}
{"id":"cfr-sparse","at":"2026-09-25T00:00:00Z"}
{"id":"cfr-number","at":"2026-09-25T00:00:00Z","comparison":7}
{"id":"cfr-torn","at":"2026-09-25T00:00:00Z","compar
"#,
        )
        .unwrap();
        let (rows, skipped) = store.counterfactuals().unwrap();
        assert_eq!((rows.len(), skipped), (3, 1));
        let future = &rows[0];
        assert_eq!(future.kind, Kind::Unknown);
        assert_eq!(future.validator, Validator::Unknown);
        assert_eq!(future.lost[0].role, Role::Unknown);
        assert_eq!(
            future.origin,
            Origin::Untrusted,
            "an unread origin is not clean"
        );
        assert!(!future.is_clean());
        assert_eq!(future.comparison, Pointer::Unread("experiment:x-1".into()));
        assert_eq!(
            future.dereference(&[]),
            Err("unknown_pointer".into()),
            "a pointer this build cannot read dereferences nothing"
        );
        let back: Counterfactual =
            serde_json::from_str(&serde_json::to_string(future).unwrap()).unwrap();
        assert_eq!(
            back.comparison.to_string(),
            "experiment:x-1",
            "and round-trips"
        );
        let sparse = &rows[1];
        assert_eq!(
            (sparse.origin, sparse.taint, &sparse.comparison),
            (Origin::Untrusted, None, &Pointer::Unread(String::new()))
        );
        assert!(!sparse.is_clean());
        assert_eq!(rows[2].comparison, Pointer::Unread("7".into()));
        // The new pointer kind, on its own.
        assert_eq!(
            Pointer::parse(" comparison:cmp-1 "),
            Pointer::Comparison("cmp-1".into())
        );
        assert_eq!(
            Pointer::parse("comparison:"),
            Pointer::Unread("comparison:".into())
        );
        assert_eq!(
            Pointer::parse("comparison:cmp-1").to_string(),
            "comparison:cmp-1"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// An appraiser that cites a comparison is not citing what the run
    /// received: the claim is dropped before storage and counted by its own
    /// reason, apart from a pointer that names nothing.
    #[test]
    fn an_appraisers_claim_citing_a_comparison_is_dropped_and_counted() {
        let root = temp_root("cite-cmp");
        let path = session(&root.join("sessions"), clean_taint());
        let evidence = SessionEvidence::read(&path).unwrap();
        let store = AppraisalStore::open(root.join("appraisals")).unwrap();
        let mut d = draft();
        d.claims.push(claim(
            "Without the rules the run would not have drafted",
            "comparison:cmp-1",
            "verdict separated: arm 1",
        ));
        let Recorded::Written { grounding, .. } =
            store.record(&evidence, d, "local-model", &known()).unwrap()
        else {
            panic!("written");
        };
        assert_eq!((grounding.offered, grounding.dropped), (3, 1));
        assert_eq!(grounding.dropped_by.get("comparison_pointer"), Some(&1));
        let _ = std::fs::remove_dir_all(&root);
    }
}
