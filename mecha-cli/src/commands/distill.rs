//! `mecha distill` — summarise closed sessions into episodes and stage them
//! to the personal knowledge graph.
//!
//! The counterpart to `mecha reflect`: reflect mines *how mecha should work*
//! from the moments the user stepped in; distill records *what happened* —
//! what the user would ask a personal assistant later — as an episode pushed
//! through the graph server's `kg_upsert`. Evidence, not belief: the facts
//! the graph extracts from the episode wait in its review queue.
//!
//! Idempotent like reflect: distilled session ids are ledgered (and the graph's
//! `(source, source_id)` key makes a duplicate push an update anyway), so a
//! nightly run or a `session_end` hook only ever pays for the new sessions.

use crate::logs::strip_ansi_and_controls;
use crate::GlobalOpts;
use anyhow::{bail, Context, Result};
use mecha_core::appraisal_store::{AppraisalStore, Recorded, SessionEvidence};
use mecha_core::config::Config;
use mecha_core::distill::{self, Distiller};
use mecha_core::learning::LearningStore;
use mecha_core::session::Session;
use std::path::PathBuf;

#[derive(clap::Args, Debug)]
pub struct Args {
    /// Directory of session transcripts. Defaults to the standard location.
    #[arg(long)]
    pub sessions_dir: Option<PathBuf>,

    /// List what would be distilled without calling a model or writing.
    #[arg(long)]
    pub dry_run: bool,

    /// Distill at most this many sessions this run.
    #[arg(long)]
    pub limit: Option<usize>,

    /// The `[[mcp]]` server holding the knowledge graph.
    #[arg(long, default_value = "graph")]
    pub server: String,

    /// Appraise, after the fact, the sessions distilled before the
    /// appraisal leg existed whose clean steer or denial is waiting only on
    /// an appraisal to be compared (row 2e-1). Nothing is pushed to the
    /// graph and no session is re-marked; the rows written predict nothing,
    /// since the outcome was already known. Local model only; the graph
    /// server is still connected, read-only, for the goal pointers a claim
    /// is grounded against.
    #[arg(long)]
    pub backfill_appraisals: bool,
}

pub async fn execute(global: &GlobalOpts, args: Args) -> Result<()> {
    let dry_run = args.dry_run;
    let server = args.server.clone();
    let sessions_dir = args.sessions_dir.clone();
    // What the charter says tonight, written down before any appraisal is
    // made, so a record made on this pass is dated after the charter it
    // was made under (`reappraisal.rs`).
    #[cfg(feature = "memory-prototype")]
    let charter_noted = if dry_run { None } else { note_charter() };
    let distilled = distill_sessions(global, args).await;
    // Row 2b-2's scoring runs on every pass that writes, whatever the
    // distillation did: it needs no model, and a prediction resolves
    // *later* than its appraisal — a quiet night with nothing to distill is
    // exactly when R37's windows close (found on review of #324). It reads
    // the board for a task output's due date; with the graph server down,
    // those are unknown and everything else is still scored. After the
    // distillation, so an appraisal written this pass is on record for it.
    if !dry_run {
        score_predictions(&server).await;
        // Row 2d-3, for the same reasons: no model, and a comparison is
        // drawn from a session *after* it was distilled — `sessions
        // compare` reads recorded sessions — so the losing arm reaches the
        // appraisal on the next pass, quiet night or not. After the
        // distillation, so an appraisal written this pass can be taught.
        teach_losing_arms();
        // SITUATED-APPRAISAL-DESIGN §6 step 2: the expectations of the
        // records made during runs, judged against what each run received
        // next. On every pass that writes, for the scoring's reason: the
        // evidence arrives after the record, and a session going quiet is
        // itself an answer.
        judge_expectations(global, sessions_dir).await;
        // Step 5 of the same design's §9: the kept appraisals that stand
        // under a charter line the owner has since added or reworded,
        // read again under it. Last, so the appraisals and the verdicts
        // of the night are not kept waiting behind it for a seat.
        #[cfg(feature = "memory-prototype")]
        if let Some((seen, lines)) = charter_noted {
            reappraise(global, &seen, &lines).await;
        }
    }
    distilled
}

/// The charter as the reappraisal reads it, noted in the appraisal store's
/// ledger. `None` where there is nothing to read again against: a home
/// that never appraised anything (it gains no directory here), or a
/// charter or ledger that cannot be read, which is said. A missing charter
/// file is an empty charter, and is noted as one.
#[cfg(feature = "memory-prototype")]
fn note_charter() -> Option<(
    Vec<mecha_core::reappraisal::Seen>,
    Vec<mecha_core::reappraisal::Line>,
)> {
    let store = AppraisalStore::open_existing_default()?;
    let (charter, unreadable) = mecha_core::appraisal::load_charter();
    let Some(charter) = charter.filter(|_| !unreadable) else {
        eprintln!(
            "mecha: the charter could not be read; no appraisal is read again against it tonight"
        );
        return None;
    };
    let lines: Vec<mecha_core::reappraisal::Line> = charter
        .lines()
        .iter()
        .map(|l| mecha_core::reappraisal::Line {
            id: l.id.clone(),
            text: l.text.clone(),
        })
        .collect();
    match store.note_charter(&lines, chrono::Utc::now()) {
        Ok(seen) => Some((seen, lines)),
        Err(e) => {
            eprintln!("mecha: the charter's ledger could not be read or written ({e:#}); no appraisal is read again tonight");
            None
        }
    }
}

/// The provider and model this command was started with, for a pass that
/// asks a local model after the distillation is done.
fn configured_model(
    global: &GlobalOpts,
) -> Result<(Box<dyn mecha_core::provider::Provider>, String)> {
    let cwd = std::env::current_dir().context("cannot determine the working directory")?;
    let cfg = Config::load(&cwd)?;
    let (_, provider_cfg) = cfg.provider(global.provider.as_deref())?;
    let provider = mecha_core::provider::build(provider_cfg)?;
    let model = global
        .model
        .clone()
        .or_else(|| provider_cfg.model.clone())
        .unwrap_or_else(|| provider.default_model().to_string());
    Ok((provider, model))
}

/// Read again each kept appraisal that stands under a changed charter line
/// (`mecha_core::reappraisal`). What needs no model is settled first with
/// no seat taken; only a local model is asked, a seat a call. Nothing here
/// can stop distill.
#[cfg(feature = "memory-prototype")]
async fn reappraise(
    global: &GlobalOpts,
    seen: &[mecha_core::reappraisal::Seen],
    lines: &[mecha_core::reappraisal::Line],
) {
    use mecha_core::reappraisal;
    let (Some(store), Some(memory)) = (AppraisalStore::open_existing_default(), appraisal_memory())
    else {
        return;
    };
    let now = chrono::Utc::now();
    let said = |tally: &reappraisal::Tally| {
        if let Some(line) = tally.line() {
            println!("{line}");
        }
    };
    let first =
        match reappraisal::reappraise_due(&store, &memory, seen, lines, None, now, 0, async || ())
            .await
        {
            Ok(tally) => tally,
            Err(e) => {
                eprintln!("mecha: no appraisal was read again: {e:#}");
                return;
            }
        };
    if first.no_judge == 0 {
        said(&first);
        return;
    }
    let (provider, model) = match configured_model(global) {
        Ok(found) => found,
        Err(e) => {
            eprintln!("mecha: no model to read appraisals again with: {e:#}");
            said(&first);
            return;
        }
    };
    let Some(judge) = mecha_core::expectation::Judge::new(provider.as_ref(), model) else {
        eprintln!(
            "mecha: {} appraisal(s) wait for a local model to be read again: the pass reads \
             what the run read, and this provider is not local",
            first.no_judge
        );
        said(&first);
        return;
    };
    let seat = async || take_seat("a reappraisal").await;
    match reappraisal::reappraise_due(
        &store,
        &memory,
        seen,
        lines,
        Some(&judge),
        now,
        reappraisal::MAX_PER_PASS,
        seat,
    )
    .await
    {
        Ok(second) => said(&second.after(&first)),
        Err(e) => {
            eprintln!("mecha: no appraisal was read again: {e:#}");
            said(&first);
        }
    }
}

