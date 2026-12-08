//! `mecha sessions programs`: the `code` programs the sessions recorded,
//! and with `--replay` each one run again from its record
//! (`mecha_core::tool::code::replay`). Read-only: no model, no tool, and
//! nothing a run does changes.

use anyhow::Result;
use mecha_core::session::{Session, SessionKind};
use mecha_core::tool::code::replay::{self, Verdict};
use std::collections::BTreeMap;
use std::path::Path;

/// The longest list printed as a table; past it the counts are printed and
/// the elision is said.
const ROWS_SHOWN: usize = 40;

/// One program's line of the report.
#[derive(serde::Serialize)]
struct Row {
    session: String,
    kind: String,
    call: String,
    lines: usize,
    reads: usize,
    is_error: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    verdict: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    unrecorded: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    unused: Option<usize>,
}

fn verdict_name(v: &Verdict) -> String {
    match v {
        Verdict::Reproduced => "reproduced".into(),
        Verdict::ReproducedToTheCut => "reproduced-to-the-cut".into(),
        Verdict::Diverged => "diverged".into(),
        Verdict::NotReplayable(why) => format!("not-replayable:{}", why.as_str()),
    }
}

#[cfg(feature = "memory-prototype")]
fn kept_functions() -> Option<Vec<mecha_core::tool::library::Function>> {
    let read = mecha_core::work::mecha_home()
        .and_then(|home| mecha_core::memory_home::library_functions(&home));
    match read {
        Ok(functions) => Some(functions),
        Err(e) => {
            eprintln!(
                "mecha: the code library could not be read, so programs that ran after its functions are not replayed: {e:#}"
            );
            None
        }
    }
}

/// A build without memory holds no library, and no run it made carried one.
#[cfg(not(feature = "memory-prototype"))]
fn kept_functions() -> Option<Vec<mecha_core::tool::library::Function>> {
    None
}

/// Every tool the session's runs were offered, over all its `config`
/// records: a resumed session's later programs ran under a later list.
pub(crate) fn offered(path: &Path) -> Vec<String> {
    let mut names: Vec<String> = Session::run_configs(path)
        .unwrap_or_default()
        .into_iter()
        .flat_map(|c| c.tools)
        .collect();
    names.sort();
    names.dedup();
    names
}

/// What the replay's verdicts say, per kind, and how many of the programs
/// that reproduced did so without their record answering every call or
/// with recorded calls left over: a `reproduced` that refused a call the
/// original made is not the same finding as one that used its whole record.
fn summarise(rows: &[Row]) -> Vec<String> {
    let mut by: BTreeMap<(&str, &str), usize> = BTreeMap::new();
    for r in rows {
        *by.entry((r.kind.as_str(), r.verdict.as_deref().unwrap_or("-")))
            .or_default() += 1;
    }
    let mut lines: Vec<String> = by
        .into_iter()
        .map(|((kind, verdict), n)| format!("  {kind:10} {verdict:32} {n}"))
        .collect();
    let count = |f: fn(&Row) -> usize| rows.iter().filter(|r| f(r) > 0).count();
    lines.push(format!(
        "  {} made a call their record did not hold next; {} left recorded calls unused",
        count(|r| r.unrecorded.unwrap_or(0)),
        count(|r| r.unused.unwrap_or(0)),
    ));
    lines
}

