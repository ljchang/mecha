//! `mecha sessions consolidate`: one round of the code library's
//! consolidation over the programs the sessions recorded
//! (`mecha_core::tool::library::consolidate`).
//!
//! This file is the two things the round asks for and where its result
//! goes: the model (a quarantined pass on the configured provider), the
//! check (`code::replay` against each program's own record), and the home
//! store. A program enters the corpus only if it replays whole from its
//! record today, so a rewrite is compared with something that still holds.

use anyhow::{Context, Result};
use async_trait::async_trait;
use mecha_core::interpreter::Interpreter;
use mecha_core::learning::{classify_origin, Origin};
use mecha_core::memory_session::SessionMemory;
use mecha_core::message::StopReason;
use mecha_core::provider::Provider;
use mecha_core::quarantine::QuarantinedPass;
use mecha_core::session::{Session, SessionKind};
use mecha_core::tool::code::replay::{self, Stored, Verdict};
use mecha_core::tool::library::consolidate::{self, Check, Limits, Model, Program};
use mecha_core::tool::library::{fold, offer_of, unkept, Offer, Ran};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub struct Options {
    pub kind: Option<SessionKind>,
    pub include_tests: bool,
    pub include_driven: bool,
    pub request: Option<PathBuf>,
    pub rewrites: usize,
    pub dry_run: bool,
    pub json: bool,
}

struct Asked {
    provider: Arc<dyn Provider>,
    model: String,
}

#[async_trait]
impl Model for Asked {
    fn name(&self) -> &str {
        &self.model
    }
    async fn ask(&self, system: &str, user: &str) -> Result<String> {
        let request = QuarantinedPass::new(&self.model, mecha_core::provider::LOCAL_MAX_TOKENS)
            .system(system)
            .ask(user);
        let response = self.provider.complete(&request, None).await?;
        // A refusal and a cut-off reply both arrive as a success; neither
        // is a program.
        anyhow::ensure!(
            response.stop_reason == StopReason::EndTurn,
            "the model's reply ended as {:?}",
            response.stop_reason
        );
        Ok(response.message.text())
    }
}

/// One corpus program's record, and how its own replay used it.
struct Recorded {
    stored: Stored,
    reach: BTreeSet<String>,
    unused: usize,
}

struct Replayed {
    interpreter: Arc<dyn Interpreter>,
    programs: BTreeMap<(String, String), Recorded>,
    checked: std::sync::atomic::AtomicUsize,
}

#[async_trait]
impl Check for Replayed {
    async fn reproduces(&self, program: &Program, source: &str) -> bool {
        let Some(recorded) = self
            .programs
            .get(&(program.session.clone(), program.call.clone()))
        else {
            return false;
        };
        let rewritten = Stored {
            source: source.to_string(),
            ..recorded.stored.clone()
        };
        let r = replay::replay(&rewritten, &recorded.reach, self.interpreter.clone()).await;
        let same =
            r.verdict == Verdict::Reproduced && r.unrecorded == 0 && r.unused == recorded.unused;
        // One line a checked rewrite: a round is many model calls, and a
        // silent one cannot be told from a stuck one.
        let n = self
            .checked
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            + 1;
        eprintln!(
            "  rewrite {n} checked: {} {} {}",
            program.session,
            program.call,
            if same { "reproduces" } else { "changed" }
        );
        same
    }
}

fn tier_lines(report: &consolidate::Report) -> Vec<String> {
    [("clean", &report.clean), ("outside", &report.outside)]
        .into_iter()
        .filter_map(|(tier, counts)| {
            let counts = counts.as_ref()?;
            Some(format!(
                "{tier} helpers proposed {}, tried {}, admitted {}",
                counts.proposed, counts.tried, counts.admitted
            ))
        })
        .collect()
}

fn tier_counts(report: &consolidate::Report) -> serde_json::Value {
    serde_json::json!({"clean": report.clean, "outside": report.outside})
}

