//! Text and JSON views of the same call report.

use super::{pct, CorpusArgs};
use anyhow::Result;
use mecha_core::call_report::{CallCounts, CallReport, Cell, Signals};
use std::path::Path;

pub(super) fn show(dir: &Path, args: CorpusArgs) -> Result<()> {
    let store = mecha_core::appraisal_store::AppraisalStore::open_existing_default();
    let report = CallReport::scan_with_store(dir, &args.scan()?, store.as_ref())?;
    if args.json {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        print_report(&report);
    }
    Ok(())
}

fn print_report(r: &CallReport) {
    println!(
        "Sessions read {} · {} recorded before call records (or no rows retained) · unreadable {}",
        r.sessions_read, r.sessions_without_call_records, r.unreadable_sessions
    );
    println!(
        "Excluded sessions    test {} · driven {} · experiment {}",
        r.hidden_tests, r.hidden_driven, r.hidden_experiments
    );
    println!(
        "Runs with call records {} · call rows read {} · unreadable lines {} (known calls {})",
        r.runs.all.runs, r.rows_read, r.unreadable_rows, r.unreadable_call_rows
    );

    println!("\nExpected success by issuer and effect (n = call rows)");
    for (issuer, calls) in [("Model", &r.model), ("Harness", &r.harness)] {
        print_counts(issuer, &calls.total);
        for (effect, counts) in &calls.by_effect {
            print_counts(&format!("  {effect}"), counts);
        }
    }

    let p = &r.plan;
    println!("\nPlan steps with retained feedback {}", p.steps);
    if p.steps > 0 {
        println!(
            "  expectation or check {}/{} · expectation {} · call forecast {} · check {}",
            p.expectation_or_check, p.steps, p.expectations, p.forecasts, p.checks
        );
        println!(
            "  forecast misses {}/{} measured · failed checks {}/{} run",
            p.forecast_misses, p.measurable_forecasts, p.failed_checks, p.checks_run
        );
    }
    println!("Steps without feedback are missing. Text expectations have no recorded verdict.");

    let runs = &r.runs;
    println!(
        "\nObserved order only. This shows what came before what and says nothing about cause."
    );
    println!("Both issuers in issue order. Repeat means the run crossed a repeat threshold.");
    println!(
        "{:<24} {:>5} {:>16} {:>16} {:>17} {:>16}",
        "Run ending", "runs", "failed", "blocked", "adjacent failures", "repeat"
    );
    print_signals("all", &runs.all);
    print_signals("no outcome record", &runs.no_outcome);
    print_signals("  error on record", &runs.errored);
    print_signals("with outcome record", &runs.with_outcome);
    for (stop, signals) in &runs.by_stop {
        print_signals(&format!("  {stop}"), signals);
    }
    println!("Overlapping outcomes");
    print_signals("ended on failed call", &runs.ended_on_failed_call);
    print_signals("no output", &runs.no_output);
    print_signals("cut at ceiling", &runs.ceiling);

    let e = &r.run_errors;
    println!(
        "\nRuns recorded as ended in an error {} · failed turn rolled back {}",
        e.recorded, e.rolled_back
    );
    for (class, n) in &e.by_class {
        println!("  {class} {n}");
    }
    println!("Sessions from before this record hold none, so zero is not \"no run errored\".");

    let readings = &r.emotions;
    println!("\nEmotion readings from model calls, run errors, plan steps and repeats");
    println!(
        "  {:<18} {:>9} {:>8} {:>20}",
        "Emotion", "readings", "runs", "without a run link"
    );
    for (emotion, counts) in &readings.by_emotion {
        let name = mecha_core::appraisal::enum_name(emotion).replace('_', " ");
        match counts {
            Some(c) => println!(
                "  {name:<18} {:>9} {:>8} {:>20}",
                c.readings, c.runs, c.unattributed
            ),
            None => println!("  {name:<18} not detected"),
        }
    }
    println!(
        "  Boredom in runs with complete repeat records {}",
        fraction(&readings.boredom_runs)
    );
    println!("  Unresolved model calls {}", readings.unresolved_calls);
    println!("Readings by condition");
    for (condition, n) in &readings.by_condition {
        println!("  {} {n}", condition.replace('_', " "));
    }
    let control = &r.control;
    println!("\nControl calls");
    for (condition, group) in &control.by_condition {
        print!(
            "  {} · {} eligible",
            crate::logs::strip_ansi_and_controls(condition),
            group.eligible
        );
        for (outcome, n) in &group.outcomes {
            print!(" · {} {n}", mecha_core::appraisal::enum_name(outcome));
        }
        for (choice, n) in &group.controls {
            print!(" · {} {n}", mecha_core::appraisal::enum_name(choice));
        }
        println!();
    }
    match (control.median_wall_ms, control.max_wall_ms) {
        (Some(median), Some(max)) => {
            println!("  Answered wait · median {median} ms · maximum {max} ms")
        }
        _ => println!("  Answered wait · no answers"),
    }
    println!(
        "  Runs with call records and at least one pass {}",
        fraction(&control.runs_with_pass)
    );
    if control.unreadable_rows > 0 {
        println!("  Unreadable control rows {}", control.unreadable_rows);
    }
}

fn print_counts(label: &str, c: &CallCounts) {
    println!("{label} (n={})", c.rows);
    if c.rows == 0 {
        return;
    }
    println!(
        "    met {} · failed {} · denied by owner {} · blocked by harness {} · staged {}",
        c.met, c.failed, c.denied, c.blocked, c.staged
    );
    if c.settled_late > 0 {
        println!(
            "      {} of met and failed arrived after the run closed",
            c.settled_late
        );
    }
    for (guard, n) in &c.blocked_by {
        println!("      {guard} {n}/{} blocked", c.blocked);
    }
    println!(
        "    malformed input {} · unknown tool {} · staging failed {} · not dispatched {}",
        c.malformed_input, c.unknown_tool, c.staging_failed, c.not_dispatched
    );
    println!(
        "    no outcome on record {} (discarded {}, pending {}, unsettled {}, unknown {})",
        c.no_outcome, c.discarded, c.pending, c.unsettled, c.unknown
    );
}

fn fraction(cell: &Cell) -> String {
    format!("{}/{} ({})", cell.count, cell.denominator, pct(cell.rate))
}

fn print_signals(label: &str, s: &Signals) {
    println!(
        "{label:<24} {:>5} {:>16} {:>16} {:>17} {:>16}",
        s.runs,
        fraction(&s.failed),
        fraction(&s.blocked),
        fraction(&s.consecutive_failures),
        fraction(&s.repeats)
    );
}