/// Judge each in-run appraisal's expectation whose evidence has arrived
/// (`mecha_core::expectation`), once each. What needs no model is written
/// first, with no seat taken; a seat is waited for only when something is
/// left to ask, and only a local model is asked. Nothing here can stop
/// distill: a store or a config that cannot be read is said.
async fn judge_expectations(global: &GlobalOpts, sessions_dir: Option<PathBuf>) {
    use mecha_core::expectation;
    let Some(store) = AppraisalStore::open_existing_default() else {
        return;
    };
    let dir = match sessions_dir.map(Ok).unwrap_or_else(Session::default_dir) {
        Ok(dir) => dir,
        Err(e) => {
            eprintln!("mecha: in-run expectations were not judged: {e:#}");
            return;
        }
    };
    let now = chrono::Utc::now();
    let first = match expectation::judge_due(&store, &dir, None, now, 0, async || ()).await {
        Ok(tally) => tally,
        Err(e) => {
            eprintln!("mecha: in-run expectations were not judged: {e:#}");
            return;
        }
    };
    if first.no_judge == 0 {
        if let Some(line) = first.line() {
            println!("{line}");
        }
        return;
    }
    let (provider, model) = match configured_model(global) {
        Ok(found) => found,
        Err(e) => {
            eprintln!("mecha: no model to judge in-run expectations with: {e:#}");
            if let Some(line) = first.line() {
                println!("{line}");
            }
            return;
        }
    };
    let Some(judge) = expectation::Judge::new(provider.as_ref(), model) else {
        eprintln!(
            "mecha: {} in-run expectation(s) wait for a local model: the judge reads what the \
             run read, and this provider is not local",
            first.no_judge
        );
        if let Some(line) = first.line() {
            println!("{line}");
        }
        return;
    };
    // A seat for each judgment and no longer: the pool is the one the
    // in-run appraiser takes from, and a pass can be forty calls.
    let seat = async || take_seat("an in-run expectation").await;
    let said = |tally: &expectation::Tally| {
        if let Some(line) = tally.line() {
            println!("{line}");
        }
    };
    match expectation::judge_due(
        &store,
        &dir,
        Some(&judge),
        now,
        expectation::MAX_PER_PASS,
        seat,
    )
    .await
    {
        Ok(second) => said(&second.after(&first)),
        Err(e) => {
            eprintln!("mecha: in-run expectations were not judged: {e:#}");
            said(&first);
        }
    }
}

/// Row 2d-3 (O3): write each decided point-wise comparison's losing arm
/// into its session's appraisal, once — no model call. Nothing here can
/// stop distill: a store that cannot be read is said, and its comparisons
/// wait for a pass that can read it.
fn teach_losing_arms() {
    let Some(store) = AppraisalStore::open_existing_default() else {
        return;
    };
    let Some(comparisons) = mecha_core::comparison::ComparisonStore::open_existing_default() else {
        println!("losing arms: no comparison on record");
        return;
    };
    let (rows, skipped) = match comparisons.comparisons_counting() {
        Ok(read) => read,
        Err(e) => {
            eprintln!("mecha: the comparison store could not be read; no losing arm taught: {e:#}");
            return;
        }
    };
    match store.teach(&rows) {
        Ok(t) => println!("{}", losing_arms_line(&t, skipped)),
        Err(e) => eprintln!("mecha: the losing arms could not be taught: {e:#}"),
    }
}

/// One line for what a teaching pass did — every comparison read, counted
/// once, by why.
pub(crate) fn losing_arms_line(
    t: &mecha_core::appraisal_store::Taught,
    comparisons_unreadable: usize,
) -> String {
    let refused: usize = t.refused.values().sum();
    let why: Vec<String> = t.refused.iter().map(|(k, n)| format!("{k} {n}")).collect();
    let refused_what = format!("refused by the dereference ({})", why.join(", "));
    let mut out = format!(
        "losing arms: {} taught into their session's appraisal ({} not clean — the owner's \
         alone) · {} already taught · {} whose session has no appraisal yet · {} undecided and \
         {} tied (nothing lost; nothing written)",
        t.written, t.written_not_clean, t.already, t.awaiting_appraisal, t.undecided, t.tied
    );
    for (n, what) in [
        (t.not_structural, "separated by no structural validator"),
        (t.inconsistent, "inconsistent with their own arms"),
        (t.no_session, "naming no session"),
        (t.withdrawn, "from sessions you marked as experiments"),
        (refused, refused_what.as_str()),
        (comparisons_unreadable, "unreadable comparison line(s)"),
        (t.appraisals_unreadable, "unreadable appraisal line(s)"),
        (
            t.counterfactuals_unreadable,
            "unreadable reflection line(s)",
        ),
    ] {
        if n > 0 {
            out.push_str(&format!(" · {n} {what}"));
        }
    }
    out
}

