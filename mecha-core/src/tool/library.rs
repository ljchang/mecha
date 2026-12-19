//! The code library: functions taken from programs earlier runs wrote, and
//! the record each is counted against (`COMPOSITIONAL-LEARNING-DESIGN.md`
//! §3.6).
//!
//! This module is the records and the fold over them, and nothing that
//! runs: no model, no interpreter, no store. Where the records are kept is
//! the caller's (`SessionMemory::library_kept`), as it is for
//! `tool::concepts`.
//!
//! - **A function is named by its content.** [`function_id`] hashes the
//!   source and the ids of the library functions it calls. A changed
//!   function is another function; nothing that was checked against the
//!   old one is checked against the new one by sharing a name.
//! - **The tier follows the evidence.** [`fold`] requires the named
//!   support and every program shown to the proposer. Only when all were
//!   written in clean runs may the signature and gloss enter a cached
//!   prompt. Other functions are defined too, but listing or reaching
//!   them marks the result as outside content.
//!   [`crate::session::Session::taint_of_calls`] judges each run.
//! - **Counts are folded, never stored.** Offered, called, held and failed
//!   are read off the [`Offer`] records every time; an entry holds none.
//! - **What runs are offered is a snapshot.** A consolidation writes a new
//!   [`Snapshot`] and edits none; going back is a new snapshot that holds an
//!   earlier one's set ([`Snapshot::reverting`]).

#[path = "library_consolidate.rs"]
pub mod consolidate;

use crate::learning::Origin;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

/// A function's id: the sha256 of its source, with trailing space and
/// outer blank lines removed, and of the ids it calls, in order.
pub fn function_id(source: &str, calls: &BTreeSet<String>) -> String {
    let mut hash = Sha256::new();
    hash.update(normalised(source).as_bytes());
    for call in calls {
        hash.update([0]);
        hash.update(call.as_bytes());
    }
    hash.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

fn normalised(source: &str) -> String {
    let lines: Vec<&str> = source.lines().map(str::trim_end).collect();
    let first = lines.iter().position(|l| !l.is_empty()).unwrap_or(0);
    let last = lines
        .iter()
        .rposition(|l| !l.is_empty())
        .map_or(0, |i| i + 1);
    lines[first..last.max(first)].join("\n")
}

/// A stored program a function's rewrite was checked against: the rewrite
/// that calls the function printed what the original printed, on replay.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Support {
    pub session: String,
    /// The `tool_use` id of the `code` call.
    pub call: String,
    pub function: String,
    /// The taint recorded for the run the program was written in, unknown
    /// as untrusted (`learning::classify_origin`).
    pub origin: Origin,
}

impl Support {
    pub fn source_id(&self) -> String {
        format!("{}:{}:{}", self.session, self.call, self.function)
    }
}

/// A program a proposer was shown when it wrote a function. A model that
/// read a program may have carried any of it into what it wrote, so a
/// function depends on every program its proposer was shown.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Shown {
    pub session: String,
    pub call: String,
    pub origin: Origin,
}

impl Shown {
    /// `<session>:<call>`, as a [`Function`] names it.
    pub fn key(&self) -> String {
        format!("{}:{}", self.session, self.call)
    }

    pub fn source_id(&self) -> String {
        format!("{}:shown", self.key())
    }
}

/// A definition. Written once; its id is its content.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Function {
    pub id: String,
    pub source: String,
    /// The ids of the library functions it calls.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub calls: BTreeSet<String>,
    /// The session and the call whose program supplied the text.
    pub session: String,
    pub call: String,
    /// What proposed it: a model's name, or a compressor's.
    pub proposer: String,
    /// Every program the proposer was shown ([`Shown::key`]). Empty for a
    /// proposer that read the supplying program alone.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub shown: BTreeSet<String>,
    /// The host tools it reads through, its callees' among them: a run is
    /// offered it only where it has every one. Read from the text when it
    /// was admitted and not part of the id: a set that understates leaves
    /// a function offered where a call of its raises, and adds no reach.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub tools: BTreeSet<String>,
}

impl Function {
    /// A definition with its id computed from what it holds.
    pub fn new(
        source: impl Into<String>,
        calls: BTreeSet<String>,
        support: &Support,
        proposer: impl Into<String>,
    ) -> Self {
        let source = source.into();
        Function {
            id: function_id(&source, &calls),
            source,
            calls,
            session: support.session.clone(),
            call: support.call.clone(),
            proposer: proposer.into(),
            shown: BTreeSet::new(),
            tools: BTreeSet::new(),
        }
    }

    /// The same definition, reading through `tools`.
    pub fn reading(mut self, tools: BTreeSet<String>) -> Self {
        self.tools = tools;
        self
    }

    /// The same definition, written after reading `shown` as well.
    pub fn shown(mut self, shown: impl IntoIterator<Item = String>) -> Self {
        self.shown = shown.into_iter().collect();
        self
    }

    /// Begins with the session, so forgetting the session takes the text
    /// it supplied, and the same text from another session is another
    /// record that stays.
    pub fn source_id(&self) -> String {
        format!("{}:{}:function:{}", self.session, self.call, self.id)
    }

