//! One round of consolidation: a model proposes functions from programs
//! earlier runs wrote, and replay decides which stand
//! (`COMPOSITIONAL-LEARNING-DESIGN.md` §3.2).
//!
//! The round is three steps and holds no store, no provider and no
//! interpreter; [`Model`] and [`Check`] are the two things it asks of its
//! caller.
//!
//! 1. **Propose.** The clean pass reads only clean programs and clean
//!    definitions. The outside pass samples all origins and must see at
//!    least one outside program. Both passes share names. [`refuse`]
//!    checks each helper before anything runs.
//! 2. **Rewrite.** The model rewrites each stored program to call the
//!    helpers. A rewrite stands only when [`Check::reproduces`] says the
//!    program, run again from its record with the helpers defined, printed
//!    what it printed before. In the prototype five of forty-nine rewrites
//!    changed the answer, so this is the gate and nothing here is trusted
//!    without it.
//! 3. **Admit.** Clean proposals need a clean supplier. Outside proposals
//!    need support in [`OUTSIDE_SESSIONS`] distinct sessions. Sessions
//!    stand in for independent sources because source grouping is not
//!    implemented. Each function depends on all the programs its own
//!    proposer saw ([`Function::shown`]).
//!
//! What this reads of Python it reads as text, by line and by word: there
//! is no parser here. A helper the reader gets wrong does not run as the
//! model meant, its rewrites do not reproduce, and it is not admitted; a
//! call the reader sees inside a string costs a count and admits nothing.
//!
//! **A helper may read, through the tools a program reads through**
//! (ruled 2026-12-08, §8). A program's reach is read effects only, so a
//! helper that calls one of those tools reaches nothing its caller could
//! not, and replay answers its calls from the record as it answers the
//! program's. What it reads through is kept on the function
//! ([`Function::tools`]) so that a run without the tool is not offered it.
//! A helper that names any other tool, or asks a model (`llm_query`,
//! `llm_map`: replay cannot answer those), is refused.

use super::{function_id, Function, Library, Name, Shown, Snapshot, Support, Tier};
use crate::learning::Origin;
use anyhow::Result;
use async_trait::async_trait;
use regex::Regex;
use std::collections::{BTreeMap, BTreeSet};

pub const PROPOSE_SYSTEM: &str = "You refactor Python. You are shown programs an assistant wrote at different times to answer questions from files and other tool results. Write helper functions that several of them could call instead of repeating the same logic. Each helper is a plain top-level `def` that takes values and returns a value. It must not print or ask a model (llm_query, llm_map). It may read the way the programs do, by calling the same tool functions with keyword arguments or open(path); beyond those it calls only Python builtins, standard-library functions and other helpers. Put an import inside the function that needs it. Give each a one-line docstring. Write at most 8, and only helpers at least two of the programs would use. Reply with one ```python block holding only the helpers.";

pub const REWRITE_SYSTEM: &str = "You refactor Python. You are given helper functions and one program. Rewrite the program to call the helpers wherever they fit, without changing anything it prints. The helpers are already defined when the program runs: do not copy, redefine or import them. If no helper fits, reply with the program unchanged. Reply with one ```python block holding the complete program.";

/// A stored program, as far as a round needs it. What it read and printed
/// stays with the caller's [`Check`].
#[derive(Debug, Clone, PartialEq)]
pub struct Program {
    pub session: String,
    pub call: String,
    /// The taint recorded for the run it was written in, unknown as
    /// untrusted.
    pub origin: Origin,
    pub source: String,
}

impl Program {
    fn key(&self) -> String {
        format!("{}:{}", self.session, self.call)
    }
}

/// The model that proposes and rewrites: one question, one answer, no
/// tools and no history (a `QuarantinedPass` in the caller).
#[async_trait]
pub trait Model: Send + Sync {
    fn name(&self) -> &str;
    async fn ask(&self, system: &str, user: &str) -> Result<String>;
}

/// The replay check.
#[async_trait]
pub trait Check: Send + Sync {
    /// Whether `source`, run in place of `program` and answered from
    /// `program`'s own record, prints what `program` printed and uses the
    /// record as `program` did.
    async fn reproduces(&self, program: &Program, source: &str) -> bool;

    /// Whether `definitions` can stand ahead of a program at all: with
    /// them defined first and nothing else changed, `program` still
    /// reproduces. Text that does not parse fails here, once, and not in
    /// every rewrite of the round.
    async fn starts(&self, program: &Program, definitions: &str) -> bool {
        self.reproduces(program, &format!("{definitions}\n\n{}", program.source))
            .await
    }
}