async fn distill_sessions(global: &GlobalOpts, args: Args) -> Result<()> {
    let sessions_dir = match &args.sessions_dir {
        Some(dir) => dir.clone(),
        None => Session::default_dir()?,
    };
    let store = LearningStore::open(LearningStore::default_root()?)?;
    // Same lock discipline as reflect: taken before reading the ledger, so
    // two detached session_end hooks cannot both see a session as new.
    let _lock = if args.dry_run {
        None
    } else {
        Some(store.lock()?)
    };
    let done = store.distilled_sessions()?;
    // Ruling 3D→D (2026-09-28): the sessions only an appraisal keeps out of
    // row 2e-1's comparison, chosen by the pass's own predicate.
    let backfill = args
        .backfill_appraisals
        .then(|| backfill_targets(&store))
        .transpose()?;

    let sessions = Session::list(&sessions_dir)?;
    let listed_ids: Vec<String> = sessions.iter().map(|(m, _)| m.id.clone()).collect();
    // A test or stray experiment session must not become a graph episode —
    // the graph is the owner's memory (`session::split_admitted`).
    // Skipped sessions are never marked distilled, so this is every test or
    // experiment session in the store, reprinted each pass — worded so.
    let candidates: Vec<_> = sessions
        .into_iter()
        .filter(|(meta, _)| match &backfill {
            // A target not yet distilled is left to the ordinary pass: its
            // appraisal written now would not be after its outcome, and the
            // row, once on record, would keep the real one from ever being
            // written (review of #388).
            Some(targets) => targets.contains(&meta.id) && done.contains(&meta.id),
            None => !done.contains(&meta.id),
        })
        .collect();
    let (mut todo, skipped) = mecha_core::session::split_admitted(candidates);
    if skipped > 0 {
        println!("passing over {skipped} test, experiment or driven session(s) in the store");
    }
    if let Some(limit) = args.limit {
        todo.truncate(limit);
    }
    // Oldest first, once the limit has chosen the newest: a session's
    // appraisal reads the clean appraisals of earlier sessions in the same
    // situation (row 2a-2), so an earlier session must be on record before
    // a later one is appraised — in one night's batch as across nights.
    todo.reverse();
    // What a backfill's targets are made of beyond what it will appraise: a
    // target not yet distilled waits on the ordinary pass, and one whose
    // transcript is gone cannot be appraised. Said whenever either is not
    // zero, never read as zero (review of #388).
    // And the ones distilled and listed but not taken this run: past
    // `--limit`, or a test or experiment session (review of #388).
    let (undistilled, missing, held) = match &backfill {
        Some(targets) => {
            let listed: std::collections::HashSet<&str> =
                listed_ids.iter().map(String::as_str).collect();
            let taken: std::collections::HashSet<&str> =
                todo.iter().map(|(m, _)| m.id.as_str()).collect();
            (
                targets
                    .iter()
                    .filter(|t| listed.contains(t.as_str()) && !done.contains(*t))
                    .count(),
                targets
                    .iter()
                    .filter(|t| !listed.contains(t.as_str()))
                    .count(),
                targets
                    .iter()
                    .filter(|t| {
                        listed.contains(t.as_str())
                            && done.contains(*t)
                            && !taken.contains(t.as_str())
                    })
                    .count(),
            )
        }
        None => (0, 0, 0),
    };
    if backfill.is_some() && !todo.is_empty() && (undistilled + missing + held) > 0 {
        println!(
            "backfill: {} session(s) to appraise; also {undistilled} waiting on the ordinary \
             pass (not distilled yet), {missing} whose transcript is no longer in the session \
             store, and {held} left for another run (past --limit, or a test or experiment \
             session)",
            todo.len()
        );
    }
    if todo.is_empty() {
        if let Some(targets) = &backfill {
            if targets.is_empty() {
                println!(
                    "nothing to backfill: no session's steer or denial waits only on an appraisal"
                );
            } else {
                println!(
                    "nothing to backfill now: {undistilled} session(s) wait on an appraisal but \
                     are not distilled yet — the ordinary pass takes those — {missing} whose \
                     transcript is no longer in the session store, and {held} passed over as a \
                     test or experiment session"
                );
            }
        } else {
            println!("nothing to distill: every session is already in the graph's ledger");
        }
        return Ok(());
    }

    if args.dry_run {
        for (meta, path) in &todo {
            let n = Session::load(path)
                .map(|(_, c)| c.messages.len())
                .unwrap_or(0);
            println!("{} ({n} message(s), {})", meta.id, meta.created_at);
        }
        println!(
            "dry run: {} session(s) would be {}; nothing written",
            todo.len(),
            if backfill.is_some() {
                "appraised after the fact"
            } else {
                "distilled"
            }
        );
        return Ok(());
    }

    let cwd = std::env::current_dir().context("cannot determine the working directory")?;
    let cfg = Config::load(&cwd)?;
    let Some(server_cfg) = cfg.mcp.iter().find(|c| c.name == args.server) else {
        bail!(
            "no [[mcp]] server named '{}' in config — distillation stages episodes \
             through the knowledge graph server and cannot run without it",
            args.server
        );
    };
    if let Some(why) = mecha_core::feature::server_refusal(&cfg, server_cfg) {
        bail!("{why}");
    }

    let (provider_name, provider_cfg) = cfg.provider(global.provider.as_deref())?;
    let provider = mecha_core::provider::build(provider_cfg)?;
    let model = global.model.clone().or_else(|| provider_cfg.model.clone());
    let distiller = Distiller::new(provider, model);
    // The appraisal reads the whole transcript, so it runs on the local
    // model only (R29: sending transcripts to a cloud model for
    // interpretation is the owner's privacy decision, not proposed). A
    // distill run on another provider still distills; it appraises nothing,
    // and says so.
    let local = provider_cfg.kind == "local";
    if backfill.is_some() && !local {
        bail!(
            "{provider_name} is not a local provider — a backfill only appraises, and an \
             appraisal reads the whole transcript, which stays on the local model (R29)"
        );
    }
    eprintln!(
        "distilling with {} ({provider_name}) → {}",
        distiller.model(),
        args.server
    );

    let sandbox = mecha_core::sandbox::Sandbox::new(cfg.sandbox.clone());
    let client = mecha_core::mcp::McpClient::connect(server_cfg, &sandbox, &cwd)
        .await
        .with_context(|| format!("connecting to MCP server '{}'", args.server))?;

    // For episode tagging (§10 of GOAL-SYSTEM-DESIGN.md): the affect label
    // and goal errors ride on the episode's `meta`, and a `GoalError` cites
    // an outbox draft (`Cite::Draft`) the same way `mecha sessions appraise`
    // does. `None` (no store at all — a fresh install, or one that has never
    // staged a draft) is the ordinary empty case and stays best-effort, same
    // as every other reader of this store.
    //
    // A genuine read failure, though — `items_strict`, not `items`: this
    // store's own temp-sibling-and-rename discipline (`outbox.rs`'s module
    // header) rules out a half-written file, so the realistic cause is
    // persistent rather than transient — a stray file, or an item written
    // by a schema this binary cannot read. Either way `items()`'s own
    // skip-and-warn would pass it through as a silently short list,
    // indistinguishable from an outbox that simply has fewer drafts (its
    // `tracing::warn!` is invisible here too — the nightly runs with no
    // `MECHA_LOG`) — bails the whole run rather than degrading.
    // Deliberately more conservative than `sessions appraise`'s own
    // best-effort read of the identical store: that readout is a report
    // you can re-run; this loop's `mark_distilled` makes its result
    // permanent, so silently continuing would drop every `Edit`-channel
    // row (including `SentUnchanged`, the one channel that can say a run
    // went *well*) from a `meta.goal_errors` no later run can ever
    // revisit.
    //
    // A failing run stops the nightly `mecha distill` cold, silently,
    // behind one line in a dated logfile (`ruminate.sh` is deliberately
    // not `set -e`, and `mecha doctor` has no check for a stalled distill
    // ledger) — a real gap, and a persistent cause means the situation
    // will not clear on its own. Left for a `doctor` finding rather than
    // solved here; the point of this bail is that the incomplete
    // permanent record it replaces is the worse of the two failure modes,
    // not that a retry will fix the realistic one.
    let drafts: Vec<mecha_core::outbox::OutboxItem> =
        match mecha_core::outbox::OutboxStore::open_existing_default() {
            None => Vec::new(),
            Some(store) => store.items_strict().context(
                "could not read the outbox for episode tagging — a stray or unreadable-schema \
                 file, most likely, not a transient one — refusing to distill any session this \
                 run rather than permanently mark one with an incomplete Edit channel",
            )?,
        };

    // The charter, for the episode tag's sensored-line attribution
    // (§11.1) — one small file per distill run, and the one store this
    // command does read beside the outbox. It is also what lets a charter
    // id cross to the graph whole (`meta.serves_charter`, `charter:<id>`):
    // `of_session` keeps a charter reference only if the loaded charter
    // contains the line, so the pointer is resolved before it leaves.
    let (charter, charter_unreadable) = mecha_core::appraisal::load_charter();
    // The board's pointers, once per run, so a task or project id a run
    // named is resolved before it rides on an episode's `meta` — a token
    // is not a pointer until the board says so. Unreadable is said, and
    // then admits nothing: every such reference crosses as its kind word.
    let charter_lines: Vec<String> = charter
        .as_ref()
        .map(|c| c.lines().iter().map(|l| l.id.clone()).collect())
        .unwrap_or_default();
    let known = match distill::known_pointers(&client).await {
        Ok(k) => {
            if k.unreadable {
                eprintln!(
                    "mecha: the board's answer carried no task list this build can read — task \
                     and project ids cross as kind words this run"
                );
            }
            if k.truncated {
                eprintln!(
                    "mecha: the board's answer was truncated — a task or project id it did not \
                     list crosses as its kind word this run"
                );
            }
            k
        }
        Err(e) => {
            eprintln!(
                "mecha: could not read the board for goal pointers — task and project ids \
                 cross as kind words this run: {e:#}"
            );
            distill::KnownPointers::none()
        }
    }
    .with_charter_lines(charter_lines)
    // The stores behind the two structural anchor kinds, read in-process: a
    // `trigger:` or `request:` pointer crosses whole only if its own store
    // still holds it. A store that cannot be read admits nothing of its kind
    // — the pointer drops to its kind word, never a guess.
    // An absent store holds nothing to resolve — a true zero, said nowhere;
    // one that cannot be read, or a trigger file that did not load, is a
    // finding and is said, on the board's own wording above, because the
    // pointers it would have admitted now cross as bare kind words.
    .with_triggers(
        match mecha_core::trigger::TriggerStore::open_existing_default() {
            None => Vec::new(),
            Some(store) => match store.list() {
                Ok((triggers, problems)) => {
                    if !problems.is_empty() {
                        eprintln!(
                            "mecha: {} trigger file(s) did not load — runs anchored to them \
                         cross as the kind word `trigger` this run: {}",
                            problems.len(),
                            problems.join("; ")
                        );
                    }
                    triggers.into_iter().map(|t| t.name).collect()
                }
                Err(e) => {
                    eprintln!(
                        "mecha: could not read the trigger store for goal pointers — trigger \
                     ids cross as kind words this run: {e:#}"
                    );
                    Vec::new()
                }
            },
        },
    )
    .with_requests(
        match mecha_core::frontdoor::Frontdoor::open_existing_default() {
            None => Vec::new(),
            Some(frontdoor) => match frontdoor.records_counting() {
                Ok((records, skipped)) => {
                    if skipped > 0 {
                        eprintln!(
                            "mecha: {skipped} front-door record(s) could not be read — runs \
                             anchored to them cross as the kind word `request` this run"
                        );
                    }
                    records.into_iter().map(|r| r.seq).collect()
                }
                Err(e) => {
                    eprintln!(
                        "mecha: could not read the front-door store for goal pointers — \
                     request ids cross as kind words this run: {e:#}"
                    );
                    Vec::new()
                }
            },
        },
    );

    // The appraisal leg's stores, read once per run (row 2a-2): every store
    // the signed errors read — closures and workflows too, so the owner's
    // acts on a task reach the appraiser, where the episode's tag above
    // reads drafts only and stays as it was — and the comparisons drawn
    // from each session. Best-effort, and an unreadable one is said to the
    // appraiser rather than read as empty.
    let appraiser = if local {
        let a = Appraiser::open();
        // A backfill has no other leg: with no store to write to, every
        // target would pay the episode call and keep nothing (review of
        // #388).
        if backfill.is_some() {
            if let Err(e) = &a.store {
                bail!("the appraisal store could not be opened ({e}); nothing to backfill into");
            }
        }
        Some(a)
    } else {
        eprintln!(
            "mecha: {provider_name} is not a local provider — sessions are distilled but not \
             appraised (R29: an appraisal reads the whole transcript, and transcripts stay on \
             the local model)"
        );
        None
    };
    let mut tally = AppraisalTally::default();

    let mut distilled = 0usize;
    let mut skipped = 0usize;
    // Counted apart from `distilled`: a carrier is an episode the
    // distiller judged NOT worth remembering, pushed only so its
    // corrections have something to ride. Folding it into the episode
    // count would tell an operator the graph gained five memories on a
    // night it gained five repairs.
    let mut carriers = 0usize;
    for (meta, path) in &todo {
        // One read for everything below — the messages, the positioned taint
        // timeline, and the appraisal's inputs all come off this pass, where
        // this loop used to pay four complete read-and-parse passes per
        // session (`load`, `taint_timeline`, then `for_session`'s own read
        // and second timeline read).
        //
        // The appraisal's evidence comes off the same read (row 2a-2): the
        // transcript the appraiser is shown and the provenance its record
        // is stamped with must be one snapshot of a file that may still be
        // growing.
        let (transcript, evidence) = match SessionEvidence::read_with_transcript(path) {
            Ok(t) => t,
            Err(e) => {
                // Not this command's bug to fix; leave it unmarked so a later
                // mecha that can read it still gets the chance.
                eprintln!("skipping {}: {e:#}", meta.id);
                continue;
            }
        };
        let convo = &transcript.convo;
        // A session with no assistant turn taught the graph nothing, and that
        // is a fact about the transcript, not about today's model — mark it.
        if convo.messages.len() < 2 {
            // A backfill re-marks nothing: its sessions are in the ledger.
            if backfill.is_none() {
                store.mark_distilled(&meta.id)?;
            }
            skipped += 1;
            continue;
        }

        // Recorded taint, for the episode's meta. `None` (torn or pre-taint
        // transcript) is recorded as unknown — never as clean.
        let taint = transcript
            .taint_timeline
            .covering(convo.messages.len().saturating_sub(1));

        // The same assembly `mecha sessions appraise` uses — `None` when the
        // transcript has no outcome recorded yet, which most sessions this
        // command has never seen before will (episode tagging only reaches
        // sessions the appraisal sensor was already running for).
        let mine: Vec<&mecha_core::outbox::OutboxItem> = drafts
            .iter()
            .filter(|i| i.session_id.as_deref() == Some(meta.id.as_str()))
            .collect();
        // Drafts only: an episode's tag is the session's own record, and
        // the three commitment stores are the closure and corpus readouts'
        // to read (`sessions appraise`, `tasks set`), not a per-episode
        // cost here. `Channel::Commitment` can still sign one error from
        // here — the queue-delta arm reads the run's own homeostat, not a
        // store — which is the one commitment fact the record carries.
        let appraisal = mecha_core::appraisal::for_transcript(
            &transcript,
            &meta.id,
            meta.created_at.to_rfc3339(),
            mecha_core::appraisal::SessionRecords {
                drafts: &mine,
                charter: charter.as_ref(),
                charter_unreadable,
                ..Default::default()
            },
            None,
        )
        .map(|built| built.appraisal);

        let rendered = distill::render_for_distill(&convo.messages, 6000, 18000);
        // One background seat for the pair of calls (`permit.rs`): the
        // episode and its appraisal run back to back on one conversation,
        // so the second lands on the slot holding the first's prefix. Only
        // on the local model: the seats are llama-server's, and a provider
        // elsewhere holds none of them.
        let seat = if local {
            take_seat(&format!("distill {}", meta.id)).await
        } else {
            None
        };
        let turn = distiller.distill_turn(&rendered).await;
        if let (Some(appraiser), Ok(turn)) = (&appraiser, &turn) {
            // Shadow: whatever happens on this leg, the episode leg below is
            // unchanged — an appraisal that fails costs only itself.
            appraiser
                .appraise(
                    &distiller,
                    turn,
                    &transcript,
                    &evidence,
                    AppraisalContext {
                        session_id: &meta.id,
                        created_at: meta.created_at.to_rfc3339(),
                        charter: charter.as_ref(),
                        charter_unreadable,
                        known: &known,
                        backfill: backfill.is_some(),
                    },
                    &mut tally,
                )
                .await;
        }
        drop(seat);
        // A backfill writes only the appraisal: the episode is already in
        // the graph and the session already in the ledger. An episode call
        // that failed appraised nothing, and says so — the tally must add
        // up (review of #388).
        if backfill.is_some() {
            if let Err(e) = &turn {
                eprintln!(
                    "· {} — the episode call failed, so nothing was appraised: {e:#}",
                    meta.id
                );
                tally.failed += 1;
            }
            continue;
        }
        match turn.map(|t| t.distilled) {
            Ok(Some(out)) => {
                // Decide what may leave BEFORE writing the body: a carrier
                // describing a withheld correction would launder the claim
                // into episode prose, which the graph's extractor mines into
                // candidates anyway.
                let sendable = distill::corrections_for(taint, &out.corrections).to_vec();
                let withheld = out.corrections.len() - sendable.len();
                // §10.1: printed regardless of whether anything is pushed —
                // the point is a human deciding whether to run
                // `mecha gossip --entity <about>`, not the graph gaining a
                // record. Every one prints, including those an untrusted
                // timeline keeps out of `meta.surprises` below: a person
                // reading their own terminal is the safe context the front
                // door's own `show` verb already relies on for a
                // stranger's prose (there's no injection risk in reading —
                // only in acting), where the graph is a *second automated
                // reader* and stays gated exactly as before. An untrusted
                // one is marked rather than dropped, because it is still
                // the model's own free-text reading of transcript prose —
                // and `about` in particular is a string a person might be
                // tempted to paste straight into `mecha gossip --entity`.
                //
                // **"A person's own terminal" assumes a live one, and
                // `scripts/ruminate.sh` runs this into a dated logfile
                // instead** — exactly as exposed to a screen-clearing or
                // OSC-52 escape sequence once opened later as a live read
                // would have been. `strip_ansi_and_controls` (not plain
                // `strip_ansi`: this is a whole field, never pre-split at
                // `\n` the way that function's own call site guarantees)
                // runs on every field, trusted or not — a bare `\r` at the
                // end of `actual` would otherwise rewrite the rendered line
                // from column 0 and erase the very `⚠ untrusted` marker the
                // untrusted branch exists to print. The taint gate speaks to
                // whether the *claim* is believable, not to whether its
                // bytes are safe to render.
                let sendable_surprises = distill::surprises_for(taint, &out.surprises);
                let trusted_surprises = !out.surprises.is_empty() && !sendable_surprises.is_empty();
                for s in &out.surprises {
                    let predicted = strip_ansi_and_controls(&s.predicted);
                    let actual = strip_ansi_and_controls(&s.actual);
                    let about = s
                        .about
                        .as_deref()
                        .map(|a| format!(" (about {})", strip_ansi_and_controls(a)))
                        .unwrap_or_default();
                    if trusted_surprises {
                        println!(
                            "· {} — surprise{about}: predicted \"{predicted}\", found \"{actual}\"",
                            meta.id
                        );
                    } else {
                        println!(
                            "· {} — ⚠ surprise{about} (untrusted or unknown timeline — read \
                             `predicted`/`found` as this session's own claim, unverified, and \
                             do not paste `about` into a command unread): predicted \
                             \"{predicted}\", found \"{actual}\"",
                            meta.id
                        );
                    }
                }
                // `None` means nothing may leave this session: no episode
                // text, and any corrections withheld by taint. Pushing a
                // carrier here would be an episode *about* corrections
                // that were not sent.
                let Some(body) = out.body(taint) else {
                    store.mark_distilled(&meta.id)?;
                    skipped += 1;
                    if withheld > 0 {
                        println!(
                            "· {} — {withheld} correction(s) withheld (untrusted or unknown \
                             timeline); nothing to push",
                            meta.id
                        );
                    }
                    continue;
                };
                let push_args = distill::upsert_args(
                    &meta.id,
                    &path.display().to_string(),
                    &meta.created_at.format("%Y-%m-%d %H:%M:%S").to_string(),
                    &body,
                    taint,
                    distiller.model(),
                    &sendable,
                    appraisal.as_ref().map(|a| (a, &known)),
                    &out.surprises,
                );
                match distill::push_episode(&client, push_args).await {
                    Ok(outcome) => {
                        store.mark_distilled(&meta.id)?;
                        // A carrier is not a memory the graph gained.
                        let carrier = out.is_corrections_only(taint);
                        if carrier {
                            carriers += 1;
                        } else {
                            distilled += 1;
                        }
                        println!(
                            "· {} → {} ({}{}, {} entit{} linked)",
                            meta.id,
                            outcome.uid,
                            outcome.status,
                            if carrier { ", corrections only" } else { "" },
                            outcome.entities_linked,
                            if outcome.entities_linked == 1 {
                                "y"
                            } else {
                                "ies"
                            }
                        );
                        // A correction that resolved to nothing is a repair
                        // that silently did not happen — say so. Report
                        // SENT and WITHHELD separately: a zeroed tally for
                        // a correction we never transmitted reads exactly
                        // like the graph failing to pin one down, and the session
                        // is marked distilled either way.
                        if !sendable.is_empty() {
                            println!(
                                "  {} correction{} sent · {} repaired · {} sent to review",
                                sendable.len(),
                                if sendable.len() == 1 { "" } else { "s" },
                                outcome.corrections_applied,
                                outcome.corrections_unresolved
                            );
                            // The tally must add up, or the print is
                            // theatre: anything the graph neither repaired nor
                            // queued went nowhere, and would otherwise
                            // leave no trace at all.
                            let accounted =
                                outcome.corrections_applied + outcome.corrections_unresolved;
                            let sent = sendable.len() as i64;
                            if accounted != sent || outcome.corrections_processed != sent {
                                eprintln!(
                                    "  WARNING: {sent} sent but the graph reports {} processed and \
                                     {accounted} accounted for — {} unaccounted",
                                    outcome.corrections_processed,
                                    sent - accounted
                                );
                            }
                        }
                        if withheld > 0 {
                            println!(
                                "  {withheld} correction{} withheld — the session's timeline \
                                 is untrusted or unknown",
                                if withheld == 1 { "" } else { "s" }
                            );
                        }
                    }
                    Err(e) => {
                        // The push not landing is the one failure that must
                        // leave the session unmarked: the summary was worth
                        // keeping and a later run should retry it.
                        eprintln!(
                            "· push failed: {e:#}\n  leaving {} unledgered so a later run retries",
                            meta.id
                        );
                    }
                }
            }
            Ok(None) => {
                // A deliberate skip is a decision about the transcript;
                // re-arguing it nightly will not change it.
                store.mark_distilled(&meta.id)?;
                skipped += 1;
            }
            Err(e) => {
                eprintln!(
                    "· distillation failed: {e:#}\n  leaving {} unledgered so a later run retries",
                    meta.id
                );
            }
        }
    }

    // A backfill wrote nothing to the learning store, so it logs no pass
    // there and reports what it did rather than a distill it did not do
    // (review of #388).
    if backfill.is_some() {
        println!("backfill: nothing pushed to the graph, the ledger untouched, {skipped} skip(s)");
        if appraiser.is_some() {
            println!("{}", tally.line());
        }
        return Ok(());
    }
    store.log_pass(&format!(
        "distill: {distilled} episode(s), {carriers} carrier(s), {skipped} skip(s)"
    ));
    let carried = if carriers > 0 {
        format!(", {carriers} carried corrections only")
    } else {
        String::new()
    };
    println!(
        "distilled {distilled} session(s) into the graph{carried}, skipped {skipped} \
         (nothing durable); ledger: {}",
        store.root().join("distilled.jsonl").display()
    );
    if appraiser.is_some() {
        println!("{}", tally.line());
    }
    Ok(())
}