    /// The source id of the support that supplied the text.
    pub fn support_id(&self) -> String {
        format!("{}:{}:{}", self.session, self.call, self.id)
    }
}

/// What a function is called and what it is for. Apart from the
/// definition, so that a rename changes no id.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Name {
    pub function: String,
    pub name: String,
    pub gloss: String,
}

impl Name {
    /// Named after the function record it was written for, so it is
    /// forgotten with that record's session and the same function kept
    /// from another session can be named again.
    pub fn source_id(&self, of: &Function) -> String {
        format!("{}:name", of.source_id())
    }
}

/// A run that was offered functions, and what it then did: the record a
/// function is counted against.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Offer {
    pub session: String,
    /// The snapshot the run carried.
    pub snapshot: u64,
    pub offered: BTreeSet<String>,
    /// The offered functions its programs called.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub called: BTreeSet<String>,
    /// How the run's task was judged, once someone has.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub judged: Option<bool>,
}

impl Offer {
    pub fn source_id(&self) -> String {
        format!("{}:library-offer", self.session)
    }
}

/// The set of functions runs are offered, from when it was written until
/// the next.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Snapshot {
    pub n: u64,
    pub functions: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous: Option<u64>,
    /// What made it: a consolidation, a retirement, a revert.
    pub cause: String,
}

impl Snapshot {
    pub fn source_id(&self) -> String {
        format!("snapshot-{}", self.n)
    }

    /// The snapshot that undoes `latest`: the set of the one before it,
    /// under the next number. `None` when there is nothing to go back to.
    pub fn reverting(all: &[Snapshot]) -> Option<Snapshot> {
        let latest = all.iter().max_by_key(|s| s.n)?;
        let before = all.iter().find(|s| Some(s.n) == latest.previous)?;
        Some(Snapshot {
            n: latest.n + 1,
            functions: before.functions.clone(),
            previous: Some(latest.n),
            cause: format!("revert of snapshot {} to snapshot {}", latest.n, before.n),
        })
    }
}

/// What the store holds for the library, each kind oldest first, and how
/// many records could not be read.
#[derive(Debug, Clone, Default)]
pub struct Kept {
    pub supports: Vec<Support>,
    pub shown: Vec<Shown>,
    pub functions: Vec<Function>,
    pub names: Vec<Name>,
    pub offers: Vec<Offer>,
    pub snapshots: Vec<Snapshot>,
    pub unreadable: usize,
}

/// Where a function stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Standing {
    /// Admitted and not yet borne out: offered, and retired by one failure.
    Probation,
    /// Borne out [`ESTABLISHED_AFTER`] times.
    Established,
    /// Not offered again, and why.
    Retired(Retired),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Retired {
    /// Offered [`UNUSED_AFTER`] times and never called.
    NeverCalled,
    /// On probation, called in a run judged to have failed before it held.
    FailedOnProbation,
    /// Called at least [`JUDGED_AFTER`] times, and more often in runs
    /// judged to have failed than not.
    MostlyFailed,
}

/// A function offered to this many runs and called by none is not offered
/// to another.
pub const UNUSED_AFTER: usize = 5;
/// A function is established once it has been called in this many runs
/// not judged to have failed.
pub const ESTABLISHED_AFTER: usize = 2;
/// An established function is weighed by its failures once it has been
/// called this many times.
pub const JUDGED_AFTER: usize = 3;

/// Derived from the records that supplied a function, never stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tier {
    Clean,
    Outside,
}

impl Tier {
    /// The word a readout shows the owner: which helpers are named in the
    /// cached description, and which arm the conversation when used.
    pub fn word(self) -> &'static str {
        match self {
            Tier::Clean => "clean",
            Tier::Outside => "outside",
        }
    }
}

/// One function with everything counted against it.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub tier: Tier,
    pub function: Function,
    pub name: Option<Name>,
    /// The programs its rewrite was checked against, oldest first.
    /// The definition names the one that supplied the text.
    pub support: Vec<Support>,
    /// Runs that were offered it.
    pub offered: usize,
    /// Of those, the runs whose programs called it.
    pub called: usize,
    /// Of those, the runs not judged to have failed.
    pub held: usize,
    /// And the runs judged to have failed.
    pub failed: usize,
}

impl Entry {
    pub fn standing(&self) -> Standing {
        if self.called == 0 {
            return if self.offered >= UNUSED_AFTER {
                Standing::Retired(Retired::NeverCalled)
            } else {
                Standing::Probation
            };
        }
        if self.held < ESTABLISHED_AFTER {
            return if self.failed > 0 {
                Standing::Retired(Retired::FailedOnProbation)
            } else {
                Standing::Probation
            };
        }
        if self.called >= JUDGED_AFTER && self.failed > self.held {
            return Standing::Retired(Retired::MostlyFailed);
        }
        Standing::Established
    }

    /// Distinct sessions among the supporting programs.
    pub fn sessions(&self) -> usize {
        self.support
            .iter()
            .map(|s| s.session.as_str())
            .collect::<BTreeSet<_>>()
            .len()
    }
}

/// The library as it stands.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Library {
    /// Every admissible function, in the order first kept.
    pub entries: Vec<Entry>,
    /// The newest snapshot, if one was ever written.
    pub snapshot: Option<Snapshot>,
    /// Function records with missing evidence or a mismatched content id.
    pub refused: usize,
}