/// How much one round does.
#[derive(Debug, Clone)]
pub struct Limits {
    /// Programs the proposer is shown.
    pub shown: usize,
    /// Programs the model is asked to rewrite.
    pub rewrites: usize,
    /// A helper is admitted on rewrites that stood for this many programs,
    pub programs: usize,
    /// in this many sessions.
    pub sessions: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            shown: 14,
            rewrites: 60,
            programs: 2,
            sessions: 2,
        }
    }
}

/// Distinct sessions required for a helper proposed from outside content.
pub const OUTSIDE_SESSIONS: usize = 3;

/// A helper's body must hold this many lines of code, its `def` line and
/// docstring aside: a one-line idiom is not worth a name the model must
/// then remember.
pub const BODY_FLOOR: usize = 2;

/// One helper read out of a reply.
#[derive(Debug, Clone, PartialEq)]
pub struct Helper {
    pub name: String,
    pub source: String,
}

/// Why a helper was not tried.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refused {
    /// Fewer than [`BODY_FLOOR`] lines of code.
    Small,
    /// It names something a helper may not: a way to print, to ask a
    /// model or to run text, or a tool no program may call.
    Reaches(String),
    /// A function on offer already has the name, or the reply defined it
    /// twice.
    NameTaken,
    /// It and another helper call each other.
    Circular,
    /// A program that reproduces alone does not with this defined ahead of
    /// it: the text is not a function that can be defined.
    DoesNotStart,
}

/// The last fenced block of a reply.
pub fn fenced(reply: &str) -> Option<&str> {
    let end = reply.rfind("```")?;
    let start = reply[..end].rfind("```")?;
    let block = &reply[start + 3..end];
    // The fence's own line: a language tag or nothing.
    Some(block.split_once('\n').map_or("", |(_, rest)| rest))
}

/// The top-level `def`s of `block`, each with its body: the lines after it
/// up to the next line that begins in the first column. Anything else at
/// the top level (an import, a constant, a decorator) is left out, and a
/// helper that needed it will not reproduce.
pub fn helpers(block: &str) -> Vec<Helper> {
    let def = Regex::new(r"^def ([A-Za-z_][A-Za-z0-9_]*)\s*\(").expect("a fixed pattern");
    let mut found: Vec<Helper> = Vec::new();
    let mut open = false;
    for line in block.lines() {
        let top = line.chars().next().is_some_and(|c| !c.is_whitespace());
        if top {
            open = false;
            if let Some(name) = def.captures(line) {
                found.push(Helper {
                    name: name[1].to_string(),
                    source: String::new(),
                });
                open = true;
            }
        }
        if open {
            let helper = found.last_mut().expect("opened by a def");
            helper.source.push_str(line.trim_end());
            helper.source.push('\n');
        }
    }
    for helper in &mut found {
        helper.source = helper.source.trim_end().to_string();
    }
    found
}

/// The lines of a helper's body that are code, and its docstring's first
/// line.
fn body(source: &str) -> (usize, String) {
    let mut lines = source.lines().skip_while(|l| !l.trim_end().ends_with(':'));
    lines.next();
    let mut code = 0;
    let mut gloss = String::new();
    let mut in_doc: Option<&str> = None;
    let mut first = true;
    for line in lines {
        let text = line.trim();
        if let Some(quote) = in_doc {
            if text.contains(quote) {
                in_doc = None;
            }
            continue;
        }
        if text.is_empty() || text.starts_with('#') {
            continue;
        }
        if first {
            first = false;
            if let Some(quote) = ["\"\"\"", "'''", "\"", "'"]
                .into_iter()
                .find(|q| text.starts_with(q))
            {
                let rest = &text[quote.len()..];
                gloss = rest.split(quote).next().unwrap_or("").trim().to_string();
                if !rest.contains(quote) {
                    in_doc = Some(quote);
                }
                continue;
            }
        }
        code += 1;
    }
    (code, gloss)
}

fn word(name: &str) -> Regex {
    Regex::new(&format!(r"\b{}\b", regex::escape(name))).expect("an escaped name")
}

/// Whether `text` holds `name` as a word at all: a call, or the name
/// handed on to be called some other way.
pub fn names(text: &str, name: &str) -> bool {
    word(name).is_match(text)
}