/// Row 2b-2: score every text appraisal whose expected owner act has
/// resolved — the act the owner took on the session's output, or no act
/// once R37's window closed — and record each once, a miss as a surprise.
/// No model call, and nothing here can stop distill: a store that cannot
/// be read is said, and its appraisals stay unscored (unknown, never "no
/// act").
async fn score_predictions(server: &str) {
    let Some(store) = AppraisalStore::open_existing_default() else {
        return;
    };
    let stores = mecha_core::appraisal::Stores::load();
    // The board is read only when a task output is waiting on it — a quiet
    // night with nothing of the kind starts no graph server.
    let needs_board = store
        .score_summary(&owner_acts(&stores), chrono::Utc::now())
        .is_ok_and(|s| s.board_not_read > 0);
    let (board, zone) = if needs_board {
        board_for_scoring(server).await
    } else {
        (Err(String::new()), None)
    };
    let board_read = match &board {
        Ok(v) => mecha_core::appraisal_store::BoardRead::Read(v),
        Err(_) if !needs_board => mecha_core::appraisal_store::BoardRead::NotRead,
        Err(e) => {
            eprintln!(
                "mecha: the board could not be read for task due dates ({e}); task outputs stay \
                 unscored — unknown, never \"no act\""
            );
            mecha_core::appraisal_store::BoardRead::Unreadable
        }
    };
    let acts = mecha_core::appraisal_store::OwnerActs {
        board: board_read,
        zone,
        ..owner_acts(&stores)
    };
    match store.score_due(&acts, chrono::Utc::now()) {
        Ok(s) => println!("{}", expectations_line(&s)),
        Err(e) => eprintln!("mecha: the appraisals' predictions could not be scored: {e:#}"),
    }
}