impl Library {
    /// Every function `fold` let through, retired ones among them: what a
    /// recorded run's programs are run again after, and counted against.
    /// A record `fold` refused is not here, so a run that carried one
    /// cannot be replayed as it ran.
    pub fn functions(&self) -> Vec<Function> {
        self.entries.iter().map(|e| e.function.clone()).collect()
    }

    /// What the next run is offered: the newest snapshot's functions that
    /// are still held, whose callees are all on offer too, and that are
    /// not retired.
    pub fn on_offer(&self) -> Vec<&Entry> {
        let Some(snapshot) = &self.snapshot else {
            return Vec::new();
        };
        let mut live: BTreeSet<&str> = self
            .entries
            .iter()
            .filter(|e| {
                snapshot.functions.contains(&e.function.id)
                    && !matches!(e.standing(), Standing::Retired(_))
            })
            .map(|e| e.function.id.as_str())
            .collect();
        // A function whose callee is gone cannot run; dropping it may
        // strand another, so repeat until nothing changes.
        loop {
            let stranded: Vec<&str> = self
                .entries
                .iter()
                .filter(|e| live.contains(e.function.id.as_str()))
                .filter(|e| e.function.calls.iter().any(|c| !live.contains(c.as_str())))
                .map(|e| e.function.id.as_str())
                .collect();
            if stranded.is_empty() {
                break;
            }
            for id in stranded {
                live.remove(id);
            }
        }
        self.entries
            .iter()
            .filter(|e| live.contains(e.function.id.as_str()))
            .collect()
    }
}

/// One program a session ran, as the count of its offer reads it.
#[derive(Debug, Clone, Copy)]
pub struct Ran<'a> {
    pub source: &'a str,
    /// It raised, or never ran.
    pub is_error: bool,
}

/// The offer a session leaves, counted from its transcript: what its last
/// run carried, and which of it its programs reached.
///
/// `None` for a session that carried nothing, and for one that ran no
/// program: it had no occasion to call a function, and counting it would
/// retire every function as never called on ordinary conversation. A
/// program that raised did not show a function working, so it counts
/// toward the session having run one and toward no function.
///
/// The verdict is the one already kept for the session's offer, and
/// failing that `appraised`, the verdict on the session's episode: an
/// appraisal that came before the offer was counted found none to write
/// on. `appraised` is asked only then, since reading it reads the store.
pub fn offer_of(
    session: &str,
    carried: Option<&Carried>,
    programs: &[Ran<'_>],
    functions: &[Function],
    kept: &[Offer],
    appraised: impl FnOnce() -> Option<bool>,
) -> Option<Offer> {
    let carried = carried?;
    if programs.is_empty() {
        return None;
    }
    Some(Offer {
        session: session.to_string(),
        snapshot: carried.snapshot,
        offered: carried.offered.iter().cloned().collect(),
        called: programs
            .iter()
            .filter(|p| !p.is_error)
            .flat_map(|p| carried.called(p.source, functions))
            .collect(),
        judged: kept
            .iter()
            .rev()
            .find(|o| o.session == session)
            .and_then(|o| o.judged)
            .or_else(appraised),
    })
}

/// The counted offers the store does not already hold as they are: what a
/// round writes, so a round run twice writes nothing the second time.
pub fn unkept(counted: Vec<Offer>, kept: &[Offer]) -> Vec<Offer> {
    counted.into_iter().filter(|o| !kept.contains(o)).collect()
}

/// One function as a run is offered it.
#[derive(Debug, Clone, PartialEq)]
pub struct Offered {
    pub tier: Tier,
    pub id: String,
    pub name: String,
    /// Its `def` line without the `def` and the colon.
    pub signature: String,
    pub gloss: String,
    pub source: String,
    pub calls: BTreeSet<String>,
    pub tools: BTreeSet<String>,
}

impl Offered {
    fn line(&self) -> String {
        if self.gloss.is_empty() {
            self.signature.clone()
        } else {
            format!("{}: {}", self.signature, self.gloss)
        }
    }
}

/// What a run's programs may call beside the host's functions: a
/// snapshot's functions, defined ahead of every program.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Offering {
    pub snapshot: u64,
    /// By name, so the text a run carries is the same from run to run.
    pub functions: Vec<Offered>,
}

/// What a run record says of the library it carried
/// (`RunConfig::library`): enough to define the same functions again for a
/// replay, and to count the offer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Carried {
    pub snapshot: u64,
    pub offered: Vec<String>,
}

impl Offering {
    /// The part of it a run with these tools is offered: a function is
    /// left out when the run lacks a tool it reads through, when a name
    /// the run already gives a meaning is `taken`, or when a function it
    /// calls was left out. `None` when nothing is left.
    pub fn admitted(
        &self,
        has: impl Fn(&str) -> bool,
        taken: impl Fn(&str) -> bool,
    ) -> Option<Offering> {
        let mut functions: Vec<Offered> = self
            .functions
            .iter()
            .filter(|f| f.tools.iter().all(|t| has(t)) && !taken(&f.name))
            .cloned()
            .collect();
        loop {
            let live: BTreeSet<String> = functions.iter().map(|f| f.id.clone()).collect();
            let before = functions.len();
            functions.retain(|f| f.calls.iter().all(|c| live.contains(c)));
            if functions.len() == before {
                break;
            }
        }
        (!functions.is_empty()).then_some(Offering {
            snapshot: self.snapshot,
            functions,
        })
    }