/// Whether `text` calls `name`.
pub fn calls(text: &str, name: &str) -> bool {
    Regex::new(&format!(r"\b{}\s*\(", regex::escape(name)))
        .expect("an escaped name")
        .is_match(text)
}

/// Whether `text` gives `name` a meaning of its own: a `def`, an import or
/// an assignment.
pub fn defines(text: &str, name: &str) -> bool {
    let name = regex::escape(name);
    Regex::new(&format!(
        r"(?m)^\s*(def\s+{name}\b|{name}\s*=[^=]|import\s+{name}\b|from\s+\S+\s+import\s+.*\b{name}\b|.*\bas\s+{name}\b)"
    ))
    .expect("an escaped name")
    .is_match(text)
}

/// What a helper may not name: the ways a program prints, asks a model or
/// runs text.
const REACHES: [&str; 10] = [
    "print",
    "input",
    "exec",
    "eval",
    "compile",
    "globals",
    // A function that listed the outside functions would arm the
    // conversation from a program that names none of them, and a clean
    // one would be named in the description while doing it.
    "helpers",
    "llm_query",
    "llm_map",
    "__import__",
];

/// The tools a round knows of.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Host {
    /// Every tool a session offered its model.
    pub offered: BTreeSet<String>,
    /// Those a program may call: read effects only.
    pub reads: BTreeSet<String>,
}

/// The tools of `host.reads` that `source` reads through, by name or by the
/// file idioms the host answers with them (`open`, `os` and `pathlib`). A
/// name read as a word, so a variable called after a tool counts: that
/// narrows where the function is offered and widens nothing.
pub fn reads(source: &str, host: &Host) -> BTreeSet<String> {
    let mut tools: BTreeSet<String> = host
        .reads
        .iter()
        .filter(|name| word(name).is_match(source))
        .cloned()
        .collect();
    let files = Regex::new(r"\b(open\s*\(|read_text\b)").expect("a fixed pattern");
    let walks = Regex::new(r"\b(os\.|pathlib\b|Path\s*\(|glob\b|rglob\b|iterdir\b)")
        .expect("a fixed pattern");
    if files.is_match(source) {
        tools.insert("fs_read".to_string());
    }
    if walks.is_match(source) {
        tools.insert("fs_list".to_string());
    }
    tools
}

/// Why `helper` is not tried, if it is not. `taken` is the names already
/// on offer. A tool no program may call is refused by name, and so is a
/// file idiom where no session had the tool that answers it.
pub fn refuse(helper: &Helper, host: &Host, taken: &BTreeSet<String>) -> Option<Refused> {
    // A name every program already gives a meaning could never be offered.
    if taken.contains(&helper.name) || crate::tool::code::reserved(&helper.name) {
        return Some(Refused::NameTaken);
    }
    let closed = host.offered.difference(&host.reads).map(String::as_str);
    for name in REACHES.iter().copied().chain(closed) {
        if word(name).is_match(&helper.source) {
            return Some(Refused::Reaches(name.to_string()));
        }
    }
    if let Some(tool) = reads(&helper.source, host).difference(&host.reads).next() {
        return Some(Refused::Reaches(tool.clone()));
    }
    for keyword in ["global", "nonlocal"] {
        if word(keyword).is_match(&helper.source) {
            return Some(Refused::Reaches(keyword.to_string()));
        }
    }
    (body(&helper.source).0 < BODY_FLOOR).then_some(Refused::Small)
}

/// Counts for a proposal pass that ran.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize)]
pub struct Counts {
    pub proposed: usize,
    pub tried: usize,
    pub admitted: usize,
}

/// What a round did, for whoever reads it afterwards.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Report {
    /// Programs in the corpus the round was given, whether or not a pass
    /// ran: with both passes skipped this is the one number that says
    /// nothing happened, as against nothing being admitted.
    pub available: usize,
    /// A skipped pass has no counts.
    pub clean: Option<Counts>,
    pub outside: Option<Counts>,
    /// Programs shown across the two prompts, counting each appearance.
    pub shown: usize,
    /// Helpers read out of the reply; those not tried, with why; and those
    /// tried, as written.
    pub proposed: usize,
    pub refused: Vec<(String, Refused)>,
    pub tried: Vec<Helper>,
    /// Rewrites asked for; of those, the ones that called a function and
    /// reproduced, and the ones that called one and did not.
    pub rewrites: usize,
    pub stood: usize,
    pub changed: usize,
    /// Rewrites not checked, by why: the reply held no program, the
    /// program called no function, or it gave a function's name another
    /// meaning.
    pub no_program: usize,
    pub no_call: usize,
    pub redefined: usize,
    /// Helpers tried and not admitted: too few programs or sessions, or
    /// no clean supplier for a clean proposal, or a missing callee.
    pub unsupported: Vec<String>,
    /// The names admitted.
    pub admitted: Vec<String>,
}