/// The board with closed rows, read through the graph server the episodes
/// go to — the harness-side read a task output's due date comes from
/// (R37, refined) — and the owner's zone for a due *date*. `Err` names why
/// the board could not be read; the zone is `None` where unset or invalid.
async fn board_for_scoring(
    server: &str,
) -> (
    std::result::Result<serde_json::Value, String>,
    Option<chrono_tz::Tz>,
) {
    let cwd = match std::env::current_dir() {
        Ok(c) => c,
        Err(e) => return (Err(format!("{e}")), None),
    };
    let cfg = match Config::load(&cwd) {
        Ok(c) => c,
        Err(e) => return (Err(format!("{e:#}")), None),
    };
    let zone = cfg
        .agent
        .timezone
        .as_deref()
        .and_then(|z| z.trim().parse::<chrono_tz::Tz>().ok());
    let Some(server_cfg) = cfg.mcp.iter().find(|c| c.name == server) else {
        return (Err(format!("no [[mcp]] server named '{server}'")), zone);
    };
    if let Some(why) = mecha_core::feature::server_refusal(&cfg, server_cfg) {
        return (Err(why), zone);
    }
    let sandbox = mecha_core::sandbox::Sandbox::new(cfg.sandbox.clone());
    let client = match mecha_core::mcp::McpClient::connect(server_cfg, &sandbox, &cwd).await {
        Ok(c) => c,
        Err(e) => return (Err(format!("{e:#}")), zone),
    };
    (
        distill::read_board(&client)
            .await
            .map_err(|e| format!("{e:#}")),
        zone,
    )
}