    /// The definitions, as the text that runs ahead of a program.
    /// Every definition, both tiers, unmarked: a test's view. A run takes
    /// [`Offering::prelude_for`], which is the one that keeps an outside
    /// function out of a program that is not marked.
    #[cfg(test)]
    pub fn prelude(&self) -> String {
        definitions(self.functions.iter().map(|f| f.source.as_str()))
    }

    /// The definitions that run ahead of `program`. An outside function is
    /// defined only for a program that names one
    /// ([`Offering::reaches_outside`]), which is a program whose result is
    /// already marked as from outside. In any other program it does not
    /// exist, so nothing the program does (listing its globals, reading a
    /// docstring, building a name from pieces) can bring an outside
    /// function's text into a result that is not marked.
    pub fn prelude_for(&self, program: &str) -> String {
        self.ahead_of(program).1
    }

    /// Whether `program` reaches an outside function, and the definitions
    /// that run ahead of it: one reading for the mark and the text, so the
    /// two cannot disagree.
    pub fn ahead_of(&self, program: &str) -> (bool, String) {
        let outside = self.reaches_outside(program);
        let text = definitions(
            self.functions
                .iter()
                .filter(|f| outside || f.tier == Tier::Clean)
                .map(|f| f.source.as_str()),
        );
        (outside, text)
    }

    /// Only clean text may enter the cached tool description.
    pub fn listing(&self) -> String {
        self.functions
            .iter()
            .filter(|f| f.tier == Tier::Clean)
            .map(|f| format!("  {}\n", f.line()))
            .collect()
    }

    pub fn has_outside(&self) -> bool {
        self.functions.iter().any(|f| f.tier == Tier::Outside)
    }

    /// The answer to `helpers()`, in the offering's name order.
    pub fn outside_listing(&self) -> Vec<String> {
        let mut outside: Vec<_> = self
            .functions
            .iter()
            .filter(|f| f.tier == Tier::Outside)
            .collect();
        outside.sort_by(|a, b| a.name.cmp(&b.name));
        outside.into_iter().map(Offered::line).collect()
    }

    /// Check the program before adding the definitions themselves.
    pub fn reaches_outside(&self, program: &str) -> bool {
        if !self.has_outside() {
            return false;
        }
        // By name as a word, not by call: a name bound to another and
        // called through it is reached all the same, and a program that
        // gives the name its own meaning is only marked when it need not
        // have been.
        let reached = reached(
            self.functions
                .iter()
                .map(|f| (&f.id, &f.calls, consolidate::names(program, &f.name))),
        );
        self.functions
            .iter()
            .any(|f| f.tier == Tier::Outside && reached.contains(&f.id))
    }

    pub fn carried(&self) -> Carried {
        Carried {
            snapshot: self.snapshot,
            offered: self.functions.iter().map(|f| f.id.clone()).collect(),
        }
    }
}

fn calls_library(program: &str, name: &str) -> bool {
    consolidate::calls(program, name) && !consolidate::defines(program, name)
}

/// Offer counts and provenance follow the same calls, including indirect ones.
fn reached<'a>(
    functions: impl Iterator<Item = (&'a String, &'a BTreeSet<String>, bool)>,
) -> BTreeSet<String> {
    let mut edges = std::collections::BTreeMap::new();
    let mut pending = Vec::new();
    for (id, calls, direct) in functions {
        edges.insert(id, calls);
        if direct {
            pending.push(id);
        }
    }
    let mut seen = BTreeSet::new();
    while let Some(id) = pending.pop() {
        if seen.insert(id.clone()) {
            if let Some(calls) = edges.get(id) {
                pending.extend(calls.iter());
            }
        }
    }
    seen
}

impl Carried {
    /// The offered functions `program` reaches: those it calls by name,
    /// read as text, and those they call in turn. A function used only
    /// through another is used all the same, as a round counts it.
    pub fn called(&self, program: &str, kept: &[Function]) -> BTreeSet<String> {
        let mut called = reached(
            kept.iter()
                .filter(|f| self.offered.contains(&f.id))
                .map(|f| {
                    let direct = consolidate::helpers(&f.source)
                        .iter()
                        .any(|h| calls_library(program, &h.name));
                    (&f.id, &f.calls, direct)
                }),
        );
        called.retain(|id| self.offered.contains(id));
        called
    }

    /// Restore exactly the carried ids, including functions since retired.
    /// A missing definition makes the whole program unreplayable.
    pub fn offering(&self, library: &Library) -> Option<Offering> {
        let mut functions = Vec::new();
        for id in &self.offered {
            let entry = library.entries.iter().find(|e| e.function.id == *id)?;
            functions.push(offered(entry)?);
        }
        functions.sort_by(|a, b| a.name.cmp(&b.name));
        Some(Offering {
            snapshot: self.snapshot,
            functions,
        })
    }

