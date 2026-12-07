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

/// The session's own tool list, from its `config` record: names only.
fn offered(transcript: &str) -> Vec<String> {
    transcript
        .lines()
        .find(|l| l.contains(r#""record":"config""#))
        .and_then(|l| serde_json::from_str::<serde_json::Value>(l).ok())
        .and_then(|v| v.get("tools").and_then(|t| t.as_array()).cloned())
        .unwrap_or_default()
        .into_iter()
        .filter_map(|t| t.as_str().map(str::to_string))
        .collect()
}

pub async fn execute(
    dir: &Path,
    id: Option<String>,
    kind: Option<SessionKind>,
    include_tests: bool,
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

    let mut rows = Vec::new();
    for (meta, path) in listed {
        if only.as_ref().is_some_and(|p| *p != path) {
            continue;
        }
        if only.is_none() {
            match (kind, meta.kind) {
                (Some(want), got) if got != Some(want) => continue,
                (None, Some(SessionKind::Test)) if !include_tests => continue,
                _ => {}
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
        let tools = offered(&transcript);
        let reach = replay::reach(&reads, tools.iter().map(String::as_str));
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
                let r = replay::replay(&program, &reach, interpreter.clone()).await;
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
            println!(
                "{}  {:8}  {:>4} lines  {:>4} reads  {}{}",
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
    if do_replay {
        // Per kind, so a rate is never read across surfaces that differ.
        let mut by: BTreeMap<(&str, &str), usize> = BTreeMap::new();
        for r in &rows {
            *by.entry((r.kind.as_str(), r.verdict.as_deref().unwrap_or("-")))
                .or_default() += 1;
        }
        for ((kind, verdict), n) in by {
            println!("  {kind:10} {verdict:32} {n}");
        }
    }
    Ok(())
}