/// The owner-act stores, as `appraisal_store::observe` reads them, with no
/// board: the caller that reads one sets it.
pub(crate) fn owner_acts(
    stores: &mecha_core::appraisal::Stores,
) -> mecha_core::appraisal_store::OwnerActs<'_> {
    mecha_core::appraisal_store::OwnerActs {
        drafts: &stores.drafts,
        outbox_unreadable: stores.outbox_unreadable,
        closures: &stores.closures,
        closures_unreadable: stores.closures_unreadable,
        workflows: &stores.workflows,
        workflows_unreadable: stores.workflows_unreadable,
        charter: stores.charter.as_ref(),
        charter_unreadable: stores.charter_unreadable,
        board: mecha_core::appraisal_store::BoardRead::NotRead,
        zone: None,
    }
}

/// One line of coverage: scored, hits and surprises, what waits, what is
/// unknown — and a hit rate only over predictions known to have been able
/// to miss.
pub(crate) fn expectations_line(s: &mecha_core::appraisal_store::ScoreSummary) -> String {
    // Backfilled rows predict nothing, by construction: named apart from an
    // appraisal that left the field out.
    let backfilled = if s.backfilled > 0 {
        format!(
            " · {} backfilled: written after the outcome, so no prediction",
            s.backfilled
        )
    } else {
        String::new()
    };
    // Ruling 1B: the appraisals the harness asked for no expected act, apart
    // from any the appraiser left it out of.
    let not_asked = if s.not_asked > 0 {
        format!(
            " · {} not asked: the output offered nothing to act on",
            s.not_asked
        )
    } else {
        String::new()
    };
    if s.with_expectation == 0 {
        return format!(
            "appraisals' predictions: none carries an expected act ({} appraisal(s) on record{}){backfilled}{not_asked}",
            s.appraisals,
            if s.appraisals_unreadable > 0 {
                format!(", {} unreadable", s.appraisals_unreadable)
            } else {
                String::new()
            }
        );
    }
    format!(
        "appraisals' predictions: {} scored of {} ({} hit{}, {} surprise(s), {} of them on clean \
         appraisals; {}) · {} waiting for the owner's act or the window · {} resolved, to be \
         scored on the next distill · {} unknown (a store or the patience could not be read) · \
         {} task output(s) awaiting distill's board read{}",
        s.scored,
        s.with_expectation,
        s.hits,
        match (s.forced, s.forced_unknown) {
            (0, 0) => String::new(),
            (f, 0) =>
                format!(" [{f} of them forced: `no_act` on a run that left nothing to act on]"),
            (0, u) => format!(
                " [{u} of them unclassified: an act store could not be read, so whether they \
                 could miss is unknown]"
            ),
            (f, u) => format!(
                " [{f} of them forced: `no_act` on a run that left nothing to act on; {u} \
                 unclassified: an act store could not be read]"
            ),
        },
        s.surprises,
        s.clean_surprises,
        match s.hit_rate {
            Some(r) => format!(
                "hit rate {:.0}% over the {} that could miss",
                r * 100.0,
                s.could_miss()
            ),
            // The reason the rate is withheld, not a claim that nothing
            // could miss: a surprise beside it did (review of #377).
            None if s.forced_unknown > 0 => format!(
                "no rate: {} hit(s) could not be classified",
                s.forced_unknown
            ),
            None if s.scored > 0 => "no rate: none could miss".into(),
            None => "no rate".into(),
        },
        s.pending,
        s.resolved_unwritten,
        s.unknown,
        s.board_not_read,
        if s.skipped > 0 {
            format!(" · {} unreadable score line(s)", s.skipped)
        } else {
            String::new()
        } + &if s.appraisals_unreadable > 0 {
            format!(
                " · {} unreadable appraisal line(s), so these are floors",
                s.appraisals_unreadable
            )
        } else {
            String::new()
        } + &backfilled
            + &not_asked
    )
}

/// The sessions `--backfill-appraisals` appraises: those whose clean steer
/// or denial row 2e-1 excludes only for want of an appraisal
/// (`lesson_source::backfill_targets`). The appraisal store is read through
/// its clean door with the sessions on record, as the pass reads it.
fn backfill_targets(store: &LearningStore) -> Result<std::collections::BTreeSet<String>> {
    let (reflections, torn_reflections) = store
        .reflexions_counting()
        .context("reading the reflections")?;
    let (clean, on_record) = match AppraisalStore::open_existing_default() {
        Some(s) => s
            .clean_with_sessions()
            .context("reading the text appraisals")?,
        None => Default::default(),
    };
    // A torn appraisal line hides its session from `on_record`, so the
    // session would look un-appraised and be appraised a second time — and
    // the store's own door skips the same line. Refused, not guessed
    // (review of #388).
    if clean.skipped > 0 {
        bail!(
            "{} appraisal line(s) could not be read, so a session they hold would look \
             un-appraised and be appraised twice — refusing to backfill until the store reads \
             whole",
            clean.skipped
        );
    }
    // A torn reflection line only hides a target: the list is a floor.
    if torn_reflections > 0 {
        eprintln!(
            "mecha: {torn_reflections} reflection line(s) could not be read — the sessions to \
             backfill below are a floor"
        );
    }
    let sources = mecha_core::lesson_source::Sources::new(&clean, on_record);
    Ok(mecha_core::lesson_source::backfill_targets(
        &sources,
        &reflections,
    ))
}