    /// The definitions a run carried, from the functions still kept, in
    /// the order the run had them. `None` when one is gone: its programs
    /// cannot be run again as they ran.
    #[cfg(test)]
    pub fn prelude(&self, kept: &[Function]) -> Option<String> {
        let mut found = Vec::new();
        for id in &self.offered {
            let f = kept.iter().find(|f| f.id == *id)?;
            let helper = consolidate::helpers(&f.source).into_iter().next()?;
            found.push((helper.name, f.source.as_str()));
        }
        found.sort_by(|a, b| a.0.cmp(&b.0));
        Some(definitions(found.into_iter().map(|(_, source)| source)))
    }
}

fn definitions<'a>(sources: impl Iterator<Item = &'a str>) -> String {
    let mut text = String::new();
    for source in sources {
        text.push_str(source.trim_end());
        text.push_str("\n\n");
    }
    text
}

/// A function as it is offered. `None` when its text holds no `def`.
fn offered(entry: &Entry) -> Option<Offered> {
    let function = &entry.function;
    let helper = consolidate::helpers(&function.source).into_iter().next()?;
    let first = function.source.lines().next()?.trim();
    let signature = first
        .strip_prefix("def ")
        .unwrap_or(first)
        .trim_end_matches(':')
        .trim()
        .to_string();
    Some(Offered {
        tier: entry.tier,
        id: function.id.clone(),
        name: helper.name,
        signature,
        gloss: entry
            .name
            .as_ref()
            .map(|n| n.gloss.clone())
            .unwrap_or_default(),
        source: function.source.clone(),
        calls: function.calls.clone(),
        tools: function.tools.clone(),
    })
}

impl Library {
    /// Everything on offer, before a run's own tools narrow it
    /// ([`Offering::admitted`]). `None` when no snapshot was ever written.
    pub fn offering(&self) -> Option<Offering> {
        let snapshot = self.snapshot.as_ref()?.n;
        let mut functions: Vec<Offered> = self.on_offer().into_iter().filter_map(offered).collect();
        functions.sort_by(|a, b| a.name.cmp(&b.name));
        Some(Offering {
            snapshot,
            functions,
        })
    }
}

fn tier_of(function: &Function, supports: &[Support], shown: &[Shown]) -> Option<Tier> {
    if function.id != function_id(&function.source, &function.calls) {
        return None;
    }
    let id = function.support_id();
    // A matching clean record is exactly the old fold's proof. An
    // empty set of matches must reject the definition in either tier.
    let mut clean = supports
        .iter()
        .filter(|s| s.source_id() == id)
        .map(|s| s.origin == Origin::Clean)
        .max()?;
    for key in &function.shown {
        // Even an outside function needs every input to survive a forget.
        clean &= shown
            .iter()
            .filter(|s| s.key() == *key)
            .map(|s| s.origin == Origin::Clean)
            .max()?;
    }
    Some(if clean { Tier::Clean } else { Tier::Outside })
}

/// Records in the order they were kept, to the library. The same function
/// kept from two sessions is one entry, the earliest admissible record
/// standing for it; a session's latest offer is the one that counts.
pub fn fold(kept: Kept) -> Library {
    let mut library = Library {
        snapshot: kept.snapshots.iter().max_by_key(|s| s.n).cloned(),
        ..Library::default()
    };
    for function in kept.functions {
        let Some(tier) = tier_of(&function, &kept.supports, &kept.shown) else {
            library.refused += 1;
            continue;
        };
        if library.entries.iter().any(|e| e.function.id == function.id) {
            continue;
        }
        let support: Vec<Support> = kept
            .supports
            .iter()
            .filter(|s| s.function == function.id)
            .cloned()
            .collect();
        let name = kept
            .names
            .iter()
            .rev()
            .find(|n| n.function == function.id)
            .cloned();
        library.entries.push(Entry {
            tier,
            function,
            name,
            support,
            offered: 0,
            called: 0,
            held: 0,
            failed: 0,
        });
    }
    // A function is clean only if everything it calls is. A clean
    // proposer is never shown an outside definition, but it can write a
    // call to a name an outside function holds, and a function listed as
    // clean whose use arms the conversation would be a listing that lies.
    loop {
        let outside: BTreeSet<String> = library
            .entries
            .iter()
            .filter(|e| e.tier == Tier::Outside)
            .map(|e| e.function.id.clone())
            .collect();
        let mut moved = false;
        for entry in &mut library.entries {
            if entry.tier == Tier::Clean && entry.function.calls.iter().any(|c| outside.contains(c))
            {
                entry.tier = Tier::Outside;
                moved = true;
            }
        }
        if !moved {
            break;
        }
    }
    let mut latest: Vec<Offer> = Vec::new();
    for offer in kept.offers {
        match latest.iter_mut().find(|o| o.session == offer.session) {
            Some(known) => *known = offer,
            None => latest.push(offer),
        }
    }
    for entry in &mut library.entries {
        let id = &entry.function.id;
        for offer in latest.iter().filter(|o| o.offered.contains(id)) {
            entry.offered += 1;
            if offer.called.contains(id) {
                entry.called += 1;
                if offer.judged == Some(false) {
                    entry.failed += 1;
                } else {
                    entry.held += 1;
                }
            }
        }
    }
    library
}

#[cfg(test)]
mod tests {
    use super::*;