pub async fn execute(global: &crate::GlobalOpts, dir: &Path, options: Options) -> Result<()> {
    let cfg = mecha_core::config::Config::load_global()?;
    use mecha_core::feature::{self, Feature};
    if !feature::switched_on(&cfg, Feature::Code) {
        anyhow::bail!(
            "`code` is not switched on in [features], so no program is run (`{}`)",
            feature::enable_command(&cfg, Feature::Code)
        );
    }
    let home = mecha_core::work::mecha_home()?;
    let request = match &options.request {
        Some(path) => SessionMemory::load_request(&std::path::absolute(path)?)?,
        None => mecha_core::memory_home::request(&home)?,
    };
    let memory = SessionMemory::open_for_recovery(&request)
        .context("the store the library is kept in could not be opened")?;
    let kept = memory.library_kept()?;
    let library = fold(kept.clone());
    // What a recorded program is run again after, and counted against:
    // the functions `fold` let through, never a raw record.
    let functions = library.functions();
    let interpreter = mecha_core::interpreter::for_runs(&cfg.sandbox, &home).await?;

    // The corpus: every admitted session's programs that ran, and that
    // replay whole from their record today.
    let scan = mecha_core::runlog::Scan {
        kind: options.kind,
        include_tests: options.include_tests,
        include_driven: options.include_driven,
        ..Default::default()
    };
    let (listed, unreadable) = Session::list_counting(dir)?;
    let mut corpus = Vec::new();
    let mut check = Replayed {
        interpreter: interpreter.clone(),
        programs: BTreeMap::new(),
        checked: Default::default(),
    };
    let mut host = consolidate::Host::default();
    let (mut seen, mut not_replayed) = (0usize, 0usize);
    let mut offers: Vec<Offer> = Vec::new();
    for (meta, path) in listed {
        if !scan.admits(&meta) {
            continue;
        }
        let Ok(transcript) = std::fs::read_to_string(&path) else {
            continue;
        };
        // What the session's runs carried of the library, the last run
        // standing for the session as its offer record does.
        let carried = Session::run_configs(&path)
            .unwrap_or_default()
            .into_iter()
            .rev()
            .find_map(|c| c.library);
        if !transcript.contains(r#""name":"code""#) {
            continue;
        }
        // Its programs ran after the functions it carried; one that is
        // gone leaves them unable to run again as they ran.
        let offering = match &carried {
            Some(c) => c.offering(&library),
            None => Some(Default::default()),
        };
        let messages = Session::messages_ever(&transcript);
        let reads = mecha_core::tool::code::record::ever(&transcript, &meta.id);
        let tools = super::programs::offered(&path);
        host.offered.extend(tools.iter().cloned());
        let reach = replay::reach(&reads, tools.iter().map(String::as_str));
        host.reads.extend(reach.iter().cloned());
        // Each program is judged by the run it was written in
        // (`Session::taint_of_calls`): one written before outside content
        // arrived was written by a model that had read none, and its text
        // is as clean as a clean session's. Unknown is untrusted.
        let written_under = Session::taint_of_calls(&transcript);
        let programs = replay::stored(&messages, &reads);
        // The session's offer, counted from what it carried and ran
        // (`library::offer_of`).
        let ran: Vec<Ran<'_>> = programs
            .iter()
            .map(|p| Ran {
                source: &p.source,
                is_error: p.is_error,
            })
            .collect();
        offers.extend(offer_of(
            &meta.id,
            carried.as_ref(),
            &ran,
            &functions,
            &kept.offers,
            || memory.episode_judged(&meta.id).ok().flatten(),
        ));
        for mut stored in programs {
            seen += 1;
            if stored.is_error {
                continue;
            }
            let Some(offering) = &offering else {
                not_replayed += 1;
                continue;
            };
            // Carried on the record, so a rewrite of it is checked after
            // the same definitions.
            stored.library = Some(offering.clone());
            let own = replay::replay(&stored, &reach, interpreter.clone()).await;
            if own.verdict != Verdict::Reproduced || own.unrecorded != 0 {
                not_replayed += 1;
                continue;
            }
            corpus.push(Program {
                session: meta.id.clone(),
                call: stored.call.clone(),
                origin: classify_origin(written_under.get(&stored.call).copied().flatten()),
                source: stored.source.clone(),
            });
            check.programs.insert(
                (meta.id.clone(), stored.call.clone()),
                Recorded {
                    stored,
                    reach: reach.clone(),
                    unused: own.unused,
                },
            );
        }
    }
    let clean = corpus.iter().filter(|p| p.origin == Origin::Clean).count();
    let sessions: BTreeSet<&str> = corpus.iter().map(|p| p.session.as_str()).collect();
    eprintln!(
        "{} programs recorded; {} ran and replay whole today, in {} sessions, {} of them written in a clean run",
        seen,
        corpus.len(),
        sessions.len(),
        clean
    );
    if unreadable > 0 {
        eprintln!("mecha: {unreadable} session files could not be read and are not counted");
    }

    let (provider_name, provider_cfg) = cfg.provider(global.provider.as_deref())?;
    let model = global
        .model
        .clone()
        .or_else(|| provider_cfg.model.clone())
        .context("no model is named for the provider")?;
    let asked = Asked {
        provider: mecha_core::provider::build(provider_cfg)?.into(),
        model,
    };
    // The seats are llama-server's: a provider elsewhere holds none.
    let _seat = match provider_cfg.kind == "local" {
        true => super::distill::take_seat("library consolidation").await,
        false => None,
    };
    eprintln!("asking {} ({provider_name})", asked.model);
    let limits = Limits {
        rewrites: options.rewrites,
        ..Limits::default()
    };
    let round = consolidate::round(&corpus, &library, &asked, &check, &host, &limits).await?;

    // The offers, counted from the transcripts: what each session carried
    // and which of it its programs called. Kept only where the store does
    // not already say the same.
    let offers = unkept(offers, &kept.offers);
    if !options.dry_run {
        for offer in &offers {
            memory.retain_library_offer(offer)?;
        }
        // What a proposer was shown is kept for the functions that stand
        // on it, and only those records: a pass that admitted nothing has
        // nothing to hold its sample for, and keeping it would add a
        // revision of each record every round.
        let stood_on: BTreeSet<&String> = round.functions.iter().flat_map(|f| &f.shown).collect();
        for shown in round.shown.iter().filter(|s| stood_on.contains(&s.key())) {
            memory.retain_shown(shown)?;
        }
        for support in &round.supports {
            memory.retain_support(support)?;
        }
        for function in &round.functions {
            memory.retain_function(function)?;
        }
        for name in &round.names {
            memory.retain_name(name)?;
        }
        if let Some(snapshot) = &round.snapshot {
            memory.retain_snapshot(snapshot)?;
        }
    }

    // Each admitted function's tier as a reader will derive it: the same
    // fold, over what was kept and what this round adds.
    let tiers: BTreeMap<String, &'static str> = {
        let mut after = kept.clone();
        after.shown.extend(round.shown.iter().cloned());
        after.supports.extend(round.supports.iter().cloned());
        after.functions.extend(round.functions.iter().cloned());
        fold(after)
            .entries
            .iter()
            .map(|e| (e.function.id.clone(), e.tier.word()))
            .collect()
    };
    let r = &round.report;
    if options.json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "programs_recorded": seen,
                "programs_not_replayed": not_replayed,
                "corpus": corpus.len(),
                "clean": clean,
                "shown": r.shown,
                "available": r.available,
                "tiers": tier_counts(r),
                "proposed": r.proposed,
                "refused": r.refused.iter().map(|(n, why)| serde_json::json!({"name": n, "why": format!("{why:?}")})).collect::<Vec<_>>(),
                "rewrites": r.rewrites,
                "stood": r.stood,
                "changed": r.changed,
                "no_program": r.no_program,
                "no_call": r.no_call,
                "redefined": r.redefined,
                "tried": r.tried.iter().map(|h| serde_json::json!({"name": h.name, "source": h.source})).collect::<Vec<_>>(),
                "unsupported": r.unsupported,
                "admitted": round.functions.iter().zip(&round.names).map(|(f, n)| serde_json::json!({
                    "id": f.id, "name": n.name, "gloss": n.gloss, "source": f.source, "tools": f.tools,
                    "tier": tiers.get(&f.id),
                    "support": round.supports.iter().filter(|s| s.function == f.id).count(),
                })).collect::<Vec<_>>(),
                "snapshot": round.snapshot,
                "offers": offers.len(),
                "kept": !options.dry_run,
            }))?
        );
        return Ok(());
    }
    let passes = tier_lines(r);
    if passes.is_empty() {
        // Nothing happened is said, and told from nothing admitted.
        println!(
            "no proposal pass ran: {} programs to show, and a pass needs {}",
            r.available, limits.programs
        );
    }
    for line in passes {
        println!("{line}");
    }
    for (name, why) in &r.refused {
        println!("  not tried: {name} ({why:?})");
    }
    println!(
        "{} rewrites asked: {} call a function and reproduce, {} call one and do not; \
         {} call none, {} redefine one, {} replies held no program",
        r.rewrites, r.stood, r.changed, r.no_call, r.redefined, r.no_program
    );
    for (function, name) in round.functions.iter().zip(&round.names) {
        let supports: Vec<_> = round
            .supports
            .iter()
            .filter(|s| s.function == function.id)
            .collect();
        let sessions: BTreeSet<&str> = supports.iter().map(|s| s.session.as_str()).collect();
        let reads = match function.tools.is_empty() {
            true => String::new(),
            false => format!(
                ", reads through {}",
                function
                    .tools
                    .iter()
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(" and ")
            ),
        };
        println!(
            "  admitted, {}: {} ({} programs, {} sessions{reads}): {}",
            tiers.get(&function.id).copied().unwrap_or("tier unknown"),
            name.name,
            supports.len(),
            sessions.len(),
            name.gloss
        );
    }
    for name in &r.unsupported {
        println!("  not admitted: {name} (insufficient support or a missing dependency)");
    }
    if !offers.is_empty() {
        println!(
            "{} sessions' offers of the library counted{}",
            offers.len(),
            if options.dry_run { " (not kept)" } else { "" }
        );
    }
    match (&round.snapshot, options.dry_run) {
        (Some(s), false) => println!("snapshot {} written: {} functions", s.n, s.functions.len()),
        (Some(s), true) => println!(
            "dry run: snapshot {} would hold {} functions; nothing was kept",
            s.n,
            s.functions.len()
        ),
        (None, _) => println!("nothing admitted; the library is as it was"),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tier_reports_distinguish_a_skipped_pass_from_no_admissions() {
        let mut report = consolidate::Report {
            outside: Some(consolidate::Counts {
                proposed: 3,
                tried: 2,
                admitted: 0,
            }),
            ..Default::default()
        };
        assert_eq!(
            tier_lines(&report),
            ["outside helpers proposed 3, tried 2, admitted 0"]
        );
        assert_eq!(
            tier_counts(&report),
            serde_json::json!({
                "clean": null, "outside": {"proposed": 3, "tried": 2, "admitted": 0}
            })
        );
        report.clean = Some(consolidate::Counts {
            proposed: 2,
            tried: 1,
            admitted: 1,
        });
        assert_eq!(
            tier_lines(&report)[0],
            "clean helpers proposed 2, tried 1, admitted 1"
        );
        assert_eq!(tier_counts(&report)["clean"]["admitted"], 1);
    }
}