/// Take a background seat for `what`, waiting for one if all are held — a
/// nightly or a detached `session_end` hook can wait; nothing interactive
/// runs this. Shared with the persona memory writer.
/// The pool is a latency control, not a guard (`permit.rs`), so a pool that
/// cannot be read is said and the calls go ahead unseated.
pub(crate) async fn take_seat(what: &str) -> Option<mecha_core::permit::Held> {
    let pool = match super::tasks::permits() {
        Ok(pool) => pool,
        Err(e) => {
            eprintln!("mecha: the seat pool could not be opened ({e:#}); running {what} unseated");
            return None;
        }
    };
    let mut said: Option<std::time::Instant> = None;
    loop {
        match pool.take(what) {
            Ok(Ok(held)) => return Some(held),
            Ok(Err(holders)) => {
                if said.is_none_or(|at| at.elapsed() >= std::time::Duration::from_secs(300)) {
                    said = Some(std::time::Instant::now());
                    eprintln!(
                        "mecha: all {} background model seat(s) are held ({}); waiting",
                        pool.capacity(),
                        holders
                            .iter()
                            .map(|p| p.what.as_deref().unwrap_or("unnamed"))
                            .collect::<Vec<_>>()
                            .join(", ")
                    );
                }
                tokio::time::sleep(std::time::Duration::from_secs(5)).await;
            }
            Err(e) => {
                eprintln!("mecha: a seat could not be taken ({e:#}); running {what} unseated");
                return None;
            }
        }
    }
}

/// What the appraisal leg did this run (row 2a-2), for the closing line.
#[derive(Default)]
struct AppraisalTally {
    written_clean: usize,
    written_not_clean: usize,
    already: usize,
    /// Replies that stored nothing, by why.
    malformed: std::collections::BTreeMap<String, usize>,
    /// The provider failed on the follow-up, or the store could not be
    /// read or written — or, in a backfill, the episode call it rides on
    /// failed, which leaves no appraisal to write.
    failed: usize,
    /// Wall-clock seconds of a seat the follow-up calls added, and the
    /// prompt tokens they sent and read from the server's cache.
    seconds: f64,
    /// Follow-up calls the provider answered — every one paid for, whatever
    /// became of its reply.
    calls: usize,
    prompt_tokens: u64,
    cached_tokens: u64,
}

impl AppraisalTally {
    fn line(&self) -> String {
        let malformed: usize = self.malformed.values().sum();
        let calls = self.calls;
        let why: Vec<String> = self
            .malformed
            .iter()
            .map(|(k, n)| format!("{k} {n}"))
            .collect();
        format!(
            "appraised {} session(s) ({} clean, {} not clean — the owner's alone) · {} already on \
             record · {} malformed, nothing stored{} · {} failed · {:.1}s of a seat over {} \
             follow-up call(s), {} of {} prompt token(s) from the server's cache",
            self.written_clean + self.written_not_clean,
            self.written_clean,
            self.written_not_clean,
            self.already,
            malformed,
            if why.is_empty() {
                String::new()
            } else {
                format!(" ({})", why.join(", "))
            },
            self.failed,
            self.seconds,
            calls,
            self.cached_tokens,
            self.prompt_tokens,
        )
    }
}

/// The per-session facts the appraisal leg needs from the run's loop.
struct AppraisalContext<'a> {
    session_id: &'a str,
    created_at: String,
    charter: Option<&'a mecha_core::charter::Charter>,
    charter_unreadable: bool,
    known: &'a distill::KnownPointers,
    /// `--backfill-appraisals`: the row predicts nothing and is stamped
    /// `backfilled`, and only appraisals of sessions that had ended by this
    /// one's end are shown as earlier ones.
    backfill: bool,
}

/// The appraisal leg's stores, opened once per run.
struct Appraiser {
    /// `Err` when the store cannot be opened: every session this run is
    /// counted as failed, and the episode leg is untouched.
    store: std::result::Result<AppraisalStore, String>,
    stores: mecha_core::appraisal::Stores,
    comparisons: std::result::Result<Vec<mecha_core::comparison::Comparison>, String>,
    /// The memory store's copy of each appraisal written (SITUATED-
    /// APPRAISAL-DESIGN §8, ruling 1). `None` where this home has no
    /// store; the file is the record either way, and a copy that fails is
    /// said and never stops the write it follows.
    #[cfg(feature = "memory-prototype")]
    memory: Option<mecha_core::memory_session::SessionMemory>,
}

/// The home's memory store, for the appraisals' copy: `None` when the home
/// has none; one that is there and cannot be opened is said.
#[cfg(feature = "memory-prototype")]
fn appraisal_memory() -> Option<mecha_core::memory_session::SessionMemory> {
    let home = mecha_core::work::mecha_home().ok()?;
    match mecha_core::memory_session::store_for_appraisals(&home) {
        Ok(memory) => memory,
        Err(e) => {
            eprintln!(
                "mecha: the memory store could not be opened ({e:#}); appraisals are written \
                 to the file alone"
            );
            None
        }
    }
}

impl Appraiser {
    fn open() -> Appraiser {
        let store = AppraisalStore::open_default().map_err(|e| format!("{e:#}"));
        if let Err(e) = &store {
            eprintln!("mecha: the appraisal store could not be opened ({e}); appraising nothing");
        }
        let comparisons = match mecha_core::comparison::ComparisonStore::open_existing_default() {
            None => Ok(Vec::new()),
            Some(s) => match s.comparisons_counting() {
                Ok((rows, 0)) => Ok(rows),
                Ok((_, skipped)) => Err(format!("{skipped} line(s) could not be read")),
                Err(e) => Err(format!("{e:#}")),
            },
        };
        Appraiser {
            store,
            stores: mecha_core::appraisal::Stores::load(),
            comparisons,
            #[cfg(feature = "memory-prototype")]
            memory: appraisal_memory(),
        }
    }