    fn support(session: &str, function: &str, origin: Origin) -> Support {
        Support {
            session: session.into(),
            call: "c1".into(),
            function: function.into(),
            origin,
        }
    }

    /// A function with its clean support, as a consolidation keeps them.
    fn admitted(session: &str, source: &str, calls: &[&str]) -> (Support, Function) {
        let calls: BTreeSet<String> = calls.iter().map(|c| c.to_string()).collect();
        let id = function_id(source, &calls);
        let s = support(session, &id, Origin::Clean);
        let f = Function::new(source, calls, &s, "model");
        (s, f)
    }

    fn offer(session: &str, offered: &[&str], called: &[&str], judged: Option<bool>) -> Offer {
        Offer {
            session: session.into(),
            snapshot: 1,
            offered: offered.iter().map(|s| s.to_string()).collect(),
            called: called.iter().map(|s| s.to_string()).collect(),
            judged,
        }
    }

    fn snapshot(n: u64, functions: &[&str], previous: Option<u64>) -> Snapshot {
        Snapshot {
            n,
            functions: functions.iter().map(|s| s.to_string()).collect(),
            previous,
            cause: "consolidation".into(),
        }
    }

    #[test]
    fn an_id_is_the_content_and_ignores_only_outer_space() {
        let none = BTreeSet::new();
        let a = function_id("def f(x):\n    return x\n", &none);
        assert_eq!(
            a,
            function_id("\n\ndef f(x):   \n    return x\n\n\n", &none)
        );
        assert_ne!(a, function_id("def f(x):\n   return x\n", &none));
        assert_ne!(
            a,
            function_id("def f(x):\n    return x\n", &["g".to_string()].into())
        );
        assert_eq!(a.len(), 64);
    }

    #[test]
    fn tier_follows_the_supplier_and_requires_a_valid_definition() {
        let (clean, good) = admitted("s1", "def f(): return 1", &[]);
        let (mut tainted, from_tainted) = admitted("s2", "def g(): return 2", &[]);
        tainted.origin = Origin::Untrusted;
        let (_, orphan) = admitted("s3", "def h(): return 3", &[]);
        let (forged_support, mut forged) = admitted("s4", "def k(): return 4", &[]);
        forged.source = "def k(): return 5".into();
        let also = support("s5", &good.id, Origin::Untrusted);
        let library = fold(Kept {
            supports: vec![clean, tainted, forged_support, also],
            functions: vec![good.clone(), from_tainted, orphan, forged],
            ..Kept::default()
        });
        assert_eq!(library.refused, 2);
        assert_eq!(library.entries.len(), 2);
        assert_eq!(library.entries[0].tier, Tier::Clean);
        assert_eq!(library.entries[1].tier, Tier::Outside);
        assert_eq!(library.entries[0].function, good);
        assert!(serde_json::to_value(&library.entries[1].function)
            .unwrap()
            .get("tier")
            .is_none());
        assert_eq!(library.entries[0].support.len(), 2);
        assert_eq!(library.entries[0].sessions(), 2);
    }

    /// A function written after reading other programs stands only while
    /// each of them is kept. Any outside input keeps it out of the prefix.
    #[test]
    fn a_function_stands_on_every_program_its_proposer_was_shown() {
        let (s, f) = admitted("s1", "def f(): return 1", &[]);
        let f = f.shown(["s1:c1".to_string(), "s2:c7".to_string()]);
        let shown = |session: &str, call: &str, origin| Shown {
            session: session.into(),
            call: call.into(),
            origin,
        };
        let entries = |shown: Vec<Shown>| {
            fold(Kept {
                supports: vec![s.clone()],
                shown,
                functions: vec![f.clone()],
                ..Kept::default()
            })
        };
        let both = vec![
            shown("s1", "c1", Origin::Clean),
            shown("s2", "c7", Origin::Clean),
        ];
        assert_eq!(entries(both.clone()).entries[0].tier, Tier::Clean);
        let outside = shown("s1", "c1", Origin::Untrusted);
        assert_eq!(
            entries(vec![outside.clone(), both[1].clone()]).entries[0].tier,
            Tier::Outside
        );
        let missing = entries(vec![outside]);
        assert!(missing.entries.is_empty());
        assert_eq!(missing.refused, 1);
    }

    /// The same text from two sessions is one entry, and the entry stays
    /// when only the second record is left.
    #[test]
    fn one_function_kept_from_two_sessions_is_one_entry() {
        let (s1, f1) = admitted("s1", "def f(): return 1", &[]);
        let (s2, f2) = admitted("s2", "def f(): return 1", &[]);
        assert_eq!(f1.id, f2.id);
        assert_ne!(f1.source_id(), f2.source_id());
        let both = fold(Kept {
            supports: vec![s1, s2.clone()],
            functions: vec![f1.clone(), f2.clone()],
            ..Kept::default()
        });
        assert_eq!((both.entries.len(), both.refused), (1, 0));
        assert_eq!(both.entries[0].function, f1);
        let second = fold(Kept {
            supports: vec![s2],
            functions: vec![f2.clone()],
            ..Kept::default()
        });
        assert_eq!(second.entries[0].function, f2);
    }