/// What a round leaves to be kept, in the order to keep it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Round {
    pub shown: Vec<Shown>,
    pub supports: Vec<Support>,
    pub functions: Vec<Function>,
    pub names: Vec<Name>,
    /// The next snapshot, when the round admitted anything.
    pub snapshot: Option<Snapshot>,
    pub report: Report,
}

/// Up to `limit` programs, clean ones only when `clean`, taken a session
/// at a time so that no one session fills the sample, starting `turn`
/// sessions in so that rounds read different programs.
fn sample(corpus: &[Program], limit: usize, turn: usize, clean: bool) -> Vec<&Program> {
    let mut by: BTreeMap<&str, Vec<&Program>> = BTreeMap::new();
    for program in corpus
        .iter()
        .filter(|p| !clean || p.origin == Origin::Clean)
    {
        by.entry(&program.session).or_default().push(program);
    }
    let mut sessions: Vec<Vec<&Program>> = by.into_values().collect();
    if sessions.is_empty() {
        return Vec::new();
    }
    let by_session = sessions.len();
    sessions.rotate_left(turn % by_session);
    for programs in &mut sessions {
        let len = programs.len();
        programs.rotate_left((turn / by_session) % len);
    }
    let mut taken = Vec::new();
    let mut depth = 0;
    while taken.len() < limit {
        let before = taken.len();
        for programs in &sessions {
            if let Some(program) = programs.get(depth) {
                if taken.len() < limit {
                    taken.push(*program);
                }
            }
        }
        if taken.len() == before {
            break;
        }
        depth += 1;
    }
    taken
}

fn listing<'a>(sources: impl Iterator<Item = &'a str>) -> String {
    sources.collect::<Vec<_>>().join("\n\n")
}

/// Keep the sample bounded and make sure its evidence derives the outside
/// tier even if the first sessions in this rotation are all clean.
fn outside_sample(corpus: &[Program], limit: usize, turn: usize) -> Vec<&Program> {
    let mut shown = sample(corpus, limit, turn, false);
    if !shown.is_empty() && shown.iter().all(|p| p.origin == Origin::Clean) {
        let Some(outside) = corpus.iter().find(|p| p.origin != Origin::Clean) else {
            return Vec::new();
        };
        *shown.last_mut().unwrap() = outside;
    }
    shown
}