    /// Appraise one session on the episode call's conversation and record
    /// it through the store's one door. Every outcome is counted; nothing
    /// here can stop the episode leg.
    #[allow(clippy::too_many_arguments)]
    async fn appraise(
        &self,
        distiller: &Distiller,
        turn: &distill::EpisodeTurn,
        transcript: &mecha_core::session::Transcript,
        evidence: &SessionEvidence,
        cx: AppraisalContext<'_>,
        tally: &mut AppraisalTally,
    ) {
        let id = cx.session_id;
        let store = match &self.store {
            Ok(store) => store,
            Err(_) => {
                tally.failed += 1;
                return;
            }
        };
        // One appraisal per session: asked before the model call the door
        // would refuse. A store that cannot answer is a failure, not "none".
        match store.on_record(evidence.session_id()) {
            Ok(Some(_)) => {
                tally.already += 1;
                return;
            }
            Ok(None) => {}
            Err(e) => {
                eprintln!("· {id} — appraisal: the store could not be read ({e:#})");
                tally.failed += 1;
                return;
            }
        }
        let drafts = self.stores.drafts_of(id);
        let signed = mecha_core::appraisal::for_transcript(
            transcript,
            id,
            cx.created_at,
            self.stores.records(&drafts),
            None,
        )
        .map(|built| built.appraisal);
        let (brief, homeostat) = distill::AppraisalInputs::situation_of(transcript);
        let comparisons: Vec<&mecha_core::comparison::Comparison> = self
            .comparisons
            .as_ref()
            .map(|rows| {
                rows.iter()
                    .filter(|c| c.pointers.session_id == id)
                    .collect()
            })
            .unwrap_or_default();
        // Past appraisals through the clean door only: a tainted one has no
        // way into another session's input.
        let clean = store.clean();
        // A backfill appraises a session older than most on record: only
        // appraisals of sessions that had ended by its end are *earlier*
        // ones, chosen before the newest are taken (review of #388).
        let past = clean
            .as_ref()
            .map(|read| {
                if cx.backfill {
                    read.same_situation_and_goal_ended_by(
                        evidence,
                        evidence.ended_at(),
                        mecha_core::appraisal_store::PAST_SHOWN,
                    )
                } else {
                    read.same_situation_and_goal(evidence, mecha_core::appraisal_store::PAST_SHOWN)
                }
            })
            .unwrap_or_default();
        let appraisal_inputs = distill::AppraisalInputs {
            evidence,
            charter: cx.charter,
            charter_unreadable: cx.charter_unreadable,
            brief,
            homeostat,
            drafts: &drafts,
            outbox_unreadable: self.stores.outbox_unreadable,
            signed: signed.as_ref(),
            comparisons: &comparisons,
            comparisons_unreadable: self.comparisons.is_err(),
            past: &past,
            past_unreadable: clean.is_err(),
            known: cx.known,
        };
        let inputs = distill::render_appraisal_inputs(&appraisal_inputs);
        // The list the appraiser was shown, for the store to count the
        // goals it was asked about and did not judge.
        let goals_asked = distill::appraisal_goals(&appraisal_inputs);
        // Ruling 1B: an output with nothing for the owner to act on, now or
        // through a task the run touched, is asked for no expected act. The
        // stores the scorer reads, read the same way, so an unreadable one
        // leaves the question asked.
        let withhold = mecha_core::appraisal_store::withholds_expectation(
            id,
            evidence.anchor(),
            &owner_acts(&self.stores),
            // Every message the run ever had, from the evidence's one read:
            // a task call compaction evicted still linked the session.
            evidence.touched_tasks(),
        );
        let answered = match distiller.appraise(turn, &inputs, withhold).await {
            Ok(a) => a,
            Err(e) => {
                eprintln!("· {id} — appraisal failed: {e:#}");
                tally.failed += 1;
                return;
            }
        };
        tally.calls += 1;
        tally.seconds += answered.elapsed.as_secs_f64();
        tally.prompt_tokens += answered.usage.total_input();
        tally.cached_tokens += answered.usage.cache_read_input_tokens;
        let draft = match answered.draft {
            Ok(mut d) => {
                d.goals_asked = goals_asked;
                if cx.backfill {
                    d.expected_act = None;
                    d.prediction = None;
                    d.backfilled = true;
                }
                d
            }
            Err(why) => {
                eprintln!(
                    "· {id} — appraisal reply unusable ({}); nothing stored",
                    why.wire()
                );
                *tally.malformed.entry(why.wire()).or_default() += 1;
                return;
            }
        };
        match store.record(evidence, draft, distiller.model(), cx.known) {
            Ok(Recorded::Written {
                clean,
                grounding,
                row: _row,
                ..
            }) => {
                if clean {
                    tally.written_clean += 1;
                } else {
                    tally.written_not_clean += 1;
                }
                // The record just sealed, written across whole. Not for a
                // session the owner has withdrawn: its row stays in the
                // file, marked, and no copy of it is made.
                #[cfg(feature = "memory-prototype")]
                if let Some(memory) = &self.memory {
                    let copied = match store.is_withdrawn(&_row.session_id) {
                        Ok(true) => Ok(()),
                        Ok(false) => memory.retain_appraisal(&_row),
                        Err(e) => Err(e),
                    };
                    if let Err(e) = copied {
                        eprintln!(
                            "· {id} — appraised, but the memory store's copy was not written \
                             ({e:#}); `mecha memory-session appraisals-backfill` writes it"
                        );
                    }
                }
                println!(
                    "· {id} — appraised ({}; {} of {} claim(s) grounded) in {:.1}s of a seat, {} \
                     of {} prompt token(s) from the server's cache (the episode call: {:.1}s, \
                     {} prompt token(s))",
                    if clean {
                        "clean"
                    } else {
                        "not clean: the owner's alone"
                    },
                    grounding.offered - grounding.dropped,
                    grounding.offered,
                    answered.elapsed.as_secs_f64(),
                    answered.usage.cache_read_input_tokens,
                    answered.usage.total_input(),
                    turn.elapsed.as_secs_f64(),
                    turn.usage.total_input(),
                );
            }
            Ok(Recorded::AlreadyOnRecord { .. }) => tally.already += 1,
            Ok(Recorded::Empty) => {
                *tally
                    .malformed
                    .entry("no_interpretation".into())
                    .or_default() += 1
            }
            Err(e) => {
                eprintln!("· {id} — the appraisal could not be recorded: {e:#}");
                tally.failed += 1;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mecha_core::appraisal_store::ScoreSummary;

    /// The readout's rate has three shapes, and the one that read "hit rate
    /// 100%" over four forced hits on the live store (#377) must not come
    /// back: forced hits are named, and a rate is printed only over the
    /// predictions that could have missed.
    #[test]
    fn the_expectations_line_names_forced_hits_and_rates_only_what_could_miss() {
        let base = ScoreSummary {
            appraisals: 7,
            with_expectation: 7,
            ..ScoreSummary::default()
        };

        let forced = expectations_line(&ScoreSummary {
            scored: 4,
            hits: 4,
            forced: 4,
            pending: 3,
            ..base.clone()
        });
        assert!(forced.contains("4 hit [4 of them forced"), "{forced}");
        assert!(forced.contains("no rate: none could miss"), "{forced}");
        assert!(
            !forced.contains('%'),
            "no percentage over forced hits: {forced}"
        );

        let rated = expectations_line(&ScoreSummary {
            scored: 3,
            hits: 2,
            forced: 1,
            surprises: 1,
            hit_rate: Some(0.5),
            ..base.clone()
        });
        assert!(rated.contains("1 of them forced"), "{rated}");
        assert!(
            rated.contains("hit rate 50% over the 2 that could miss"),
            "{rated}"
        );

        // An unreadable act store: the hits are named as unclassified, and
        // the withheld rate says why — never that nothing could miss, beside
        // a surprise that did.
        let blind = expectations_line(&ScoreSummary {
            scored: 5,
            hits: 4,
            forced_unknown: 4,
            surprises: 1,
            ..base.clone()
        });
        assert!(blind.contains("4 of them unclassified"), "{blind}");
        assert!(
            blind.contains("no rate: 4 hit(s) could not be classified"),
            "{blind}"
        );
        assert!(!blind.contains("none"), "{blind}");
        assert!(!blind.contains("could miss)"), "{blind}");

        // Ruling 1B: appraisals the harness asked for no expected act are
        // named, on either branch, never folded into "none carries one".
        let withheld = expectations_line(&ScoreSummary {
            appraisals: 3,
            with_expectation: 0,
            not_asked: 3,
            ..ScoreSummary::default()
        });
        assert!(
            withheld.contains("3 not asked: the output offered nothing to act on"),
            "{withheld}"
        );
        let beside = expectations_line(&ScoreSummary {
            not_asked: 2,
            ..base.clone()
        });
        assert!(beside.contains("2 not asked"), "{beside}");

        let none = expectations_line(&base);
        assert!(none.contains("0 scored of 7"), "{none}");
        assert!(none.contains("; no rate)"), "{none}");
        assert!(!none.contains("forced"), "{none}");
    }
}