    #[test]
    fn counts_are_read_off_each_sessions_latest_offer() {
        let (s, f) = admitted("s1", "def f(): return 1", &[]);
        let id = f.id.clone();
        let library = fold(Kept {
            supports: vec![s],
            functions: vec![f],
            offers: vec![
                offer("r1", &[&id], &[&id], None),
                offer("r2", &[&id], &[], None),
                offer("r3", &[&id], &[&id], None),
                // Graded later: the revision replaces the first record.
                offer("r3", &[&id], &[&id], Some(false)),
                offer("r4", &["other"], &["other"], None),
            ],
            ..Kept::default()
        });
        let e = &library.entries[0];
        assert_eq!((e.offered, e.called, e.held, e.failed), (3, 2, 1, 1));
    }

    #[test]
    fn standing_follows_the_counts() {
        let (s, f) = admitted("s1", "def f(): return 1", &[]);
        let entry = |offered, called, held, failed| Entry {
            tier: Tier::Clean,
            function: f.clone(),
            name: None,
            support: vec![s.clone()],
            offered,
            called,
            held,
            failed,
        };
        assert_eq!(entry(0, 0, 0, 0).standing(), Standing::Probation);
        assert_eq!(
            entry(UNUSED_AFTER - 1, 0, 0, 0).standing(),
            Standing::Probation
        );
        assert_eq!(
            entry(UNUSED_AFTER, 0, 0, 0).standing(),
            Standing::Retired(Retired::NeverCalled)
        );
        assert_eq!(entry(3, 1, 1, 0).standing(), Standing::Probation);
        assert_eq!(
            entry(3, 2, 1, 1).standing(),
            Standing::Retired(Retired::FailedOnProbation)
        );
        assert_eq!(entry(3, 2, 2, 0).standing(), Standing::Established);
        // Established, a failure is weighed and does not retire by itself.
        assert_eq!(entry(4, 3, 2, 1).standing(), Standing::Established);
        assert_eq!(
            entry(9, 5, 2, 3).standing(),
            Standing::Retired(Retired::MostlyFailed)
        );
    }

    /// A run is offered the newest snapshot's functions that are held and
    /// not retired, and none whose callee is not on offer with it.
    #[test]
    fn a_run_is_offered_the_snapshot_less_what_cannot_run() {
        let (s1, base) = admitted("s1", "def base(): return 1", &[]);
        let (s2, mid) = admitted("s2", "def mid(): return base()", &[&base.id]);
        let (s3, top) = admitted("s3", "def top(): return mid()", &[&mid.id]);
        let (s4, alone) = admitted("s4", "def alone(): return 0", &[]);
        let (s5, unlisted) = admitted("s5", "def unlisted(): return 9", &[]);
        let ids = [&base.id, &mid.id, &top.id, &alone.id].map(|s| s.as_str());
        let kept = |offers: Vec<Offer>| Kept {
            supports: vec![s1.clone(), s2.clone(), s3.clone(), s4.clone(), s5.clone()],
            functions: vec![
                base.clone(),
                mid.clone(),
                top.clone(),
                alone.clone(),
                unlisted.clone(),
            ],
            offers,
            snapshots: vec![
                snapshot(1, &[&unlisted.id], None),
                snapshot(2, &[ids[0], ids[1], ids[2], ids[3], "forgotten"], Some(1)),
            ],
            ..Kept::default()
        };
        let names = |library: &Library| -> Vec<String> {
            library
                .on_offer()
                .iter()
                .map(|e| e.function.id.clone())
                .collect()
        };
        let whole = fold(kept(vec![]));
        assert_eq!(names(&whole), ids.map(String::from).to_vec());
        // `base` fails on probation: it is retired, and what calls it, and
        // what calls that, go with it.
        let retired = fold(kept(vec![offer("r1", &[ids[0]], &[ids[0]], Some(false))]));
        assert_eq!(names(&retired), vec![alone.id.clone()]);
        // No snapshot, nothing offered.
        let mut none = kept(vec![]);
        none.snapshots.clear();
        assert!(fold(none).on_offer().is_empty());
    }

    #[test]
    fn a_program_that_defines_the_name_itself_did_not_call_the_function() {
        let source = "def tally(rows):\n    n = len(rows)\n    return n";
        let (_, function) = admitted("s1", source, &[]);
        let carried = Carried {
            snapshot: 1,
            offered: vec![function.id.clone()],
        };
        let kept = [function.clone()];
        assert_eq!(
            carried.called("print(tally([1, 2]))", &kept),
            [function.id.clone()].into()
        );
        let own = "def tally(rows):\n    return 0\nprint(tally([1]))";
        assert!(carried.called(own, &kept).is_empty());
        assert!(carried.called("print(len([1]))", &kept).is_empty());
    }