/// One round over `corpus` against `library` as it stands.
pub async fn round(
    corpus: &[Program],
    library: &Library,
    model: &dyn Model,
    check: &dyn Check,
    host: &Host,
    limits: &Limits,
) -> Result<Round> {
    let mut out = Round::default();
    let on_offer = library.on_offer();
    let turn = library.snapshot.as_ref().map_or(0, |s| s.n as usize);
    out.report.available = corpus.len();
    let clean = sample(corpus, limits.shown, turn, true);
    let outside = outside_sample(corpus, limits.shown, turn);
    let mut taken: BTreeSet<String> = on_offer
        .iter()
        .flat_map(|e| helpers(&e.function.source))
        .map(|h| h.name)
        .collect();
    let mut tried = Vec::new();
    let mut tiers = BTreeMap::new();

    // 1. Propose separately. A clean proposer must never read an existing
    // outside definition, even in the list of names to avoid.
    for (tier, shown, counts) in [
        (Tier::Clean, &clean, &mut out.report.clean),
        (Tier::Outside, &outside, &mut out.report.outside),
    ] {
        if shown.len() < limits.programs.max(1) {
            continue;
        }
        let mut asked = String::new();
        let existing = listing(
            on_offer
                .iter()
                .filter(|e| tier == Tier::Outside || e.tier == Tier::Clean)
                .map(|e| e.function.source.as_str()),
        );
        if !existing.is_empty() {
            asked.push_str("These helpers already exist. Do not write them again:\n\n```python\n");
            asked.push_str(&existing);
            asked.push_str("\n```\n\n");
        }
        for (at, program) in shown.iter().enumerate() {
            asked.push_str(&format!("# --- program {}\n{}\n\n", at + 1, program.source));
            let record = Shown {
                session: program.session.clone(),
                call: program.call.clone(),
                origin: program.origin,
            };
            if !out.shown.contains(&record) {
                out.shown.push(record);
            }
        }
        let reply = model.ask(PROPOSE_SYSTEM, &asked).await?;
        let proposed = fenced(&reply).map(helpers).unwrap_or_default();
        out.report.shown += shown.len();
        out.report.proposed += proposed.len();
        *counts = Some(Counts {
            proposed: proposed.len(),
            ..Counts::default()
        });
        for helper in proposed {
            match refuse(&helper, host, &taken) {
                Some(why) => out.report.refused.push((helper.name, why)),
                // A broken definition would fail every rewrite.
                None if !check.starts(shown[0], &helper.source).await => out
                    .report
                    .refused
                    .push((helper.name, Refused::DoesNotStart)),
                None => {
                    taken.insert(helper.name.clone());
                    tiers.insert(helper.name.clone(), tier);
                    tried.push(helper);
                }
            }
        }
    }
    if out.report.clean.is_none() && out.report.outside.is_none() {
        return Ok(out);
    }

    // What each function on the table calls, by name: the helpers tried
    // and the functions on offer.
    let mut known: BTreeMap<String, (String, Option<String>)> = BTreeMap::new();
    for entry in &on_offer {
        for helper in helpers(&entry.function.source) {
            known.insert(
                helper.name,
                (
                    entry.function.source.clone(),
                    Some(entry.function.id.clone()),
                ),
            );
        }
    }
    for helper in &tried {
        known.insert(helper.name.clone(), (helper.source.clone(), None));
    }
    let callees = |name: &str| -> BTreeSet<String> {
        let (source, _) = &known[name];
        known
            .keys()
            .filter(|other| other.as_str() != name && calls(source, other))
            .cloned()
            .collect()
    };
    // A helper's id needs its callees' ids first; one that never gets its
    // turn is in a circle.
    let mut ids: BTreeMap<String, String> = known
        .iter()
        .filter_map(|(name, (_, id))| Some((name.clone(), id.clone()?)))
        .collect();
    loop {
        let ready: Vec<&Helper> = tried
            .iter()
            .filter(|h| !ids.contains_key(&h.name))
            .filter(|h| callees(&h.name).iter().all(|c| ids.contains_key(c)))
            .collect();
        if ready.is_empty() {
            break;
        }
        for helper in ready {
            let called: BTreeSet<String> = callees(&helper.name)
                .iter()
                .map(|c| ids[c].clone())
                .collect();
            ids.insert(helper.name.clone(), function_id(&helper.source, &called));
        }
    }
    tried.retain(|helper| {
        let placed = ids.contains_key(&helper.name);
        if !placed {
            out.report
                .refused
                .push((helper.name.clone(), Refused::Circular));
        }
        placed
    });
    out.report.tried = tried.clone();
    if tried.is_empty() && on_offer.is_empty() {
        return Ok(out);
    }
    let reaches = |name: &str| -> BTreeSet<String> {
        let mut all = BTreeSet::from([name.to_string()]);
        let mut next = vec![name.to_string()];
        while let Some(at) = next.pop() {
            for callee in callees(&at) {
                if ids.contains_key(&callee) && all.insert(callee.clone()) {
                    next.push(callee);
                }
            }
        }
        all
    };

    // 2. Rewrite, each checked by replay.
    let names: Vec<&String> = ids.keys().collect();
    let defined = listing(
        on_offer
            .iter()
            .map(|e| e.function.source.as_str())
            .chain(tried.iter().map(|h| h.source.as_str())),
    );
    // name -> the programs a standing rewrite of which reaches it.
    let mut uses: BTreeMap<String, Vec<&Program>> = BTreeMap::new();
    for program in sample(corpus, limits.rewrites, turn, false) {
        out.report.rewrites += 1;
        let asked = format!(
            "The helpers:\n\n```python\n{defined}\n```\n\nThe program:\n\n```python\n{}\n```",
            program.source
        );
        let reply = model.ask(REWRITE_SYSTEM, &asked).await?;
        let Some(rewrite) = fenced(&reply) else {
            out.report.no_program += 1;
            continue;
        };
        let called: Vec<&String> = names
            .iter()
            .copied()
            .filter(|name| calls(rewrite, name))
            .collect();
        if called.is_empty() {
            out.report.no_call += 1;
            continue;
        }
        if names.iter().any(|name| defines(rewrite, name)) {
            out.report.redefined += 1;
            continue;
        }
        if !check
            .reproduces(program, &format!("{defined}\n\n{rewrite}"))
            .await
        {
            out.report.changed += 1;
            continue;
        }
        out.report.stood += 1;
        let reached: BTreeSet<String> = called.iter().flat_map(|name| reaches(name)).collect();
        for name in reached {
            uses.entry(name).or_default().push(program);
        }
    }

    // 3. Admit. A helper needs its callees admitted with it; every program
    // that reaches a helper reaches its callees, so they have at least its
    // support, and the pass below drops what is left stranded.
    let supported = |name: &str| -> Option<&Program> {
        let programs = uses.get(name)?;
        let sessions: BTreeSet<&str> = programs.iter().map(|p| p.session.as_str()).collect();
        if programs.len() < limits.programs {
            return None;
        }
        match tiers[name] {
            Tier::Clean if sessions.len() >= limits.sessions => {
                programs.iter().find(|p| p.origin == Origin::Clean).copied()
            }
            // The rewrite sample is rotated by session. Restore corpus
            // order when naming the supplier.
            // Never laxer than the clean tier, whatever the limit is set to.
            Tier::Outside if sessions.len() >= limits.sessions.max(OUTSIDE_SESSIONS) => {
                corpus.iter().find(|p| programs.contains(p))
            }
            _ => None,
        }
    };
    let mut admitted: BTreeMap<String, &Program> = tried
        .iter()
        .filter_map(|h| Some((h.name.clone(), supported(&h.name)?)))
        .collect();
    loop {
        let stranded: Vec<String> = admitted
            .keys()
            .filter(|name| {
                callees(name)
                    .iter()
                    .any(|c| known[c].1.is_none() && !admitted.contains_key(c))
            })
            .cloned()
            .collect();
        if stranded.is_empty() {
            break;
        }
        for name in stranded {
            admitted.remove(&name);
        }
    }
    for helper in &tried {
        let (shown, counts) = match tiers[&helper.name] {
            Tier::Clean => (&clean, &mut out.report.clean),
            Tier::Outside => (&outside, &mut out.report.outside),
        };
        let counts = counts.as_mut().expect("a tried helper had a proposer");
        counts.tried += 1;
        let Some(supplier) = admitted.get(&helper.name) else {
            out.report.unsupported.push(helper.name.clone());
            continue;
        };
        let id = ids[&helper.name].clone();
        let support = Support {
            session: supplier.session.clone(),
            call: supplier.call.clone(),
            function: id.clone(),
            origin: supplier.origin,
        };
        let called: BTreeSet<String> = callees(&helper.name)
            .iter()
            .map(|c| ids[c].clone())
            .collect();
        let tools: BTreeSet<String> = reaches(&helper.name)
            .iter()
            .flat_map(|name| reads(&known[name].0, host))
            .collect();
        out.functions.push(
            Function::new(helper.source.clone(), called, &support, model.name())
                .shown(shown.iter().map(|p| p.key()))
                .reading(tools),
        );
        out.names.push(Name {
            function: id,
            name: helper.name.clone(),
            gloss: body(&helper.source).1,
        });
        counts.admitted += 1;
        out.report.admitted.push(helper.name.clone());
    }
    // Supports: for what was admitted, and for functions already on offer
    // that a standing rewrite reached.
    for (name, programs) in &uses {
        if known[name].1.is_none() && !admitted.contains_key(name) {
            continue;
        }
        for program in programs {
            out.supports.push(Support {
                session: program.session.clone(),
                call: program.call.clone(),
                function: ids[name].clone(),
                origin: program.origin,
            });
        }
    }
    if !out.functions.is_empty() {
        let mut functions: BTreeSet<String> =
            on_offer.iter().map(|e| e.function.id.clone()).collect();
        functions.extend(out.functions.iter().map(|f| f.id.clone()));
        let previous = library.snapshot.as_ref().map(|s| s.n);
        out.snapshot = Some(Snapshot {
            n: previous.map_or(1, |n| n + 1),
            functions,
            previous,
            cause: format!("consolidation admitted {}", out.report.admitted.join(", ")),
        });
    }
    Ok(out)
}

#[cfg(test)]
#[path = "library_consolidate_tests.rs"]
mod tests;