#[allow(clippy::too_many_arguments)]
pub async fn execute(
    dir: &Path,
    id: Option<String>,
    kind: Option<SessionKind>,
    include_tests: bool,
    include_driven: bool,
    do_replay: bool,
    show: bool,
    json: bool,
) -> Result<()> {
    let only = match &id {
        Some(prefix) => Some(Session::find(dir, prefix)?),
        None => None,
    };
    let (listed, mut unreadable) = Session::list_counting(dir)?;
    let interpreter = if do_replay {
        let cfg = mecha_core::config::Config::load_global()?;
        // A replay runs programs, which is what the switch is off for: the
        // same two questions `setup.rs` asks before it registers `code`.
        use mecha_core::feature::{self, Feature};
        if !feature::switched_on(&cfg, Feature::Code) {
            anyhow::bail!(
                "`code` is not switched on in [features], so no program is run (`{}`)",
                feature::enable_command(&cfg, Feature::Code)
            );
        }
        if !cfg.tools.registers(mecha_core::tool::code::NAME) {
            anyhow::bail!("`code` is turned off in [tools], so no program is run");
        }
        let home = mecha_core::work::mecha_home()?;
        Some(mecha_core::interpreter::for_runs(&cfg.sandbox, &home).await?)
    } else {
        None
    };
    // Every kept library function, read once for a replay. A store that
    // cannot be read is said, and the programs that need it are not run.
    let library: Option<Vec<mecha_core::tool::library::Function>> =
        if do_replay { kept_functions() } else { None };

    let scan = mecha_core::runlog::Scan {
        kind,
        include_tests,
        include_driven,
        ..Default::default()
    };
    // Sessions left out by kind: tests, experiments, driven.
    let mut hidden = (0usize, 0usize, 0usize);
    let mut rows = Vec::new();
    for (meta, path) in listed {
        if only.as_ref().is_some_and(|p| *p != path) {
            continue;
        }
        // The corpus's own admission, so a session the owner withdrew with
        // `sessions mark`, a test and another agent's driven run are left
        // out here as they are everywhere, and counted. One named session
        // is read whatever its kind.
        if only.is_none() {
            hidden.0 += usize::from(scan.hides_test(&meta));
            hidden.1 += usize::from(scan.hides_experiment(&meta));
            hidden.2 += usize::from(scan.hides_driven(&meta));
            if !scan.admits(&meta) {
                continue;
            }
        }
        let Ok(transcript) = std::fs::read_to_string(&path) else {
            // Listed, and its body cannot be read: a finding, not no programs.
            unreadable += 1;
            continue;
        };
        if !transcript.contains(r#""name":"code""#) {
            continue;
        }
        let messages = Session::messages_ever(&transcript);
        // The bytes are read, and checked against their hashes, only for a
        // replay: the list needs the calls alone.
        let reads = if do_replay {
            mecha_core::tool::code::record::ever(&transcript, &meta.id)
        } else {
            Session::programs_ever(&transcript)
        };
        let programs = replay::stored(&messages, &reads);
        if programs.is_empty() {
            continue;
        }
        let tools = offered(&path);
        let reach = replay::reach(&reads, tools.iter().map(String::as_str));
        // The library functions the session's runs carried ran ahead of
        // each program, as `sessions consolidate` replays them. `None`
        // when one is gone or the store could not be read.
        // The session's last run stands for all of it, as its offer record
        // does: a stored program names no run, so one written before a
        // resume under another snapshot runs after the later definitions
        // and may read as diverged.
        let prelude = match Session::run_configs(&path)
            .unwrap_or_default()
            .into_iter()
            .rev()
            .find_map(|c| c.library)
        {
            None => Some(String::new()),
            Some(carried) => library.as_ref().and_then(|kept| carried.prelude(kept)),
        };
        for program in programs {
            let mut row = Row {
                session: meta.id.clone(),
                kind: meta.kind.map_or("unknown", SessionKind::as_str).to_string(),
                call: program.call.clone(),
                lines: program.source.lines().count(),
                reads: program.reads.len(),
                is_error: program.is_error,
                verdict: None,
                unrecorded: None,
                unused: None,
            };
            if let Some(interpreter) = &interpreter {
                let r = match &prelude {
                    Some(prelude) => {
                        let ran = replay::Stored {
                            source: format!("{prelude}{}", program.source),
                            ..program.clone()
                        };
                        replay::replay(&ran, &reach, interpreter.clone()).await
                    }
                    None => replay::Replay {
                        verdict: Verdict::NotReplayable(replay::Why::LibraryGone),
                        printed: String::new(),
                        unrecorded: 0,
                        unused: program.reads.len(),
                    },
                };
                if show && r.verdict == Verdict::Diverged {
                    println!(
                        "--- {} {}\n--- recorded\n{}\n--- replayed\n{}",
                        meta.id, program.call, program.printed, r.printed
                    );
                }
                row.verdict = Some(verdict_name(&r.verdict));
                row.unrecorded = Some(r.unrecorded);
                row.unused = Some(r.unused);
            }
            rows.push(row);
        }
    }

    if json {
        // An object, as `stats --json` is: a reader of this mode must see a
        // session that could not be read, which is not zero programs.
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "rows": rows,
                "sessions_unreadable": unreadable,
                "hidden_tests": hidden.0,
                "hidden_experiments": hidden.1,
                "hidden_driven": hidden.2,
            }))?
        );
        return Ok(());
    }
    let listed_rows = id.is_some() || rows.len() <= ROWS_SHOWN;
    if !listed_rows {
        println!(
            "{} rows not shown: name a session, or pass --json for every row",
            rows.len()
        );
    }
    if listed_rows {
        for r in &rows {
            let stray = match (r.unrecorded.unwrap_or(0), r.unused.unwrap_or(0)) {
                (0, 0) => String::new(),
                (a, b) => format!("  ({a} calls not in the record, {b} recorded calls unused)"),
            };
            println!(
                "{}  {:8}  {:>4} lines  {:>4} reads  {}{}{stray}",
                r.session,
                r.kind,
                r.lines,
                r.reads,
                if r.is_error { "error" } else { "ok   " },
                r.verdict
                    .as_ref()
                    .map(|v| format!("  {v}"))
                    .unwrap_or_default(),
            );
        }
    }
    let sessions: std::collections::BTreeSet<&str> =
        rows.iter().map(|r| r.session.as_str()).collect();
    println!(
        "{} programs in {} sessions, {} with a read on record",
        rows.len(),
        sessions.len(),
        rows.iter().filter(|r| r.reads > 0).count()
    );
    if unreadable > 0 {
        eprintln!("mecha: {unreadable} session files could not be read and are not counted");
    }
    if hidden != (0, 0, 0) {
        println!(
            "left out by kind: {} test, {} experiment, {} driven sessions \
             (--include-tests, --include-driven, or --kind)",
            hidden.0, hidden.1, hidden.2
        );
    }
    if do_replay {
        for line in summarise(&rows) {
            println!("{line}");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(verdict: &str, unrecorded: usize, unused: usize) -> Row {
        Row {
            session: "s".into(),
            kind: "web".into(),
            call: "c".into(),
            lines: 1,
            reads: 0,
            is_error: false,
            verdict: Some(verdict.into()),
            unrecorded: Some(unrecorded),
            unused: Some(unused),
        }
    }

    /// A program that reproduced while refusing a call, or with recorded
    /// calls left over, is counted apart: the verdict alone does not say it.
    #[test]
    fn the_summary_counts_replays_that_did_not_use_their_whole_record() {
        let rows = [
            row("reproduced", 0, 0),
            row("reproduced", 1, 2),
            row("diverged", 0, 1),
        ];
        let lines = summarise(&rows);
        assert!(lines
            .iter()
            .any(|l| l.contains("reproduced") && l.trim_end().ends_with('2')));
        assert!(lines
            .iter()
            .any(|l| l.contains("diverged") && l.trim_end().ends_with('1')));
        assert_eq!(
            lines.last().unwrap().trim(),
            "1 made a call their record did not hold next; 2 left recorded calls unused"
        );
    }
}