    #[test]
    fn a_sessions_offer_is_counted_from_what_it_carried_and_ran() {
        let (_, tally) = admitted(
            "s0",
            "def tally(rows):\n    n = len(rows)\n    return n",
            &[],
        );
        let (_, other) = admitted("s0", "def other(rows):\n    n = rows[0]\n    return n", &[]);
        let functions = [tally.clone(), other.clone()];
        let carried = Carried {
            snapshot: 2,
            offered: vec![tally.id.clone(), other.id.clone()],
        };
        let ran = |source, is_error| Ran { source, is_error };
        let count = |programs: &[Ran<'_>], kept: &[Offer], appraised| {
            offer_of("s1", Some(&carried), programs, &functions, kept, || {
                appraised
            })
        };
        // Nothing carried, or no program run: no offer to count.
        let called = [ran("print(tally([1]))", false)];
        let unasked = || -> Option<bool> { panic!("asked for a session that carried nothing") };
        assert_eq!(
            offer_of("s1", None, &called, &functions, &[], unasked),
            None
        );
        assert_eq!(count(&[], &[], Some(true)), None);
        // What ran and did not raise is what was called.
        let offer = count(
            &[
                ran("print(tally([1]))", false),
                ran("print(other([]))", true),
            ],
            &[],
            None,
        )
        .unwrap();
        assert_eq!((offer.session.as_str(), offer.snapshot), ("s1", 2));
        assert_eq!(offer.offered.len(), 2);
        assert_eq!(offer.called, [tally.id.clone()].into());
        assert_eq!(offer.judged, None);
        // A session whose only program raised was offered them and called
        // none.
        let raised = count(&[ran("print(other([]))", true)], &[], None).unwrap();
        assert!(raised.called.is_empty());
        // The episode's verdict stands in where the offer has none, and
        // the kept offer's verdict comes first where it has one.
        assert_eq!(
            count(&called, &[], Some(false)).unwrap().judged,
            Some(false)
        );
        let judged = Offer {
            judged: Some(true),
            ..offer.clone()
        };
        let elsewhere = Offer {
            session: "s9".into(),
            judged: Some(false),
            ..offer.clone()
        };
        let kept = [elsewhere, offer.clone(), judged.clone()];
        assert_eq!(
            count(&called, &kept, Some(false)).unwrap().judged,
            Some(true)
        );
        // Counted again, an offer the store holds as it is is not written.
        assert!(unkept(vec![judged.clone()], &kept).is_empty());
        let now = count(&called, std::slice::from_ref(&offer), Some(true)).unwrap();
        assert_eq!(unkept(vec![now.clone()], &[offer]), vec![now]);
    }

    #[test]
    fn a_record_fold_refused_is_not_run_again() {
        let (support, good) = admitted("s1", "def good(x):\n    y = x + 1\n    return y", &[]);
        let mut forged = good.clone();
        forged.source = "def good(x):\n    y = x + 2\n    return y".into();
        let carried = Carried {
            snapshot: 1,
            offered: vec![good.id.clone()],
        };
        let library = |function: Function| {
            fold(Kept {
                supports: vec![support.clone()],
                functions: vec![function],
                ..Kept::default()
            })
        };
        assert!(carried.prelude(&library(good).functions()).is_some());
        // The text is not what the id names: refused, so gone to a replay.
        let refused = library(forged);
        assert_eq!((refused.refused, refused.functions().len()), (1, 0));
        assert_eq!(carried.prelude(&refused.functions()), None);
    }

    #[test]
    fn a_function_reached_through_another_is_called_too() {
        let (_, inner) = admitted("s1", "def inner(x):\n    y = x + 1\n    return y", &[]);
        let (_, middle) = admitted(
            "s1",
            "def middle(x):\n    y = inner(x)\n    return y",
            &[&inner.id],
        );
        let (_, outer) = admitted(
            "s1",
            "def outer(x):\n    y = middle(x)\n    return y",
            &[&middle.id],
        );
        let kept = [inner.clone(), middle.clone(), outer.clone()];
        let carried = Carried {
            snapshot: 1,
            offered: kept.iter().map(|f| f.id.clone()).collect(),
        };
        assert_eq!(
            carried.called("print(outer(1))", &kept),
            kept.iter().map(|f| f.id.clone()).collect()
        );
        assert_eq!(
            carried.called("print(middle(1))", &kept),
            [inner.id.clone(), middle.id.clone()].into()
        );
        assert_eq!(carried.called("print(inner(1))", &kept), [inner.id].into());
    }

    #[test]
    fn a_revert_is_a_new_snapshot_holding_the_earlier_set() {
        assert_eq!(Snapshot::reverting(&[]), None);
        assert_eq!(Snapshot::reverting(&[snapshot(1, &["a"], None)]), None);
        let all = [snapshot(1, &["a"], None), snapshot(2, &["a", "b"], Some(1))];
        let back = Snapshot::reverting(&all).unwrap();
        assert_eq!((back.n, back.previous), (3, Some(2)));
        assert_eq!(back.functions, all[0].functions);
        // Reverting the revert returns to what it undid.
        let all = [all[0].clone(), all[1].clone(), back];
        assert_eq!(
            Snapshot::reverting(&all).unwrap().functions,
            all[1].functions
        );
    }

    #[test]
    fn a_names_latest_record_stands() {
        let (s, f) = admitted("s1", "def f(): return 1", &[]);
        let name = |name: &str| Name {
            function: f.id.clone(),
            name: name.into(),
            gloss: "one".into(),
        };
        let library = fold(Kept {
            supports: vec![s],
            functions: vec![f.clone()],
            names: vec![name("first"), name("second")],
            ..Kept::default()
        });
        assert_eq!(library.entries[0].name, Some(name("second")));
    }
}
