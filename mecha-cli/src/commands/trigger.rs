//! `mecha trigger` — prompts that run on a schedule.
//!
//! The shape here is deliberate: **`tick` is the primitive and `daemon` is a
//! loop over it.** Everything the daemon can do, a crontab line or a systemd
//! timer can do, because the daemon holds no state the store does not — being
//! due is a function of the ledger and the clock, so a scheduler that was
//! asleep, restarted, or never started at all reaches the same answer as one
//! that has been running all week. That is what makes `tick --dry-run` an
//! honest preview rather than a second implementation of the schedule.
//!
//! What a fire actually is: a fresh `Conversation` (so taint never carries from
//! yesterday's run), a fresh agent built from the *global* config only, the
//! trigger's own budgets and permission mode, a recorded session, and a ledger
//! row. Nothing here reaches into the agent loop — an unattended run is the
//! same run as an interactive one, minus the human.

use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use chrono_tz::Tz;
use mecha_core::agent::{CancelHandle, Conversation, RunContext};
use mecha_core::conclusion::Conclusion;
use mecha_core::config::PermissionMode;
use mecha_core::message::Message;
use mecha_core::notification::{Notification, NotificationStore};
use mecha_core::questions::{ParkingAsker, QuestionStore, Resume};
use mecha_core::session::{Record, RunConfig, Session, SessionMeta};
use mecha_core::trigger::{Attempt, CatchUp, Due, RunRecord, RunStatus, Trigger, TriggerStore};
use mecha_core::trigger::{CheckPlan, RunLock, ScheduleCheck};
use mecha_core::wait::{CheckReach, Failure, Reading, CHECK_CHILD_TIMEOUT};
use std::io::{Read, Write};
use tokio_util::sync::CancellationToken;

use crate::{setup, GlobalOpts};

#[derive(clap::Args, Debug)]
pub struct Args {
    #[command(subcommand)]
    pub cmd: Option<Cmd>,
}

// `Add` is much larger than the rest, and clap cannot build a subcommand from a
// boxed field — the indirection the lint asks for is not available here. The
// enum is constructed once per process.
#[allow(clippy::large_enum_variant)]
#[derive(clap::Subcommand, Debug)]
pub enum Cmd {
    /// Internal worker. The program and the schedule arrive on stdin.
    #[command(hide = true)]
    Check,
    /// The network half of a chat's live check, already gated by the run.
    #[command(hide = true)]
    CheckPage,
    /// List triggers, when each next fires, and how the last run went (default).
    List,

    /// Add a trigger. Writes `~/.mecha/triggers/<name>.toml`, which you can
    /// then edit by hand.
    Add(AddArgs),

    /// Show one trigger's settings and its recent runs.
    Show {
        name: String,
        /// Print the last run's answer, read back from its session transcript.
        #[arg(long)]
        last: bool,
    },

    /// Open a trigger's file in $EDITOR.
    Edit { name: String },

    /// Delete a trigger. Its ledger rows stay as the record.
    Rm { name: String },

    /// Let a trigger fire again. Slots missed while it was off are subject to
    /// `catch_up` like any others — under the default (`always`) the most
    /// recent one fires at the next tick, so re-enabling a 07:00 briefing at
    /// noon delivers this morning's.
    Enable { name: String },
    /// Stop a trigger firing without deleting it or losing its history.
    Disable { name: String },

    /// Pause all schedules and retries. Manual runs still work.
    Pause,
    /// Resume schedules with each trigger's usual catch-up rule.
    Resume,

    /// Upcoming fire times, without running anything.
    Next {
        /// Only this trigger.
        name: Option<String>,
        #[arg(long, short = 'n', default_value_t = 5)]
        count: usize,
    },

    /// Run one trigger now, bypassing its schedule and any check.
    ///
    /// Recorded with no slot, so it does not count as the scheduled fire — a
    /// test run at noon must not cancel tomorrow's 07:00.
    #[command(long_flag = "manual")]
    Run { name: String },

    /// Fire whatever is due and exit. The primitive: drive it from cron, a
    /// systemd timer, or `mecha trigger daemon`.
    Tick {
        /// Say what would fire, and fire nothing.
        #[arg(long)]
        dry_run: bool,
    },

    /// Tick once a minute until stopped.
    Daemon {
        /// Print a systemd user unit for this daemon and exit, running
        /// nothing.
        ///
        /// Exists because the alternative instruction — "copy
        /// `scripts/mecha-triggers.service`" — cannot be followed by anyone
        /// who installed from crates.io: the crate ships no `scripts/`
        /// directory, and a documented step that silently does not apply to
        /// the install path the docs lead with is worse than no step. The
        /// unit is printed rather than installed, because a scheduler is
        /// something to read before you let it run unattended.
        #[arg(long)]
        print_unit: bool,
    },

    /// Stop the run in flight, if there is one.
    ///
    /// Stops it at its next safe point, keeping the partial answer and the
    /// ledger row — the same path as Ctrl-C and the timeout. Not a signal: the
    /// run may belong to the daemon's process, and SIGTERM there would stop
    /// the whole scheduler.
    Cancel { name: String },

    /// The run ledger, newest first.
    Runs {
        name: Option<String>,
        #[arg(long, short = 'n', default_value_t = 20)]
        count: usize,
    },
}

/// What `add` takes *beyond* the global flags.
///
/// Everything that shapes a run — `--provider`, `--model`, `--workspace`,
/// `--tool`, `--no-mcp`, `--max-turns`, `--max-output-tokens`, `--max-cost`,
/// `--yes`/`--read-only` — is already a global flag, and `add` records exactly
/// those into the trigger file. So the flags that describe a run are the same
/// whether you run it now or every morning, and there is one vocabulary to
/// learn rather than two that can drift apart.
#[derive(clap::Args, Debug)]
pub struct AddArgs {
    /// Lowercase letters, digits, `-` and `_`. It is the filename.
    pub name: String,

    /// Five-field cron — `minute hour day-of-month month day-of-week` — or
    /// `@daily`/`@hourly`/`@weekly`. Seconds are not a field: `0 7 * * *` is 7am.
    // Long-only, and a plain comment so this does not reach `--help`: every
    // obvious short letter is already a global flag, and a clap collision is a
    // runtime panic rather than a compile error. See
    // `the_cli_has_no_conflicting_flags`.
    #[arg(long)]
    pub schedule: String,

    /// What to ask. `@path` reads it from a file.
    #[arg(long)]
    pub prompt: String,

    /// One line describing what a change would mean.
    #[arg(long, requires = "program_file")]
    pub watching: Option<String>,

    /// Watch one public https page. Use page for the body and page_text for extracted text.
    #[arg(long, requires = "program_file")]
    pub address: Option<String>,

    /// Run only on change. Read the check program from a file or - for stdin.
    #[arg(long, requires = "watching", value_name = "PATH")]
    pub program_file: Option<std::path::PathBuf>,

    /// One line, shown under the trigger in `mecha trigger list`.
    #[arg(long)]
    pub description: Option<String>,

    /// File this schedule under an active project by node id.
    #[arg(long, value_name = "ID")]
    pub project: Option<String>,

    /// IANA name. Defaults to `[agent] timezone`, and is written into the file
    /// either way so the schedule can never change meaning under it.
    #[arg(long)]
    pub timezone: Option<String>,

    /// Wall-clock ceiling on one run (`20m` by default).
    #[arg(long)]
    pub timeout: Option<String>,
    /// `always` (default), `never`, or a duration like `2h`: how late a missed
    /// slot may be and still run.
    #[arg(long)]
    pub catch_up: Option<String>,
    /// Command run with the answer on stdin.
    #[arg(long)]
    pub notify: Option<String>,
    /// Hand each run what the last one told you, so it can say what changed
    /// rather than repeat itself. The last run's taint comes with it.
    /// With the browser on, use a nonempty --tool list that omits browse.
    #[arg(long)]
    pub carry_last_answer: bool,
    /// Add up to ten open asks and a weekly summary at delivery.
    #[arg(long)]
    pub list_asks: bool,
    /// Create it switched off.
    #[arg(long)]
    pub disabled: bool,
    /// A skill this run may load (repeatable).
    ///
    /// Named explicitly because an unattended run has nobody to ask: without
    /// this the effective instruction set of a scheduled run would grow every
    /// time an unrelated skill was written. Omit for a trigger that needs
    /// none, which is most of them.
    #[arg(long = "skill")]
    pub skills: Vec<String>,

    /// Overwrite an existing trigger of the same name.
    #[arg(long)]
    pub force: bool,
}

pub async fn execute(global: &GlobalOpts, args: Args) -> Result<()> {
    match args.cmd.unwrap_or(Cmd::List) {
        Cmd::List => list(),
        Cmd::CheckPage => {
            let (address, security): (String, mecha_core::config::SecurityConfig) =
                serde_json::from_reader(std::io::stdin().lock())?;
            let result = mecha_core::tool::builtin::page::fetch(&address, &security).await;
            println!("{}", serde_json::to_string(&result)?);
            Ok(())
        }
        Cmd::Check => {
            let result = check_child()
                .await
                .unwrap_or_else(|e| Err(setup_failure(&e)));
            println!("{}", serde_json::to_string(&result)?);
            Ok(())
        }
        Cmd::Pause => {
            println!("{}", pause_line(&open()?.pause()?));
            Ok(())
        }
        Cmd::Resume => {
            open()?.resume()?;
            println!("Schedules resumed");
            Ok(())
        }
        Cmd::Add(a) => add(global, a).await,
        Cmd::Show { name, last } => show(&name, last),
        Cmd::Edit { name } => edit(&name),
        Cmd::Rm { name } => {
            TriggerStore::open_default()?.remove(&name)?;
            println!("removed trigger `{name}` (its ledger rows stay as the record)");
            Ok(())
        }
        Cmd::Enable { name } => set_enabled(&name, true),
        Cmd::Disable { name } => set_enabled(&name, false),
        Cmd::Next { name, count } => next(name.as_deref(), count),
        Cmd::Run { name } => run_one(global, &name).await,
        Cmd::Tick { dry_run } => {
            tick(global, dry_run, None).await?;
            Ok(())
        }
        Cmd::Daemon { print_unit } => {
            if print_unit {
                print!("{}", systemd_unit()?);
                return Ok(());
            }
            daemon(global).await
        }
        Cmd::Cancel { name } => cancel(&name),
        Cmd::Runs { name, count } => runs(name.as_deref(), count),
    }
}

fn cancel(name: &str) -> Result<()> {
    let store = open()?;
    // Confirm the trigger exists before reporting on a run of it: `cancel
    // brifing` should say the name is wrong, not that nothing is running.
    let _ = store.get(name)?;
    if store.request_cancel(name)? {
        println!("asked `{name}` to stop — it will end at its next safe point");
    } else {
        println!("`{name}` is not running");
    }
    Ok(())
}

/// The zone a schedule is read in when the trigger does not name one.
fn config_tz() -> Option<Tz> {
    mecha_core::config::Config::load_global()
        .ok()
        .and_then(|c| c.agent.timezone())
}

/// How often the scheduler's tick starts the task sweep: idle tasks to
/// Someday, then the capture reader.
const CAPTURE_SWEEP_MINUTES: u32 = 5;

/// The pause, as a terminal says it: on the owner's clock.
fn pause_line(pause: &mecha_core::trigger::Paused) -> String {
    pause.said_in(config_tz().unwrap_or(chrono_tz::UTC))
}

fn open() -> Result<TriggerStore> {
    TriggerStore::open_default()
}

// ---------------------------------------------------------------- inspection

pub(crate) fn check_status(store: &TriggerStore, t: &Trigger, tz: Tz) -> Option<String> {
    match store.check_failures(t, tz) {
        Ok(f) => f.map(|f| f.description(tz)),
        Err(_) => Some("Check state could not be read.".into()),
    }
}

fn list() -> Result<()> {
    let store = open()?;
    if let Some(pause) = store.paused() {
        println!("{}", pause_line(&pause));
    }
    let (triggers, problems) = store.list()?;
    for p in &problems {
        eprintln!("mecha: trigger will not load — {p}");
    }
    if triggers.is_empty() {
        println!(
            "no triggers. Add one:\n  \
             mecha trigger add briefing --schedule '0 7 * * 1-5' \\\n    \
             --prompt \"Summarise my inbox and today's calendar.\""
        );
        return Ok(());
    }

    let now = Utc::now();
    let tz = config_tz();
    let latest = store.last_scheduled()?;
    let last_runs = last_run_per_trigger(&store)?;
    let projects = if triggers.iter().any(|t| t.project.is_some()) {
        super::tasks::active_projects().ok()
    } else {
        None
    };

    for t in &triggers {
        let state = if t.enabled { "" } else { "  (disabled)" };
        let when = if !t.enabled {
            "—".to_string()
        } else {
            match store.scheduled(t, latest.get(&t.name), now, tz).due {
                Due::Now { .. } | Due::Stale { .. } => "due now".to_string(),
                Due::Not { next: Some(next) } => {
                    format!("in {} ({})", human_gap(next - now), local(next, t.tz(tz)))
                }
                Due::Paused(_) => "paused".to_string(),
                Due::Not { next: None } | Due::Disabled => "never".to_string(),
            }
        };
        let last = last_runs
            .get(&t.name)
            .map(|r| {
                format!(
                    "  last {} {}",
                    r.status.as_str(),
                    human_gap(now - r.started_at) + " ago"
                )
            })
            .unwrap_or_default();
        println!(
            "{:<20} {:<16} {:<28}{}{}",
            t.name,
            t.schedule.source(),
            when,
            last,
            state
        );
        if let Some(check) = &t.check {
            println!("{:22}watching {}", "", check.watching);
            print!("{}", address_lines(check));
            if store.live_marker(&t.name)?.is_some_and(|m| m.checking) {
                println!("{:22}checking", "");
            }
            if let Some(line) = check_status(&store, t, t.tz(tz)) {
                println!("{:22}{line}", "");
            }
        }
        if let Some(id) = &t.project {
            let name = match &projects {
                Some(list) => list
                    .iter()
                    .find(|p| &p.node_id == id)
                    .map(|p| mecha_core::title::clean_label(&p.name)),
                None => Some("could not be read".into()),
            };
            if let Some(name) = name {
                println!("{:22}project {name}", "");
            }
        }
        if let Some(d) = &t.description {
            println!("{:22}{d}", "");
        }
    }
    Ok(())
}

fn last_run_per_trigger(
    store: &TriggerStore,
) -> Result<std::collections::BTreeMap<String, RunRecord>> {
    let mut out = std::collections::BTreeMap::new();
    for run in store.runs()? {
        out.insert(run.trigger.clone(), run);
    }
    Ok(out)
}

fn show(name: &str, last: bool) -> Result<()> {
    let store = open()?;
    let t = store.get(name)?;
    let tz = t.tz(config_tz());
    let now = Utc::now();

    println!(
        "trigger {}{}",
        t.name,
        if t.enabled { "" } else { " (disabled)" }
    );
    if let Some(d) = &t.description {
        println!("  {d}");
    }
    if let Some(id) = &t.project {
        println!("  project id  {}", mecha_core::title::clean_label(id));
    }
    println!("  schedule    {} [{}]", t.schedule.source(), tz);
    if let Some(pause) = store.paused() {
        println!("  {}", pause_line(&pause));
    } else if let Some(next) = t.next_fire(now, config_tz()) {
        println!(
            "  next fire   {} (in {})",
            local(next, tz),
            human_gap(next - now)
        );
    }
    println!("  catch up    {}", t.catch_up);
    if let Some(check) = &t.check {
        println!(
            "  watching    {}\n{}  program\n{}",
            check.watching,
            address_lines(check),
            indent(&check.program)
        );
        if store.live_marker(&t.name)?.is_some_and(|m| m.checking) {
            println!("  checking");
        }
        if let Some(line) = check_status(&store, &t, tz) {
            println!("  {line}");
        }
    }
    println!("  permission  {:?}", t.permission_mode);
    // Printed even when empty, on the same rule as the resolved workspace
    // below: "what does this run actually carry" must not be answered by a
    // line that is not there.
    println!(
        "  skills      {}",
        if t.skills.is_empty() {
            "none".to_string()
        } else {
            t.skills.join(", ")
        }
    );
    println!(
        "  timeout     {}",
        mecha_core::trigger::render_duration(t.timeout_duration())
    );
    if let Some(p) = &t.provider {
        println!("  provider    {p}");
    }
    if let Some(m) = &t.model {
        println!("  model       {m}");
    }
    // Always shown, including the default a run would resolve to: "where is
    // this jailed" is the question, and an omitted line answers it with
    // silence.
    match &t.workspace {
        Some(w) => println!("  workspace   {}", w.display()),
        None => println!(
            "  workspace   {} (default)",
            mecha_core::work::producer_dir(&t.name)
                .map(|p| p.display().to_string())
                .unwrap_or_else(|_| "unresolvable".into())
        ),
    }
    if !t.tools.is_empty() {
        println!("  tools       {}", t.tools.join(", "));
    }
    if t.no_mcp {
        println!("  mcp         off");
    }
    if let Some(n) = t.max_turns {
        println!("  max turns   {n}");
    }
    if let Some(n) = t.max_output_tokens {
        println!("  max output  {n} tokens");
    }
    if let Some(c) = t.max_cost_usd {
        println!("  max cost    ${c:.2}");
    }
    if let Some(n) = &t.notify {
        println!("  notify      {n}");
    }
    if t.list_asks {
        println!("  asks        adds open asks and a weekly summary");
    }
    if t.carry_last_answer {
        println!("  carries     its last answer, and that run's taint, into the next run");
    }
    if let Some(id) = &t.proposal {
        println!(
            "  proposed    by a conversation (`mecha proposed-jobs show {}`); accepted by {}",
            mecha_core::job_proposal::short(id),
            match t.accepted_by {
                Some(mecha_core::followup::Acceptance::Owner) => "you",
                Some(mecha_core::followup::Acceptance::Auto) => "its chat's auto setting",
                _ => "nobody on record",
            }
        );
    }
    if t.prompt_taint.is_some_and(|t| t.untrusted) {
        println!(
            "  runs as     having read outside content: its prompt was proposed after reading \
             some, and nobody read it first"
        );
    }
    // The run's own anchor is always `trigger:<name>`; this is the owner's
    // optional link from it to a standing priority, checked at load.
    println!(
        "  goal        trigger:{}{}",
        t.name,
        t.serves
            .as_ref()
            .map(|s| format!(" (serves {s})"))
            .unwrap_or_default()
    );
    println!("  file        {}", store.path_of(&t.name).display());
    println!("\nprompt:\n{}", indent(&t.prompt));

    let mine: Vec<RunRecord> = store
        .runs()?
        .into_iter()
        .filter(|r| r.trigger == t.name)
        .collect();
    if !mine.is_empty() {
        println!("\nrecent runs:");
        for r in mine.iter().rev().take(5) {
            print_run(r);
        }
    }

    if last {
        match mine.iter().rev().find(|r| r.session_id.is_some()) {
            Some(r) => print_answer(r)?,
            None => println!("\nno recorded run to read back"),
        }
    }
    Ok(())
}

/// The answer lives in the session transcript, which is the record — the ledger
/// keeps a summary and a pointer rather than a second copy that could disagree.
fn print_answer(run: &RunRecord) -> Result<()> {
    if run.is_quiet() {
        println!("\nnothing to report");
        return Ok(());
    }
    if run.quiet_token == Some(true) && run.ask_briefing.is_some() {
        println!("\n{}", run.ask_briefing.as_deref().unwrap_or_default());
        return Ok(());
    }
    let id = run.session_id.as_deref().unwrap_or_default();
    let dir = Session::default_dir()?;
    let path = Session::find(&dir, id)?;
    let (_, convo) = Session::load(&path)?;
    let text = convo
        .messages
        .iter()
        .rev()
        .find(|m| m.role == mecha_core::Role::Assistant)
        .map(|m| m.text())
        .unwrap_or_default();
    println!(
        "\n── {} · session {id} ──\n{text}",
        run.started_at.to_rfc3339()
    );
    if let Some(footer) = &run.ask_briefing {
        println!("\n{footer}");
    }
    Ok(())
}

fn next(name: Option<&str>, count: usize) -> Result<()> {
    let store = open()?;
    if let Some(pause) = store.paused() {
        println!("{}", pause_line(&pause));
        return Ok(());
    }
    let (triggers, problems) = store.list()?;
    for p in &problems {
        eprintln!("mecha: trigger will not load — {p}");
    }
    let tz = config_tz();
    for t in triggers.iter().filter(|t| name.is_none_or(|n| t.name == n)) {
        println!("{} [{}]", t.name, t.tz(tz));
        let mut at = Utc::now();
        for _ in 0..count {
            let Some(fire) = t.next_fire(at, tz) else {
                break;
            };
            println!(
                "  {}  (in {})",
                local(fire, t.tz(tz)),
                human_gap(fire - Utc::now())
            );
            at = fire;
        }
    }
    Ok(())
}

fn runs(name: Option<&str>, count: usize) -> Result<()> {
    let store = open()?;
    let all = store.runs()?;
    let mine: Vec<&RunRecord> = all
        .iter()
        .filter(|r| name.is_none_or(|n| r.trigger == n))
        .rev()
        .take(count)
        .collect();
    if mine.is_empty() {
        println!("no runs recorded yet");
        return Ok(());
    }
    for r in mine.into_iter().rev() {
        print_run(r);
    }
    Ok(())
}

fn print_run(r: &RunRecord) {
    let mut line = format!(
        "{}  {:<20} {:<18}",
        r.started_at.format("%Y-%m-%d %H:%M"),
        r.trigger,
        r.status.as_str()
    );
    if let Some(span) = &r.unchanged {
        line.push_str(&format!(
            " · checked {} times since {}",
            span.count, span.since
        ));
    }
    if r.manual {
        line.push_str(" manual");
    }
    if r.turns > 0 {
        line.push_str(&format!(" {} turns", r.turns));
    }
    if r.staged > 0 {
        line.push_str(&format!(" · {} staged", r.staged));
    }
    let ending = r.ending_in(Session::default_dir().ok().as_deref());
    if ending.blocked_sends > 0 {
        line.push_str(&format!(" · {} blocked", ending.blocked_sends));
    }
    if let Some(cause) = r.stop_cause {
        line.push_str(&format!(" · {}", cause.describe()));
    }
    // Only where it says something the status column does not: a row whose
    // status is `ok` and whose run was cut off or refused.
    let conclusion = ending.conclusion;
    if r.status == RunStatus::Ok && (conclusion.interrupts() || conclusion == Conclusion::Unknown) {
        line.push_str(&format!(" · {conclusion}"));
        if let Some(guard) = ending.blocked_by {
            line.push_str(": ");
            line.push_str(&mecha_core::appraisal::enum_name(&guard).replace('_', " "));
        }
    }
    if let Some(c) = r.cost_usd {
        line.push_str(&format!(" · ${c:.3}"));
    }
    if let Some(s) = &r.session_id {
        line.push_str(&format!(" · session {s}"));
    }
    println!("{line}");
    if let Some(e) = &r.error {
        println!("    error: {e}");
    } else if !r.summary.is_empty() {
        println!("    {}", r.summary);
    }
    if let Some(q) = &r.question_id {
        println!(
            "    question {} — answer it in the web app (Tasks → Review)",
            QuestionStore::short(q)
        );
    }
    // After the summary rather than instead of it: the run produced an answer,
    // and both facts matter — this one is the reason it did not arrive.
    if let Some(e) = &r.notify_error {
        println!("    notify: {e}");
    }
    // The same for a carry that did not happen: the run answered, without
    // what the last one said in front of it.
    if let Some(e) = &r.carry_error {
        println!("    carry: {e}");
    } else if let Some(from) = &r.carried_from {
        println!("    carried: the answer of session {from}");
    }
}

// ----------------------------------------------------------------- authoring

/// Every writer uses the same global feature switch as a fire, even
/// when invoked from a project or a long-running server.
fn browser_on() -> Result<bool> {
    let cfg = mecha_core::config::Config::load_global()?;
    Ok(mecha_core::feature::switched_on(
        &cfg,
        mecha_core::feature::Feature::Browser,
    ))
}

/// Check only owner input. A missing project never stops an existing schedule.
fn check_project(id: Option<&str>) -> Result<()> {
    if let Some(id) = id {
        let projects = super::tasks::active_projects().context("Could not read projects.")?;
        anyhow::ensure!(
            !id.trim().is_empty() && projects.iter().any(|p| p.node_id == id),
            "Choose an active project by its id."
        );
    }
    Ok(())
}

/// An id already in the file stays, even archived or with the graph down.
/// Otherwise neither would let the owner edit the rest. A file that does
/// not load has no saved id to keep.
pub(super) fn check_new_project(store: &TriggerStore, edited: &Trigger) -> Result<()> {
    let saved = store.get(&edited.name).ok().and_then(|t| t.project);
    if edited.project == saved {
        return Ok(());
    }
    check_project(edited.project.as_deref())
}

pub(super) fn save_trigger(store: &TriggerStore, t: &Trigger) -> Result<()> {
    store.save(t, browser_on()?)
}

async fn add(global: &GlobalOpts, a: AddArgs) -> Result<()> {
    Trigger::valid_name(&a.name)?;
    let store = open()?;
    anyhow::ensure!(
        a.force || !store.exists(&a.name),
        "trigger `{}` already exists (use --force to overwrite, or `mecha trigger edit {}`)",
        a.name,
        a.name
    );

    let schedule = a.schedule.parse()?;
    let prompt = setup::read_maybe_file(&a.prompt)?;
    let mut t = Trigger::new(&a.name, schedule, prompt);

    if let (Some(watching), Some(path)) = (a.watching, a.program_file) {
        let source: Box<dyn Read> = if path == std::path::Path::new("-") {
            Box::new(std::io::stdin())
        } else {
            Box::new(
                std::fs::File::open(&path)
                    .with_context(|| format!("opening {}", path.display()))?,
            )
        };
        let mut program = String::new();
        source
            .take((mecha_core::wait::PROGRAM_BYTES + 1) as u64)
            .read_to_string(&mut program)?;
        mecha_core::wait::validate_check(&watching, &program)?;
        let mut check = ScheduleCheck {
            watching,
            program,
            address: a.address,
        };
        check.normalize_address()?;
        t.check = Some(check);
    }
    t.description = a.description;
    t.project = a.project;
    t.skills = a.skills.clone();
    // Resolve the zone *now* and write it down. Leaving it implicit would mean
    // a later edit to `[agent] timezone` silently moves every trigger, and "the
    // briefing arrived at the wrong time" is the hardest kind of bug to notice.
    t.timezone = Some(
        a.timezone
            .as_deref()
            .map(|n| n.parse::<Tz>().map(|tz| tz.to_string()))
            .transpose()
            .map_err(|_| anyhow::anyhow!("unknown timezone `{}`", a.timezone.unwrap_or_default()))?
            .or_else(|| config_tz().map(|tz| tz.to_string()))
            .unwrap_or_else(|| "UTC".to_string()),
    );
    // Read-only unless `--yes` was passed. `--yes` reads as "this scheduled run
    // may write and execute unattended", which is the decision being made, and
    // the confirmation below prints the resulting mode so it is never silent.
    t.permission_mode = if global.yes {
        PermissionMode::Allow
    } else {
        PermissionMode::ReadOnly
    };
    // Written down, not left implicit. An unset workspace fell through to the
    // daemon's working directory — `WorkingDirectory=%h` in the shipped unit —
    // which jails an unattended run over `~/.mecha/`. The trigger's own work
    // directory holds nothing sensitive, and being stable across runs is what
    // makes yesterday's output an ordinary file in today's run.
    t.workspace = match &global.workspace {
        Some(w) => Some(
            w.canonicalize()
                .with_context(|| format!("workspace {} does not exist", w.display()))?,
        ),
        None => None,
    };
    t.tools = global.tools.clone();
    t.tool_profile = global.tool_profile;
    t.no_mcp = global.no_mcp;
    t.max_turns = global.max_turns;
    t.max_output_tokens = global.max_output_tokens;
    t.max_cost_usd = global.max_cost;
    t.timeout = a.timeout;
    if let Some(c) = &a.catch_up {
        t.catch_up = c.parse::<CatchUp>()?;
    }
    t.notify = a.notify;
    t.carry_last_answer = a.carry_last_answer;
    t.list_asks = a.list_asks;
    t.enabled = !a.disabled;
    t.provider = global.provider.clone();
    t.model = global.model.clone();

    // A cost ceiling that cannot fire is worse than none: it reads as a
    // guarantee. Refuse at authoring time, where there is someone to tell.
    check_cost_cap(&t)?;
    t.validate()?;
    let claim = if t.check.is_some() && store.exists(&t.name) {
        Some(store.try_claim(&t.name)?.context(CHECK_BUSY)?)
    } else {
        None
    };
    if t.check.is_some() {
        validate_schedule_check(&t, claim.as_ref(), false).await?;
    }
    check_project(t.project.as_deref())?;
    {
        let _lock = store.lock()?;
        anyhow::ensure!(
            a.force || !store.exists(&t.name),
            "trigger `{}` already exists",
            t.name
        );
        save_new_trigger(&store, &mut t)?;
    }
    println!("wrote {}", store.path_of(&t.name).display());
    println!(
        "permission {} · timeout {} · catch up {}",
        match t.permission_mode {
            PermissionMode::Allow => "allow (this run may write and execute unattended)",
            PermissionMode::ReadOnly => "read-only (outbox drafts still stage)",
            PermissionMode::Ask => "ask — nothing is watching, so this denies writes",
        },
        mecha_core::trigger::render_duration(t.timeout_duration()),
        t.catch_up,
    );
    let tz = t.tz(config_tz());
    if let Some(pause) = store.paused() {
        println!("{}", pause_line(&pause));
        return Ok(());
    }
    match t.next_fire(Utc::now(), config_tz()) {
        Some(next) => println!(
            "first fire {} (in {})",
            local(next, tz),
            human_gap(next - Utc::now())
        ),
        None => println!("warning: this schedule never fires"),
    }
    if t.enabled {
        println!("nothing runs it yet — start `mecha trigger daemon`, or point a timer at `mecha trigger tick`");
    }
    Ok(())
}

/// `--max-cost` on a provider with no prices silently never fires (the run
/// reports `cost_usd: None`). Interactive commands can live with that; a
/// trigger cannot, because the ceiling is the only thing standing between an
/// unattended loop and a bill.
fn check_cost_cap(t: &Trigger) -> Result<()> {
    let Some(cap) = t.max_cost_usd else {
        return Ok(());
    };
    let mut cfg = mecha_core::config::Config::load_global()?;
    // The entry the run will use: a trigger's own `model` pins the default,
    // as `setup::pin_named_model` does for the run, or the cap would price the
    // sibling the router has loaded while the run bills the pinned entry
    // (found on review).
    if t.model.is_some() {
        cfg.pin_provider(t.provider.as_deref());
    }
    let (name, provider) = cfg.provider(t.provider.as_deref())?;
    anyhow::ensure!(
        provider.pricing().is_some(),
        "trigger `{}` sets max_cost_usd = {cap}, but provider `{name}` has no \
         input_price_per_mtok/output_price_per_mtok configured — the cap would never \
         fire. Configure the prices, or drop the cap and bound the run with \
         max_turns/max_output_tokens instead.",
        t.name
    );
    Ok(())
}

fn edit(name: &str) -> Result<()> {
    let store = open()?;
    let path = store.path_of(name);
    anyhow::ensure!(path.exists(), "no trigger named `{name}`");
    let edited = crate::editor::edit_text(&std::fs::read_to_string(&path)?, "toml")?;
    // Parse before writing: a trigger file that does not load is a trigger that
    // does not fire, and the daemon would only say so at 03:00.
    let mut parsed: Trigger = toml::from_str(&edited).context("the edited file does not parse")?;
    parsed.name = name.to_string();
    check_new_project(&store, &parsed)?;
    save_trigger(&store, &parsed)?;
    println!("saved {}", path.display());
    Ok(())
}

fn set_enabled(name: &str, enabled: bool) -> Result<()> {
    let store = open()?;
    let mut t = store.get(name)?;
    t.enabled = enabled;
    // Not a change of reach: a schedule written before the browser came on
    // must still switch off. A fire withholds `browse` from it either way.
    store.save(&t, false)?;
    println!("{} {}", if enabled { "enabled" } else { "disabled" }, name);
    Ok(())
}

// ------------------------------------------------------------------ the clock

/// Fire everything due. Returns how many ran.
/// What a run that answered with the quiet token and may not go quiet is
/// delivered as.
const NOTHING_TO_REPORT: &str = "Nothing to report.";

async fn tick(
    global: &GlobalOpts,
    dry_run: bool,
    stop: Option<&CancellationToken>,
) -> Result<usize> {
    // Follow-up tick is deterministic and never spends model capacity or sends.
    if let Err(e) = super::workflow::tick(dry_run) {
        eprintln!("mecha: workflow attention could not refresh: {e:#}");
    }
    let store = open()?;
    if let Some(pause) = store.paused() {
        // The daemon says it once on its start line, not every minute.
        if stop.is_none() {
            println!("{}", pause_line(&pause));
        }
        return Ok(0);
    }
    // The catch-up for captures the web did not make (Slack, the TUI, a
    // terminal, mail), for a reading that failed and for older tasks. Every
    // fifth minute, not every tick: the reader starts the graph's server.
    if !dry_run
        && chrono::Timelike::minute(&Utc::now()).is_multiple_of(CAPTURE_SWEEP_MINUTES)
        && super::features::require(mecha_core::feature::Feature::Tasks).is_ok()
    {
        super::serve::sweep_tasks();
    }
    let (triggers, problems) = store.list()?;
    for p in &problems {
        eprintln!("mecha: trigger will not load — {p}");
    }
    let tz = config_tz();
    let latest = store.last_scheduled()?;
    let mut fired = 0;

    for t in &triggers {
        let now = Utc::now();
        let plan = store.scheduled(t, latest.get(&t.name), now, tz);
        match plan.due {
            Due::Paused(pause) => {
                println!("{}", pause_line(&pause));
                break;
            }
            Due::Now { slot } => {
                if dry_run {
                    println!(
                        "{:<20} would fire for slot {} (attempt {})",
                        t.name,
                        local(slot, t.tz(tz)),
                        plan.attempt
                    );
                    continue;
                }
                let Some(attempt) = plan.claim(&store, t, Utc::now(), tz)? else {
                    if let Some(pause) = store.paused() {
                        println!("{}", pause_line(&pause));
                        break;
                    }
                    // The journal's half of "why did it not run": the
                    // ledger row, where one belongs, is `claim`'s.
                    eprintln!(
                        "mecha: {} not started this tick: another run of it is going, or its schedule or log changed since it was read",
                        t.name
                    );
                    continue;
                };
                if fire(global, &store, t, attempt, stop).await? {
                    fired += 1;
                }
            }
            // Written down rather than silently dropped: "why did I not get my
            // briefing" should be answerable from the ledger.
            Due::Stale { slot, age } => {
                if dry_run {
                    println!(
                        "{:<20} would skip slot {} ({} old, past catch_up = {})",
                        t.name,
                        local(slot, t.tz(tz)),
                        human_gap(age),
                        t.catch_up
                    );
                    continue;
                }
                let mut rec = RunRecord::started(&t.name, Some(slot), false);
                rec.status = RunStatus::SkippedStale;
                rec.finished_at = Some(Utc::now());
                rec.error = Some(format!(
                    "missed by {}, past catch_up = {}",
                    human_gap(age),
                    t.catch_up
                ));
                store.append_run(&rec)?;
            }
            Due::Not { next } if dry_run => {
                let when = next
                    .map(|n| format!("in {}", human_gap(n - now)))
                    .unwrap_or_else(|| "never".into());
                println!("{:<20} not due ({when})", t.name);
            }
            Due::Not { .. } | Due::Disabled => {}
        }
    }
    Ok(fired)
}

/// Tick once a minute, on the minute, until interrupted.
///
/// One run at a time, and a long one delays the next tick rather than being
/// overlapped by it. That is the honest trade for an unattended scheduler
/// sharing one local model server: predictable load, and nothing lost, because
/// due-ness is computed from slots rather than from tick timing.
/// A systemd user unit naming *this* binary by absolute path.
///
/// `current_exe` rather than the string "mecha": the whole point is to be
/// runnable by someone whose install is not on the PATH systemd will see, and
/// a unit that resolves to a different binary than the one printing it is the
/// version-skew trap one layer down.
fn systemd_unit() -> anyhow::Result<String> {
    // Deliberately NOT `exe::self_exe()`: this path is written into a unit
    // file, where `/proc/self/exe` would name whatever process systemd
    // spawns — the one place the magic link is exactly wrong.
    let exe = std::env::current_exe()
        .context("resolving this binary's own path")?
        .display()
        .to_string();
    Ok(format!(
        "[Unit]\n\
         Description=mecha triggers: scheduled agent runs\n\
         After=network-online.target\n\
         \n\
         [Service]\n\
         Type=simple\n\
         ExecStart={exe} trigger daemon\n\
         Restart=on-failure\n\
         RestartSec=30\n\
         \n\
         [Install]\n\
         WantedBy=default.target\n\
         \n\
         # Install with:\n\
         #   systemctl --user daemon-reload\n\
         #   systemctl --user enable --now mecha-triggers\n\
         # And, so it survives logout:\n\
         #   loginctl enable-linger $USER\n"
    ))
}

async fn daemon(global: &GlobalOpts) -> Result<()> {
    let store = open()?;
    let (triggers, problems) = store.list()?;
    for p in &problems {
        eprintln!("mecha: trigger will not load — {p}");
    }
    println!(
        "mecha trigger daemon · {} trigger(s), {} enabled · ticking every minute{}",
        triggers.len(),
        triggers.iter().filter(|t| t.enabled).count(),
        store
            .paused()
            .map(|pause| format!(" · {}", pause_line(&pause)))
            .unwrap_or_default()
    );
    let _ = std::io::stdout().flush();

    let stop = CancellationToken::new();
    {
        let stop = stop.clone();
        tokio::spawn(async move {
            let mut term =
                match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
                    Ok(s) => s,
                    Err(_) => return,
                };
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                _ = term.recv() => {}
            }
            eprintln!("\nstopping — any run in flight stops at its next safe point");
            stop.cancel();
        });
    }

    loop {
        if stop.is_cancelled() {
            return Ok(());
        }
        if let Err(e) = tick(global, false, Some(&stop)).await {
            // A tick that fails must not end the daemon: the usual cause is a
            // transient (an unreadable store, a full disk), and a scheduler that
            // exits on the first bad night stops being a scheduler.
            eprintln!("mecha: tick failed — {e:#}");
        }
        tokio::select! {
            _ = stop.cancelled() => return Ok(()),
            _ = tokio::time::sleep(until_next_minute()) => {}
        }
    }
}

/// Sleep to the next wall-clock minute rather than for sixty seconds, so ticks
/// stay aligned with the schedule they are checking however long a run took.
fn until_next_minute() -> std::time::Duration {
    let now = Utc::now();
    let secs = 60 - (now.timestamp() % 60);
    std::time::Duration::from_secs(secs.clamp(1, 60) as u64)
}

async fn run_one(global: &GlobalOpts, name: &str) -> Result<()> {
    let store = open()?;
    let t = store.get(name)?;
    let Some(claim) = store.try_claim(name)? else {
        anyhow::bail!("`{name}` is already running");
    };
    // No slot: a manual run is evidence, not a fire.
    fire(global, &store, &t, Attempt::manual(name, claim), None)
        .await
        .map(|_| ())
}

// -------------------------------------------------------------------- firing

/// What the model is told about the situation it is running in.
///
/// Three facts, each of which changes what a good answer looks like: nobody is
/// there, so a question waits for hours and ends the run; anything outbound is
/// a draft, so reporting it as sent would be a lie; and the answer goes to a
/// person reading it later out of context, so it has to stand alone.
///
/// The first used to say a question was a dead end. Since A1
/// (`ASSISTANT-FOLLOW-THROUGH-DESIGN.md` §Unattended runs ask) a trigger can
/// park one, so the sentence keeps the assumption as the default and names
/// asking as the way out only where the run cannot go on without the owner.
const UNATTENDED: &str = "\
You are running unattended, on a schedule, with nobody watching. Three things \
follow. There is no one to answer a question now, so make the reasonable \
assumption and say plainly what you assumed rather than stopping to ask. Only \
when you cannot go on without the user's own decision, ask it with `ask_user`: \
the question waits for them and this run ends there, so say first where you \
got to. Anything that would leave this machine is staged as a draft for the \
user to review later — report it as a draft awaiting their release, never as \
sent or done. And your answer will be read later, out of context, by someone \
who has not seen this conversation: lead with what they need to know, and \
keep it short enough to read on a phone.";

/// The trigger whose live run is writing transcript `session`, for a door
/// about to resume it — every surface that checks the delegated runs'
/// markers checks this beside them, so a trigger's transcript never gets a
/// second writer through a resume (review of #907). No trigger store reads
/// as no trigger run.
pub(crate) fn live_writer_of(session: &str) -> Option<String> {
    TriggerStore::open_existing_default()?.live_writer_of(session)
}

/// [`live_writer_of`], failing closed: a store that exists and cannot be read
/// is an error, for a reader that waits when it cannot tell.
pub(crate) fn live_writer_checked(session: &str) -> anyhow::Result<Option<String>> {
    match TriggerStore::default_root() {
        Ok(root) => match TriggerStore::existing_at(&root) {
            Some(store) => store.live_writer_checked(session),
            None => Ok(None),
        },
        Err(e) => Err(e),
    }
}

type Sample = Result<(Reading, CheckReach), Failure>;

pub(crate) fn address_lines(check: &ScheduleCheck) -> String {
    let Some(address) = &check.address else {
        return String::new();
    };
    let mut text = format!("  Web page    {address}\n");
    if address.contains('?') {
        text.push_str(
            "  This address carries extra text after the ?; make sure none of it is about you.\n",
        );
    }
    text
}

pub(crate) struct ProposalPage;

#[async_trait::async_trait]
impl mecha_core::tool::code::PageReader for ProposalPage {
    async fn fetch(
        &self,
        address: &str,
        security: &mecha_core::config::SecurityConfig,
    ) -> Result<mecha_core::interpreter::Page, Failure> {
        let input =
            serde_json::to_string(&(address, security)).map_err(|_| Failure::Unavailable)?;
        let mut cmd = tokio::process::Command::new(super::serve::json_child_exe());
        cmd.args(["trigger", "check-page"]);
        if let Some(dir) = super::serve::child_cwd() {
            cmd.current_dir(dir);
        }
        super::serve::json_child_reply(
            cmd,
            CHECK_CHILD_TIMEOUT.as_secs(),
            Some(&input),
            Some(mecha_core::tool::builtin::page::MAX_REPLY_BYTES),
        )
        .await
        .map_err(|_| Failure::PageFetch)?
    }
}

/// Take the same gate as a task wait. A nonempty list limits reads. The
/// interpreter itself is infrastructure, never a callable host function.
fn check_options(t: &Trigger) -> Result<GlobalOpts> {
    let mut opts = run_options(&GlobalOpts::default(), t);
    if !opts.tools.is_empty() && !opts.tools.iter().any(|n| n == "code") {
        opts.tools.push("code".into());
    }
    opts.no_code_library = true;
    opts.no_browse = true;
    let workspace = match &t.workspace {
        Some(w) => w.clone(),
        None => mecha_core::work::ensure(&t.name)?,
    };
    // By its real path. The saved reach holds that one, so a link pointed
    // elsewhere since is a move, and a path that merely has a link in it
    // (every temporary directory on a Mac) is not.
    opts.workspace = Some(workspace.canonicalize().context(Failure::WorkspaceMoved)?);
    Ok(opts)
}

async fn check_child() -> Result<Sample> {
    // Keep the parent's lock even if the clock dies. Do not let a server
    // or worker inherit it.
    if let Ok(fd) = std::env::var("MECHA_CHECK_LOCK") {
        let fd: i32 = fd.parse()?;
        // SAFETY: set the close-on-exec flag on this inherited descriptor.
        anyhow::ensure!(
            unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } != -1,
            "check lock"
        );
    }
    let (name, mut t, reach): (String, Trigger, Option<CheckReach>) =
        serde_json::from_reader(std::io::stdin().lock())?;
    t.name = name;
    t.validate()?;
    run_sample(&t, reach.as_ref()).await
}

fn setup_failure(e: &anyhow::Error) -> Failure {
    e.downcast_ref::<Failure>()
        .copied()
        .unwrap_or(Failure::Unavailable)
}

async fn run_sample(t: &Trigger, reach: Option<&CheckReach>) -> Result<Sample> {
    let opts = check_options(t)?;
    if let Some(saved) = reach {
        anyhow::ensure!(
            saved.workspace() == opts.workspace.as_deref(),
            Failure::WorkspaceMoved
        );
    }
    let check = t.check.as_ref().context("No schedule check")?;
    let prepared = setup::prepare_schedule_check(&opts, &check.program, reach).await?;
    Ok(prepared
        .agent
        .run_schedule_check(
            &t.name,
            &check.program,
            check.address.as_deref(),
            t.prompt_taint.unwrap_or_default(),
            reach,
        )
        .await)
}

pub(super) const CHECK_BUSY: &str = "This schedule is busy. Try again when it finishes.";

/// Until the first save a new producer has no workspace. Use an empty,
/// private directory for both reads. Reuse an existing producer directory
/// (a schedule may have been deleted while its files were kept).
struct PreviewDir(std::path::PathBuf);

impl Drop for PreviewDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub(super) async fn validate_schedule_check(
    t: &Trigger,
    claim: Option<&RunLock>,
    preview: bool,
) -> Result<Reading> {
    Ok(validate_samples(t, claim, preview, None).await?.0)
}

pub(super) async fn validate_samples(
    t: &Trigger,
    claim: Option<&RunLock>,
    preview: bool,
    ceiling: Option<&CheckReach>,
) -> Result<(Reading, CheckReach)> {
    use std::os::unix::fs::DirBuilderExt;
    t.validate()?;
    let mut candidate = t.clone();
    let _scratch;
    if candidate.workspace.is_none() {
        let dir = mecha_core::work::producer_dir(&t.name)?;
        candidate.workspace = Some(if dir.try_exists()? {
            dir
        } else {
            let scratch =
                std::env::temp_dir().join(format!("mecha-check-{}", uuid::Uuid::new_v4()));
            std::fs::DirBuilder::new().mode(0o700).create(&scratch)?;
            _scratch = PreviewDir(scratch);
            _scratch.0.canonicalize()?
        });
    }
    let ceiling =
        ceiling.map(|c| c.for_schedule(candidate.workspace.as_deref().expect("preview workspace")));
    if candidate.watches_page() && !preview {
        // Even a failure or a slow private read in the first program
        // must not choose whether or when the second request is made.
        let sample = || sample_check(&candidate, ceiling.as_ref(), claim);
        let (first, second) = tokio::join!(sample(), async {
            tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
            sample().await
        });
        let (mut reading, reach) = first?;
        let (again, second_reach) = second?;
        anyhow::ensure!(
            reading.text == again.text && reach == second_reach,
            mecha_core::wait::UNSTABLE_CHECK
        );
        reading.taint.merge(again.taint);
        reading.taint.untrusted = true;
        return Ok((reading, reach));
    }
    let (first, reach) = sample_check(&candidate, None, claim).await?;
    if !preview {
        tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
        let (again, _) = sample_check(&candidate, Some(&reach), claim).await?;
        anyhow::ensure!(first.text == again.text, mecha_core::wait::UNSTABLE_CHECK);
    }
    Ok((first, reach))
}

/// Delay creation of the durable workspace until all checks have passed.
pub(super) fn save_new_trigger(store: &TriggerStore, t: &mut Trigger) -> Result<()> {
    let browser = browser_on()?;
    if t.workspace.is_none() {
        store.validate_save(t, browser)?;
        t.workspace = Some(mecha_core::work::ensure(&t.name)?);
    }
    store.save(t, browser)
}

async fn sample_check(t: &Trigger, reach: Option<&CheckReach>, claim: Option<&RunLock>) -> Sample {
    use std::os::fd::{AsFd, AsRawFd};
    let input = serde_json::to_string(&(&t.name, t, reach)).map_err(|_| Failure::Unavailable)?;
    let mut cmd = tokio::process::Command::new(super::serve::json_child_exe());
    cmd.args(["trigger", "check"]);
    if let Some(dir) = super::serve::child_cwd() {
        cmd.current_dir(dir);
    }
    if let Some(claim) = claim {
        let fd = claim.as_fd().as_raw_fd();
        cmd.env("MECHA_CHECK_LOCK", fd.to_string());
        // SAFETY: fcntl is async-signal-safe. Only the forked child loses
        // CLOEXEC and the borrow of claim spans the spawn.
        unsafe {
            cmd.pre_exec(move || {
                if libc::fcntl(fd, libc::F_SETFD, 0) == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
    }
    match super::serve::json_child_within(cmd, CHECK_CHILD_TIMEOUT.as_secs(), Some(&input)).await {
        Ok(value) => serde_json::from_value(value).unwrap_or(Err(Failure::Unavailable)),
        Err(e) if e.is::<tokio::time::error::Elapsed>() => Err(Failure::Timeout),
        Err(_) => Err(Failure::Unavailable),
    }
}

/// Covers every return, including a cancelled future or a failed ledger
/// write. The attempt holds its claim until after this guard drops.
struct LiveFire<'a>(&'a TriggerStore, &'a str);

impl Drop for LiveFire<'_> {
    fn drop(&mut self) {
        self.0.clear_running(self.1);
    }
}

async fn wait_for_check_stop(store: &TriggerStore, name: &str, stop: Option<&CancellationToken>) {
    loop {
        if store.cancel_requested(name) || stop.is_some_and(CancellationToken::is_cancelled) {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
}

fn stop_check(store: &TriggerStore, record: &mut RunRecord) -> Result<bool> {
    record.status = RunStatus::Stopped;
    record.stop_cause = Some(mecha_core::agent::StopCause::Stopped);
    record.finished_at = Some(Utc::now());
    record.summary = "Stopped while checking.".into();
    store.append_run(record)?;
    Ok(false)
}

async fn fire(
    global: &GlobalOpts,
    store: &TriggerStore,
    t: &Trigger,
    mut attempt: Attempt,
    stop: Option<&CancellationToken>,
) -> Result<bool> {
    let checking = attempt
        .record
        .slot
        .filter(|_| !attempt.record.manual && t.check.is_some());
    if let Some(slot) = checking {
        store.mark_checking(&t.name, slot)?;
    } else {
        let _ = store.mark_running(&t.name, attempt.record.slot);
    }
    let _live = LiveFire(store, &t.name);
    let tz = t.tz(config_tz());
    let mut plan = CheckPlan::load(store, t, &attempt.record, tz);
    if let Ok(Some(check)) = &mut plan {
        if check.needs_sample() {
            // Dropping json_child_within kills the child's process group.
            let result = tokio::select! {
                biased;
                _ = wait_for_check_stop(store, &t.name, stop) => {
                    return stop_check(store, &mut attempt.record);
                }
                result = sample_check(t, check.reach(), Some(attempt.claim())) => result,
            };
            if store.cancel_requested(&t.name) || stop.is_some_and(CancellationToken::is_cancelled)
            {
                return stop_check(store, &mut attempt.record);
            }
            match check.sample(store, t, result) {
                Ok(Some(bell)) => bell.post_best_effort(),
                Ok(None) => {}
                Err(e) => plan = Err(e),
            }
        }
    }
    if checking.is_some() {
        store.finish_check(&t.name)?;
        if store.cancel_requested(&t.name) || stop.is_some_and(CancellationToken::is_cancelled) {
            return stop_check(store, &mut attempt.record);
        }
    }
    let (check, opening) = match plan {
        Ok(Some(check)) if check.unchanged() => {
            store.record_unchanged(t, &mut attempt.record, tz, Utc::now())?;
            return Ok(false);
        }
        Ok(Some(check)) => {
            let opening = check.opening(t);
            (Some(check), opening)
        }
        Ok(None) => (None, Default::default()),
        Err(_) => {
            eprintln!("mecha: could not save or load check state for {}", t.name);
            (None, CheckPlan::failure(Failure::Unavailable))
        }
    };
    let record = &mut attempt.record;
    eprintln!("mecha: firing `{}`", t.name);
    // What the last run told the owner, when the file asks for it. Resolved
    // here, before the run, from the ledger and that run's transcript.
    let carried = if t.carry_last_answer {
        match Session::default_dir()
            .and_then(|sessions| last_answer(store, &sessions, t, t.tz(config_tz())))
        {
            Ok(Some((from, block))) => {
                record.carried_from = Some(from);
                Some(block)
            }
            Ok(None) => None,
            Err(e) => {
                // The run still happens: a briefing that repeats itself is
                // better than none. But it is said, here and in the ledger.
                eprintln!(
                    "mecha: trigger `{}` could not carry its last answer — {e:#}",
                    t.name
                );
                record.carry_error = Some(format!("{e:#}"));
                None
            }
        }
    } else {
        None
    };

    let mut user = first_turn(&t.prompt, carried);
    let (taint, block) = opening;
    if let Some(block) = block {
        user.content.push(mecha_core::Block::text(block));
    }
    let ran = run_agent(
        global,
        store,
        t,
        &mut attempt,
        (user, taint),
        check.as_ref(),
        stop,
    )
    .await;
    let record = &mut attempt.record;
    let notice = settle(t, record, ran, asked_question);
    delivery(t, record, notice, Utc::now()).await;
    if stop.is_some_and(CancellationToken::is_cancelled) {
        attempt.progress.disqualify();
    }
    attempt.finish(store, Utc::now());
    store.append_run(&attempt.record)?;
    post_notification(&attempt.record);
    if let Some(check) = check {
        if check.commit(store, t).is_err() {
            eprintln!("mecha: could not advance the baseline for {}", t.name);
        }
    }
    Ok(true)
}

/// Run only after settlement, including when a quiet answer produced no
/// notice. Setup failures without a delivery keep their normal retry path.
async fn delivery(
    t: &Trigger,
    record: &mut RunRecord,
    mut notice: Option<String>,
    now: DateTime<Utc>,
) -> Option<String> {
    let mut carried = None;
    if t.list_asks && (notice.is_some() || record.is_quiet()) {
        // ISO week year can differ from calendar year. Use delivery time,
        // since a catch-up or retry can be for last week's slot.
        let key = now
            .with_timezone(&t.tz(config_tz()))
            .format("%G-W%V")
            .to_string();
        match super::asks::read(Some((record, &key)), now).await {
            Ok((list, week)) => {
                for gap in &list.gaps {
                    eprintln!("mecha: could not read {gap} in full for delivery");
                }
                let asks = list.briefing(now);
                if record.is_quiet() {
                    if let Some(asks) = &asks {
                        record.summary = first_line(asks);
                    } else if week.is_some() {
                        record.summary = "Weekly summary".into();
                    }
                }
                carried = week
                    .as_ref()
                    .map(|w| mecha_core::week::receipt(&key, w.whole));
                let footer = [asks, week.map(|w| w.text)]
                    .into_iter()
                    .flatten()
                    .collect::<Vec<_>>()
                    .join("\n\n");
                if !footer.is_empty() {
                    record.ask_briefing = Some(footer.clone());
                    notice = Some(match notice {
                        Some(text) if !text.trim().is_empty() => format!("{text}\n\n{footer}"),
                        _ => footer,
                    });
                }
            }
            Err(_) => eprintln!("mecha: could not read open asks for delivery"),
        }
    }
    if let Some(text) = &notice {
        record.notify_error = notify(t, &workspace_of(t), text);
        if record.notify_error.is_none() {
            record.week_of = carried;
        }
    }
    notice
}

/// Tell the owner about a run that concluded in a way that needs them
/// (`AUTOPILOT-DESIGN.md` §6). After the ledger row, which is the record;
/// this is the pointer to it, and failing to write it never fails the run.
/// It is said on stderr, where the daemon's journal keeps it: a run that
/// needed the owner and could not say so is the silence this exists to end.
///
/// The store resolves its own place under the mecha home, as the question
/// store beside it does. It is not derived from the trigger store's root:
/// `MECHA_TRIGGERS_DIR` moves that root alone, and the web app's reader
/// would then be looking at another log and showing an empty bell.
fn post_notification(record: &RunRecord) {
    let Some(notification) = Notification::of_trigger_run(record) else {
        return;
    };
    let posted = NotificationStore::open_default()
        .and_then(|notifications| notifications.post(&notification));
    if let Err(e) = posted {
        eprintln!(
            "mecha: trigger `{}` concluded {} and the notification could not be written: {e:#}",
            record.trigger, notification.conclusion
        );
    }
}

/// The question a parked run asked, from the store, for its notice.
fn asked_question(id: &str) -> String {
    QuestionStore::open_existing_default()
        .and_then(|store| store.get(id).ok())
        .map(|q| q.asked().to_string())
        .unwrap_or_default()
}

/// Record how a run ended, and say what the owner is to be sent, if
/// anything. A run that parked a question is `Waiting` however it ended: the
/// question is open and answerable, so a bookkeeping failure after the park
/// (a transcript write) keeps its error beside the waiting status rather
/// than hiding the question behind `Error` with nothing sent (review of
/// #904).
fn settle(
    t: &Trigger,
    record: &mut RunRecord,
    ran: Result<String>,
    asked: impl Fn(&str) -> String,
) -> Option<String> {
    match (ran, record.question_id.clone()) {
        // The run asked and ended there (A1): waiting on the owner, not
        // finished, and the delivery says so — a briefing that arrives as the
        // run's last words would read as its answer.
        (ran, Some(id)) => {
            record.status = RunStatus::Waiting;
            let asked = asked(&id);
            record.summary = first_line(&format!("waiting on you: {asked}"));
            let text = match ran {
                // The token is never the owner's reading, here either.
                Ok(text) if text.trim() == mecha_core::conclusion::QUIET_TOKEN => {
                    NOTHING_TO_REPORT.to_string()
                }
                Ok(text) => text,
                Err(e) => {
                    record.error = Some(format!("{e:#}"));
                    eprintln!(
                        "mecha: trigger `{}` asked a question, then failed — {e:#}",
                        t.name
                    );
                    String::new()
                }
            };
            Some(waiting_notice(t, &asked, &text))
        }
        (Ok(text), None) => {
            record.status = RunStatus::Ok;
            record.record_quiet_token(&text);
            if record.is_quiet() {
                record.summary = "nothing to report".into();
                return None;
            }
            // The token matched and the run may not go quiet (it read
            // outside content, was refused something, or was run by hand).
            // The owner is told in words; the harness's token never
            // reaches a delivery, a summary or a card.
            let text = if record.quiet_token == Some(true) {
                NOTHING_TO_REPORT.to_string()
            } else {
                text
            };
            // The status stays `ok`: it accounts for the slot, and the
            // schedule and the carry both read it. What the owner is told is
            // another matter. A run the wall clock or a ceiling ended left a
            // partial answer, and one whose send was refused did not reach
            // who it meant to; delivered bare, either reads as the answer.
            let has_text = !text.trim().is_empty();
            let Some((note, notice)) = ending_notice(t, record, has_text) else {
                record.summary = first_line(&text);
                return Some(text);
            };
            if has_text {
                record.summary = first_line(&format!("{note}: {}", first_line(&text)));
                Some(format!("{notice}\n\n{text}"))
            } else {
                record.summary = first_line(&note);
                Some(notice)
            }
        }
        (Err(e), None) => {
            record.status = RunStatus::Error;
            record.error = Some(format!("{e:#}"));
            eprintln!("mecha: trigger `{}` failed — {e:#}", t.name);
            None
        }
    }
}

/// The ledger summary prefix and the delivery's opening line, both from
/// the record's [`Conclusion`]. A staged draft is the outbox's to show.
fn ending_notice(t: &Trigger, record: &RunRecord, has_text: bool) -> Option<(String, String)> {
    let ending = record.ending_in(Session::default_dir().ok().as_deref());
    let note = match ending.conclusion {
        Conclusion::Blocked => {
            let reason = match ending.blocked_sends {
                0 => "every call it made was refused".to_string(),
                1 => "1 send was refused".to_string(),
                n => format!("{n} sends were refused"),
            };
            return Some((
                format!("blocked, {reason}"),
                format!("The `{}` run finished, but {reason}.", t.name),
            ));
        }
        Conclusion::Incomplete => match record.stop_cause {
            Some(cause) => format!("incomplete, it {}", cause.describe()),
            None => "incomplete".to_string(),
        },
        // A run that failed and still came back `Ok` (`StopCause::NoOutput`:
        // the loop returns an outcome with empty text). Its ledger status is
        // `ok` and, delivered bare, it is an empty message. A failure whose
        // status is `error` never reaches this: that is `settle`'s other arm.
        Conclusion::Failed => match record.stop_cause {
            Some(cause) => format!("failed, it {}", cause.describe()),
            None => "failed".to_string(),
        },
        _ => return None,
    };
    let tail = if has_text {
        "What follows is what it left."
    } else {
        "It left nothing."
    };
    let notice = format!(
        "The `{}` run did not finish cleanly ({note}). {tail}",
        t.name
    );
    Some((note, notice))
}

/// What `notify` is handed when the run ended on a question: that it is
/// waiting, and where to answer, ahead of the question and the run's last
/// words. The question is the model's prose, as the answer it would
/// otherwise deliver is.
fn waiting_notice(t: &Trigger, asked: &str, text: &str) -> String {
    let mut out = format!(
        "The `{}` run has a question for you and is waiting on your answer — answer it in \
         the web app, Tasks → Review; the run carries on as your turn in its chat.\n",
        t.name
    );
    if !asked.trim().is_empty() {
        out.push_str(&format!("\n{}\n", asked.trim()));
    }
    if !text.trim().is_empty() {
        out.push_str(&format!("\nWhere it got to:\n\n{}\n", text.trim()));
    }
    out
}

/// "Switch now" cancels `fire` — this fire's own handle — and nothing above it:
/// cancelling the daemon's stop token ended the whole scheduler, and the unit
/// does not restart a clean exit (review of D13). With a reason, `Stopped`, as
/// every other holder records it: the bare token recorded `Interrupted`, the
/// unknown-which cause (review of #350).
fn stop_this_fire_on_switch_now(held: &mecha_core::hold::Held, fire: &CancelHandle) {
    let fire = fire.clone();
    held.on_cancel(move || fire.cancel(mecha_core::agent::CancelReason::Stopped));
}

/// How many earlier `ok` runs a carry looks back through for one that ended
/// with an answer. One night cut short should not lose the thread when the
/// night before is on disk; a week of them is a finding, not a search.
const CARRY_LOOKBACK: usize = 7;

/// The block a carrying trigger's next run starts with, and the session it
/// was read from.
///
/// `Ok(None)` only when this trigger has no earlier `ok` or `waiting` run
/// with a transcript: a first run has nothing to carry and that is not a fault.
/// Every other way of carrying nothing is an `Err` — the newest such runs
/// all ended without an answer, or their transcripts are gone — because a
/// briefing quietly back to repeating itself must be told apart, in the
/// ledger, from one that never carried.
///
/// The ledger is read from its tail (`scan_runs_rev`): one torn line from
/// months ago fails the whole-file parse, and would switch the carry off for
/// good over a row that has nothing to do with it.
fn last_answer(
    store: &TriggerStore,
    sessions: &std::path::Path,
    t: &Trigger,
    tz: chrono_tz::Tz,
) -> Result<Option<(String, String)>> {
    let mut candidates: Vec<RunRecord> = Vec::new();
    let mut finished = 0;
    store.scan_runs_rev(|row| {
        // A run that ended on a question carries too, once answered: its
        // transcript's last words are the answer. Unanswered, a park usually
        // ends on a lone `ask_user` call with nothing to carry, so a waiting
        // row is looked at but never spends the lookback the finished runs
        // are counted against — a trigger that asks most nights would
        // otherwise fill it and drop the thread (review of #904). An `Error`
        // run still does not carry.
        let carries = matches!(row.status, RunStatus::Ok | RunStatus::Waiting);
        // A token has no answer to carry, even if the owner requested
        // the run by hand. It spends none of the lookback.
        if row.trigger == t.name
            && carries
            && row.session_id.is_some()
            && row.quiet_token != Some(true)
        {
            if row.status == RunStatus::Ok {
                finished += 1;
            }
            candidates.push(row);
        }
        finished < CARRY_LOOKBACK && candidates.len() < 2 * CARRY_LOOKBACK
    })?;
    // The scan stopped on the cap rather than on the lookback or the
    // ledger's start: every row read may be an unanswered park with a
    // finished answer behind them, so "nothing to carry" would be a guess.
    let capped = finished < CARRY_LOOKBACK && candidates.len() >= 2 * CARRY_LOOKBACK;
    if candidates.is_empty() {
        return Ok(None);
    }
    // Newest first. The first reason met is the one reported: it is why the
    // run the owner would expect to be carried was not.
    let mut first_reason: Option<String> = None;
    for run in &candidates {
        let id = run.session_id.clone().unwrap_or_default();
        let read = Session::find(sessions, &id).and_then(|path| Session::read(&path));
        let reason = match read {
            Ok(transcript) => match carried_block(run, &transcript, tz) {
                Some(block) => return Ok(Some((id, block))),
                // Still waiting on the owner, nothing said yet: not a fault,
                // and not a reason to report — the run did as A1 designed.
                None if run.status == RunStatus::Waiting => continue,
                None => match &run.stop_cause {
                    Some(cause) => {
                        format!("run {id} was cut short ({cause:?}) with no answer to carry")
                    }
                    None => format!("run {id} ended with no answer to carry"),
                },
            },
            Err(e) => format!("run {id}'s transcript could not be read: {e:#}"),
        };
        first_reason.get_or_insert(reason);
    }
    // Only unanswered questions so far: nothing to carry, and no fault —
    // unless the scan was cut short, which is said, never read as a first
    // run (review of #904).
    let Some(reason) = first_reason else {
        if capped {
            anyhow::bail!(
                "the last {} runs all ended on questions not yet answered, so no earlier \
                 answer was looked for",
                candidates.len()
            );
        }
        return Ok(None);
    };
    anyhow::bail!(
        "{reason}; none of the last {} runs had an answer",
        candidates.len()
    )
}

/// The carried block for `run`, read from its transcript. `None` when that
/// run's last word was empty.
///
/// Untrusted is any of three: the ledger row says so, the session's merged
/// taint says so, or **the session recorded no taint covering the answer**
/// (`TaintTimeline::covering` is `None`). The first two both default to
/// clean when the record was never written, so on their own a run recorded
/// before taint was reads as a clean one — and unknown is never clean.
fn carried_block(
    run: &RunRecord,
    transcript: &mecha_core::session::Transcript,
    tz: chrono_tz::Tz,
) -> Option<String> {
    let messages = &transcript.convo.messages;
    let at = messages
        .iter()
        .rposition(|m| m.role == mecha_core::Role::Assistant)?;
    let answer = messages[at].text();
    if answer.trim().is_empty() {
        return None;
    }
    let recorded = transcript.taint_timeline.covering(at);
    let untrusted = run.taint.untrusted
        || transcript.convo.taint.untrusted
        || recorded.is_none_or(|t| t.untrusted);
    Some(mecha_core::trigger::render_last_answer(
        run.finished_at.unwrap_or(run.started_at),
        tz,
        untrusted,
        &answer,
    ))
}

/// What a trigger run has read before its first request.
///
/// Two things can be in the first turn that the owner did not write. A
/// carried answer arms at the fold, from the stem the harness chose: the
/// same rule a resume reads off the transcript. And **a prompt nobody read**
/// (`Trigger::prompt_taint`: a conversation that had read outside content
/// proposed the job, and its chat's auto setting accepted it) is itself what
/// that conversation had read, so the run starts as one that has read it.
/// That is the whole of what lets auto accept such a proposal: the interlock
/// then refuses this run a send to an address a model names once private
/// data is in play, whatever the prompt says.
fn first_taint(t: &Trigger, first: &Message) -> mecha_core::agent::Taint {
    let mut taint = mecha_core::agent::Taint::default();
    taint.arm_for_content(std::slice::from_ref(first));
    if let Some(carried) = t.prompt_taint {
        taint.merge(carried);
    }
    taint
}

/// Puts a run's first turn on the conversation and on the record, with what
/// it has read by then ([`first_taint`]).
///
/// **A carried mark is written before the prompt it marks**, not after and
/// not only at the run's closing checkpoint: a transcript with no taint
/// record reads clean, so the other order leaves one append — a full disk,
/// a kill — between an unread prompt on the record and anything saying so,
/// and a run picked up from there would start with both legs clear. Written
/// first, every prefix of the file that holds the prompt holds its mark. A
/// failed append fails the run: a run that cannot record what it read does
/// not start.
fn open_run(session: &Session, convo: &mut Conversation, t: &Trigger, user: Message) -> Result<()> {
    convo.taint.merge(first_taint(t, &user));
    if t.prompt_taint.is_some() || t.check.is_some() {
        session.append(&Record::Taint(convo.taint))?;
    }
    convo.push(user.clone());
    session.append(&Record::Message(user))?;
    Ok(())
}

/// A trigger run's first turn: the prompt, and beside it — as its own block,
/// because a stem is matched at the start of one — what the last run said.
fn first_turn(prompt: &str, carried: Option<String>) -> Message {
    let mut user = Message::user(format!(
        "{prompt}\n\n(From the harness: If there is nothing to report, reply with exactly {} and nothing else.)",
        mecha_core::conclusion::QUIET_TOKEN
    ));
    if let Some(block) = carried {
        user.content.push(mecha_core::Block::text(block));
    }
    user
}

fn run_options(global: &GlobalOpts, t: &Trigger) -> GlobalOpts {
    // Empty normally selects the default registry. A page-only proposal
    // with no allowed reads must get only the interpreter in its child.
    // restrict_to_check_reads removes the interpreter from the model.
    let tools = if t.watches_page() && t.proposal.is_some() && t.tools.is_empty() {
        vec!["code".into()]
    } else {
        t.tools.clone()
    };
    GlobalOpts {
        provider: t.provider.clone().or_else(|| global.provider.clone()),
        model: t.model.clone().or_else(|| global.model.clone()),
        // The trigger's own policy, never the config's `ask` — see the module
        // docs on trigger.rs. `ask` stays expressible and means "read-only plus
        // a denial that says so", which is what ModeApprover already does.
        yes: t.permission_mode == mecha_core::config::PermissionMode::Allow,
        read_only: t.permission_mode == mecha_core::config::PermissionMode::ReadOnly,
        max_turns: t.max_turns,
        max_output_tokens: t.max_output_tokens,
        max_cost: t.max_cost_usd,
        tools_from_trigger: !tools.is_empty(),
        tools,
        tool_profile: t.tool_profile,
        // Default closed: a scheduled run carries only the skills its file
        // names. See `Trigger::skills` for why this is the opposite of the
        // `tools` allowlist directly above it.
        skills: t.skills.clone(),
        no_skills: t.skills.is_empty(),
        no_mcp: t.no_mcp,
        no_browse: global.no_browse || t.browse_refusal().is_some(),
        global_config_only: true,
        surface: Some(mecha_core::session::SessionKind::Trigger),
        ..GlobalOpts::default()
    }
}

async fn run_agent(
    global: &GlobalOpts,
    store: &TriggerStore,
    t: &Trigger,
    attempt: &mut Attempt,
    (user, check_taint): (Message, mecha_core::agent::Taint),
    check: Option<&CheckPlan>,
    stop: Option<&CancellationToken>,
) -> Result<String> {
    // The global config only — a scheduled run must not inherit the tool
    // surface of whatever repository the daemon was started in.
    let cfg = mecha_core::config::Config::load_global()?;
    // This fire's own token: a child of the daemon's, so a SIGTERM reaches
    // the run (see where it is handed to the run below) — and made here, so
    // "switch now" can cancel *this fire* and nothing above it. Cancelling
    // `stop` itself would end the daemon, and the unit does not restart a
    // clean exit (review of D13).
    let token = stop.map(CancellationToken::child_token).unwrap_or_default();
    // D13: this fire holds the router its run will use until it returns,
    // taken before the observation below. A shutdown while it waits out a
    // switch stops the wait.
    let provider = t.provider.as_deref().or(global.provider.as_deref());
    let what = format!("trigger {}", t.name);
    let progress = &attempt.progress;
    let _held = tokio::select! {
        held = crate::follow::hold_router(&cfg, provider, &what) => held.inspect_err(|_| progress.disqualify())?,
        _ = token.cancelled() => anyhow::bail!("stopped while waiting for a model switch"),
    };

    attempt.check_retry(store, Utc::now())?;

    // The daemon outlives every run it starts, so the snapshot `main` took is
    // the model loaded when the *daemon* started. A scheduled run follows the
    // owner's pick as it stands now (`provider::router`, D12) — and before
    // the cost cap, which must price the entry this run will use, not the one
    // resident when the daemon started (found on review).
    // The daemon's own `--model`/`--provider`, if it was given one, still
    // pins every fire; a trigger's own fields pin through `prepare_tools`.
    let follows = global.model.is_none() && global.provider.is_none();
    // The fire's own fields name what it runs, as they do for the hold
    // above and the run's opts below: a trigger pinned to a model-less entry
    // is asked for it, and one naming its model is not advised (review of
    // #637).
    let line = mecha_core::provider::router::CommandLine {
        provider,
        model: t.model.is_some() || global.model.is_some(),
    };
    for warning in mecha_core::provider::router::observe_for(&cfg, follows, line).await {
        eprintln!("mecha: {warning}");
    }
    check_cost_cap(t)?;

    let base = cfg.agent.resolve_system_prompt()?.unwrap_or_default();
    let system = if base.is_empty() {
        UNATTENDED.to_string()
    } else {
        format!("{base}\n\n{UNATTENDED}")
    };

    // `add` writes the workspace down, but triggers authored before it did are
    // on disk with the field unset — and unset is exactly the case that jailed
    // to `$HOME`. Resolve it here too, so an existing trigger is fixed by
    // upgrading rather than by remembering to edit it.
    let workspace = match &t.workspace {
        Some(w) => w.clone(),
        None => mecha_core::work::ensure(&t.name)?,
    };

    // The trigger itself is the run's goal (`APPRAISAL-WIRING-DESIGN.md`
    // S1), parsed once for the match and the anchor.
    let trigger_goal = super::run::structural_pointer(format!("trigger:{}", t.name));
    let opts = GlobalOpts {
        system: Some(system),
        workspace: Some(workspace),
        // Match lessons against the same trigger pointer seeded below.
        goal: trigger_goal.clone(),
        ..run_options(global, t)
    };

    // Not interactive: no terminal approver. `ask_user` is registered below,
    // over the question store rather than a person (A1).
    let mut prepared = setup::prepare(&opts, false).await?;
    attempt.check_retry(store, Utc::now())?;

    // Setup has applied this trigger's tool list to the global config.
    // Say why once, only when the browser would otherwise be offered.
    if cfg!(target_os = "linux")
        && !global.no_browse
        && mecha_core::feature::switched_on(&prepared.config, mecha_core::feature::Feature::Browser)
        && prepared.config.tools.registers("browse")
    {
        if let Some(why) = t.browse_refusal() {
            eprintln!("mecha: trigger `{}`: browse not registered — {why}", t.name);
        }
    }

    let session = Session::create(
        &Session::default_dir()?,
        SessionMeta {
            id: Session::new_id(),
            created_at: Utc::now(),
            provider: prepared.provider_name.clone(),
            model: prepared.model.clone(),
            workspace: prepared.workspace.clone(),
            title: Some(format!("trigger: {}", t.name)),
            kind: Some(mecha_core::session::SessionKind::Trigger),
        },
    )?;
    attempt.record.session_id = Some(session.meta.id.clone());
    // The marker `fire` wrote names this transcript now that it exists, so
    // an answer to an *older* fire's question is not refused as though this
    // run had asked it, and Tasks → Background can open the running row's
    // chat (review of #904). Not fatal: a marker naming no session makes
    // the answer door refuse, which is the side to fail on.
    if let Err(e) = store.name_session(&t.name, &session.meta.id) {
        eprintln!(
            "mecha: trigger `{}` could not name its session on its run marker — {e:#}",
            t.name
        );
    }
    // **A trigger may ask** (`ASSISTANT-FOLLOW-THROUGH-DESIGN.md` §Unattended
    // runs ask, A1). Nobody is there to answer, so asking parks the question
    // on this run's own session and ends the run — no seat or prefix held
    // while it waits — and answering it in the web app resumes the
    // conversation there as the owner's own turn (A2: `resume = chat`).
    // A store that cannot be opened leaves the tool out and the run as it
    // was: asking would then be a question nobody could ever see.
    let asker = match QuestionStore::default_root().and_then(QuestionStore::open) {
        Ok(store) => {
            let asker = std::sync::Arc::new(
                ParkingAsker::new(std::sync::Arc::new(store), &session.meta.id, None)
                    .resuming(Resume::Chat)
                    .from_trigger(&t.name),
            );
            prepared.agent.registry_mut().insert(std::sync::Arc::new(
                mecha_core::tool::ask::AskUserTool::new(std::sync::Arc::clone(&asker)
                    as std::sync::Arc<dyn mecha_core::tool::ask::Asker>),
            ));
            Some(asker)
        }
        Err(e) => {
            eprintln!(
                "mecha: trigger `{}` cannot ask a question this run — the question store: {e:#}",
                t.name
            );
            None
        }
    };
    if t.watches_page() {
        prepared
            .agent
            .restrict_to_check_reads(check.and_then(CheckPlan::reach));
    }
    // After the insert, never before: `RunConfig::of` reads the registry at
    // call time, and the record must hold the surface the run had.
    session.append(&Record::Config(RunConfig::of(
        &prepared.agent,
        &prepared.config,
        &prepared.provider_name,
        &prepared.levers_off,
        Some(&prepared.rules),
    )))?;
    if let Some(route) = &prepared.agent.context().outbox {
        route.set_session_id(&session.meta.id);
    }
    prepared.agent.ctx_mut().browse_session = Some(session.meta.id.clone());
    // The trigger's name is its producer, so `message_send` to this name
    // reaches tomorrow's run of it — and this run claims whatever was left
    // for it since last time. Unattended, so the resolved inbound default is
    // accept; the marker is what `mecha msg agents` answers with.
    if let Some(mb) = &prepared.mailbox {
        mb.attach(&t.name, &session.meta.id);
    }

    // A fresh conversation, so nothing — including taint — carries over from
    // yesterday's run of the same trigger, unless the trigger's file asks for
    // its last answer (`carry_last_answer`). Then exactly that carries, as
    // its own block beside the prompt, and that run's taint with it.
    let mut convo = Conversation::new();
    // The trigger itself is the run's goal (`APPRAISAL-WIRING-DESIGN.md` S1):
    // the owner wrote the file, so the pointer is structural, never a
    // model's. What the trigger serves further up — its optional charter
    // `serves` — stays on the trigger file and is read from there.
    super::run::seed_goal_anchor(&mut convo, trigger_goal, Some(&session))?;
    convo.taint.merge(check_taint);
    open_run(&session, &mut convo, t, user)?;
    let recorded = convo.messages.clone();

    // The timeout cancels rather than aborts: the run stops at the next safe
    // point and keeps its partial answer, exactly as Ctrl-C does. Killing the
    // future would throw away the work and leave a tool mid-call.
    //
    // A child of the daemon's stop token, so a SIGTERM reaches the run itself
    // rather than only the loop around it. Without that, shutdown would take
    // however long the run had left — up to the trigger's whole timeout — and
    // systemd would SIGKILL it, losing the partial answer and the ledger row
    // that says what happened.
    let mut cx = RunContext::clone(prepared.agent.context()).with_cancel(token.clone());
    // The situation brief (B1, 1h), after the anchor is seeded: recorded on
    // the run, and delivered into its first user turn only behind
    // `[agent] situation_brief` (3a). The board is read here, by the
    // harness, through this run's own surface — never by the model.
    // That read does not bar a retry: it changes nothing, the model never
    // asked for it, and every attempt makes it again. With the board on,
    // counting it would leave no fire able to retry at all.
    setup::brief_run(
        &prepared.agent,
        &prepared.config,
        &prepared.provider_name,
        &mut cx,
        &convo,
        Some(&session.meta.id),
        setup::BRIEF_BOARD_TIMEOUT,
    )
    .await;
    // The three ways a trigger run ends early say which they are: the
    // wall-clock limit and the daemon's own stop (a SIGTERM to the
    // scheduler, reaching this run through the child token above) are the
    // process's, not the owner's word, so they record `Shutdown`; a cancel
    // by request is the owner and records `Stopped`. The daemon's stop
    // arrives on the *parent* token with no reason of its own, so the timer
    // task watches it and says `Shutdown` before the child fires — otherwise
    // a service restart mid-run recorded the unknown-which `Interrupted`,
    // indistinguishable from a cancel nobody classified (found on review).
    let handle = cx.cancel_handle().expect("with_cancel just set it");
    // Registered here, where the handle exists: the hold's watcher polls a
    // file, so a "switch now" that landed earlier is still seen.
    if let Some(h) = &_held {
        stop_this_fire_on_switch_now(h, &handle);
    }
    let limit = t
        .timeout_duration()
        .to_std()
        .unwrap_or(std::time::Duration::from_secs(1200));
    let timer = {
        let handle = handle.clone();
        let parent = stop.cloned();
        tokio::spawn(async move {
            let shutdown = async {
                match &parent {
                    Some(p) => p.cancelled().await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                _ = tokio::time::sleep(limit) => handle.cancel(mecha_core::agent::CancelReason::Shutdown),
                _ = shutdown => handle.cancel(mecha_core::agent::CancelReason::Shutdown),
                _ = handle.cancelled() => {}
            }
        })
    };

    // The third way a run can stop: someone asked it to, from another process
    // — `mecha trigger cancel`, or the TUI. Polling a file rather than taking
    // a signal, because this run may *be* the daemon's process and a SIGTERM
    // there would stop the whole scheduler. Two seconds is well under human
    // patience and costs one `stat` per tick.
    let canceller = {
        let handle = handle.clone();
        let store = TriggerStore::open_default()?;
        let name = t.name.clone();
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = handle.cancelled() => return,
                    _ = tokio::time::sleep(std::time::Duration::from_secs(2)) => {
                        if store.cancel_requested(&name) {
                            eprintln!("mecha: trigger `{name}` cancelled by request");
                            handle.cancel(mecha_core::agent::CancelReason::Stopped);
                            return;
                        }
                    }
                }
            }
        })
    };

    if let Some(check) = check {
        check.observe(&mut cx);
    }
    progress.observe(&mut cx);
    let outcome = match attempt.check_retry(store, Utc::now()) {
        Ok(()) => {
            let events = store.markers().events(&t.name, &session.meta.id);
            prepared.agent.run_in(&cx, &mut convo, Some(events)).await
        }
        Err(e) => Err(e),
    };
    progress.ended(&cx, &convo);
    token.cancel();
    let _ = timer.await;
    let _ = canceller.await;

    let record = &mut attempt.record;
    // The question, before anything that can fail: a run that parked is
    // waiting on the owner however the rest of the bookkeeping goes. The
    // taint stamp only sharpens what the park already recorded.
    if let Some(asker) = &asker {
        record.question_id = asker.parked().first().cloned();
        asker.stamp_taint(convo.taint);
    }
    session.record_run(&recorded, &convo)?;
    // The ledger row says a run errored; the session says so too.
    if let Err(e) = &outcome {
        let _ = session.record_run_error(
            mecha_core::session::RunErrorClass::of(e),
            mecha_core::session::FailedTurn::Kept,
        );
    }
    session.append(&Record::Taint(convo.taint))?;
    if let Some(mb) = &prepared.mailbox {
        mb.detach(&session.meta.id);
    }

    let outcome = match outcome {
        Ok(o) => o,
        Err(e) => {
            let cx = prepared.agent.context();
            cx.hooks
                .session_end(&session.meta.id, &session.path, &cx.tools.workspace)
                .await;
            return Err(e);
        }
    };
    session.append(&Record::Summary {
        usage: outcome.usage.clone(),
        turns: outcome.turns,
    })?;
    session.record_outcome(&outcome)?;

    record.turns = outcome.turns;
    record.cost_usd = outcome.cost_usd;
    record.blocked_sends = outcome.blocked_sends;
    // A declared check the harness ran is not a call the model made
    // (`step::CHECK_TRACE`), and `RunStats::of_run` leaves it out of the same
    // four counts. They must agree: a conclusion compares refused calls
    // with all calls, and a ledger row and a transcript that count
    // differently would conclude the same run two ways.
    let calls = || {
        outcome
            .tool_calls
            .iter()
            .filter(|c| c.name != mecha_core::step::CHECK_TRACE)
    };
    record.staged = calls().filter(|c| c.staged).count() as u32;
    record.tool_calls = calls().count() as u32;
    // `unknown` counts: naming a tool that does not exist is the environment
    // refusing the call, and it costs the same turn. A denial does not — a
    // policy said no, which is the harness working — and that exclusion must
    // be written out, because a denied trace sets `is_error` as well. Without
    // it the shipped read-only `morning` trigger, which denies every call
    // outside its allowlist, raises a doctor finding for behaving correctly.
    record.tool_errors = calls()
        .filter(|c| c.unknown || (c.is_error && !c.denied))
        .count() as u32;
    record.tool_denied = Some(calls().filter(|c| c.denied).count() as u32);
    record.ended_on_failed_call = outcome.ended_on_failed_call;
    record.taint = outcome.taint;
    // Recorded only when it is news: `Completed` is the ordinary case, and a
    // field that is always set is a field nobody reads.
    record.stop_cause = (outcome.stop_cause != mecha_core::agent::StopCause::Completed)
        .then_some(outcome.stop_cause);

    // Same as every other front-end: closing the session is what feeds
    // reflect-on-close, so a trigger's runs are mined like any other.
    let cx = prepared.agent.context();
    cx.hooks
        .session_end(&session.meta.id, &session.path, &cx.tools.workspace)
        .await;

    if outcome.stop_cause.is_early() {
        eprintln!(
            "mecha: trigger `{}` {} — the answer may be incomplete",
            t.name,
            outcome.stop_cause.describe()
        );
    }
    Ok(outcome.text)
}

/// Where a run of this trigger is jailed, and therefore where `notify` runs.
/// Resolved the same way `run_agent` resolves it, so the two cannot disagree
/// about which directory the answer belongs beside.
fn workspace_of(t: &Trigger) -> std::path::PathBuf {
    t.workspace
        .clone()
        .or_else(|| mecha_core::work::ensure(&t.name).ok())
        .unwrap_or_else(|| std::path::PathBuf::from("."))
}

/// Delivery. An observer, like a `post_tool` hook: its failure never fails the
/// run, because the answer is already safe in the transcript.
///
/// It does, however, go **into the ledger** rather than only onto stderr. This
/// is the same argument `stop_cause` exists for: a run whose delivery failed
/// records as plain `ok`, and a trigger that has quietly not rendered its
/// briefing for a week looks exactly like one that works. Nobody reads
/// `journalctl` for a thing that is supposed to be unattended. Returns `None`
/// when there was nothing to do or it worked.
///
/// Run **in the run's workspace**, which is what hooks already do and what
/// `notify` should always have done. It inherited the daemon's directory
/// instead — and the shipped unit sets `WorkingDirectory=%h`, so every notify
/// command had to spell out an absolute path or write into the home directory.
/// That is how the morning briefing ended up doing `mkdir -p ~/.mecha/briefings
/// && cat > …`, dumping its output somewhere outside every path jail where no
/// later run could read it back.
fn notify(t: &Trigger, workspace: &std::path::Path, text: &str) -> Option<String> {
    let command = t.notify.as_ref()?;
    let spawned = std::process::Command::new("sh")
        .arg("-c")
        .arg(command)
        .current_dir(workspace)
        .stdin(std::process::Stdio::piped())
        .spawn();
    let mut child = match spawned {
        Ok(c) => c,
        Err(e) => {
            let failure = format!("failed to start: {e}");
            eprintln!("mecha: notify command for `{}` {failure}", t.name);
            return Some(failure);
        }
    };
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(text.as_bytes());
    }
    match child.wait() {
        Ok(status) if !status.success() => {
            // 127 is a command that is not on `PATH`, which is the failure this
            // reporting was added for: a systemd unit gives its children a
            // minimal environment, so a `notify` calling anything installed in
            // `~/.cargo/bin` works by hand and not under the daemon.
            let hint = if status.code() == Some(127) {
                " — 127 usually means a command was not found on PATH"
            } else {
                ""
            };
            let failure = format!("exited {status}{hint}");
            eprintln!("mecha: notify command for `{}` {failure}", t.name);
            Some(failure)
        }
        Err(e) => {
            let failure = format!("failed: {e}");
            eprintln!("mecha: notify command for `{}` {failure}", t.name);
            Some(failure)
        }
        _ => None,
    }
}

// ------------------------------------------------------------------ printing

fn local(at: DateTime<Utc>, tz: Tz) -> String {
    at.with_timezone(&tz)
        .format("%a %-d %b %H:%M %Z")
        .to_string()
}

fn human_gap(d: chrono::Duration) -> String {
    let secs = d.num_seconds().abs();
    if secs < 60 {
        format!("{secs}s")
    } else if secs < 3600 {
        format!("{}m", secs / 60)
    } else if secs < 86_400 {
        format!("{}h {}m", secs / 3600, (secs % 3600) / 60)
    } else {
        format!("{}d {}h", secs / 86_400, (secs % 86_400) / 3600)
    }
}

fn first_line(text: &str) -> String {
    let line = text
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("")
        .trim();
    if line.chars().count() > 100 {
        format!("{}…", line.chars().take(100).collect::<String>())
    } else {
        line.to_string()
    }
}

fn indent(text: &str) -> String {
    text.lines()
        .map(|l| format!("  {l}"))
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    /// "Switch now" cancels the fire, never the daemon — measured on the
    /// tokens: cancelling the daemon's stop token ended the whole scheduler,
    /// and the unit does not restart a clean exit (review of D13).
    #[tokio::test]
    async fn switch_now_cancels_the_fire_and_not_the_daemon() {
        // Under the environment lock: a serve test points $TMPDIR at a
        // directory it deletes, which took this test's hold file with it —
        // its watcher then saw the hold gone and never cancelled.
        let home = crate::testenv::HomeGuard::new("fire-switch-now");
        let holds = mecha_core::hold::Holds::new(home.dir.join("holds"));
        let daemon = CancellationToken::new();
        // The fire's context as `run_agent` builds it: a child of the daemon.
        let cx = RunContext::new(
            mecha_core::tool::ToolCtx::default(),
            std::sync::Arc::new(mecha_core::tool::ModeApprover {
                mode: mecha_core::config::PermissionMode::ReadOnly,
            }),
        )
        .with_cancel(daemon.child_token());
        let fire = cx.cancel_handle().unwrap();
        let held = holds
            .try_hold("http://127.0.0.1:8080", "trigger t")
            .unwrap()
            .unwrap();
        super::stop_this_fire_on_switch_now(&held, &fire);
        assert_eq!(holds.cancel_holders("http://127.0.0.1:8080"), 1);
        tokio::time::timeout(std::time::Duration::from_secs(5), fire.cancelled())
            .await
            .expect("switch now never reached the fire");
        assert!(!daemon.is_cancelled(), "switch now stopped the daemon");
        assert_eq!(
            cx.cancel_stop_cause(),
            mecha_core::agent::StopCause::Stopped,
            "a fire stopped by switch now recorded the unknown-which cause"
        );
        drop(held);
    }

    /// The unit has to name the binary that printed it, by absolute path.
    ///
    /// A unit saying `ExecStart=mecha` resolves against whatever PATH systemd
    /// happens to have, which is rarely the one the person installing it had —
    /// and a scheduler pointed at a different binary than the one printing its
    /// own unit is the version-skew trap that cost 2026-08-21, one layer down.
    #[test]
    fn the_printed_unit_names_this_binary_absolutely() {
        let unit = super::systemd_unit().unwrap();
        let exe = std::env::current_exe().unwrap();
        let exe = exe.display().to_string();
        assert!(
            unit.contains(&format!("ExecStart={exe} trigger daemon")),
            "unit must name this binary by absolute path:\n{unit}"
        );
        for required in ["[Unit]", "[Service]", "[Install]", "WantedBy="] {
            assert!(unit.contains(required), "missing {required}:\n{unit}");
        }
        // Linger, because a user unit dies at logout otherwise and the
        // symptom is a scheduler that works until you close the ssh session.
        assert!(unit.contains("enable-linger"), "{unit}");
    }

    use super::*;
    use clap::CommandFactory;

    #[tokio::test]
    async fn page_child_requires_both_strings_and_stops_at_the_reply_limit() {
        use mecha_core::interpreter::Page;
        async fn reply(json: &str, limit: usize) -> Result<Result<Page, Failure>> {
            let mut cmd = tokio::process::Command::new("cat");
            cmd.arg("-");
            crate::commands::serve::json_child_reply(cmd, 5, Some(json), Some(limit)).await
        }
        let json = r#"{"Ok":{"page":"<p>ok</p>","page_text":"ok"}}"#;
        let input = reply(json, json.len()).await.unwrap().unwrap();
        assert_eq!(input.page, "<p>ok</p>");
        assert_eq!(input.page_text, "ok");
        assert!(reply(json, json.len() - 1).await.is_err());
        for incomplete in [
            r#"{"Ok":"old text"}"#,
            r#"{"Ok":{"page_text":"ok"}}"#,
            r#"{"Ok":{"page":"<p>ok</p>"}}"#,
            r#"{"Ok":{"page":"ok","page_text":null}}"#,
        ] {
            assert!(reply(incomplete, 1024).await.is_err(), "{incomplete}");
        }
    }

    #[test]
    fn page_only_proposal_never_restores_the_default_tools() {
        let mut t = Trigger::new("basket", "@hourly".parse().unwrap(), "Report");
        t.proposal = Some("offer".into());
        t.check = Some(ScheduleCheck {
            address: Some("https://example.org/".into()),
            watching: "stock".into(),
            program: "page".into(),
        });
        assert_eq!(run_options(&GlobalOpts::default(), &t).tools, ["code"]);
        t.check.as_mut().unwrap().address = None;
        assert!(run_options(&GlobalOpts::default(), &t).tools.is_empty());
    }

    #[tokio::test]
    async fn trigger_add_checks_the_project_and_leaves_the_opening_unchanged() -> Result<()> {
        use crate::testenv::{GraphBin, HomeGuard};
        use clap::Parser;
        let home = HomeGuard::new("trigger-project");
        let _graph = GraphBin::new(
            &home,
            r#"echo '[{"node_id":"p1","name":"Basket","status":"active","layout":"list"}]'"#,
        );
        for id in ["Basket", "p1"] {
            let cli = crate::Cli::try_parse_from([
                "mecha",
                "trigger",
                "add",
                "basket",
                "--schedule",
                "@daily",
                "--prompt",
                "Count",
                "--project",
                id,
            ])?;
            let crate::Command::Trigger(args) = cli.command else {
                panic!()
            };
            let result = execute(&cli.global, args).await;
            if id == "Basket" {
                assert!(result.unwrap_err().to_string().contains("project"));
            } else {
                result?;
            }
        }
        let t = open()?.get("basket")?;
        assert_eq!(t.project.as_deref(), Some("p1"));
        // Edited by hand once the graph is gone: only a new id needs it.
        std::fs::remove_file(home.dir.join("graph"))?;
        let mut edited = t.clone();
        edited.prompt = "Count twice".into();
        check_new_project(&open()?, &edited)?;
        edited.project = Some("p2".into());
        assert!(check_new_project(&open()?, &edited).is_err());
        edited.project = None;
        check_new_project(&open()?, &edited)?;
        let plain = Trigger::new("basket", "@daily".parse()?, "Count");
        let opening = |t: &Trigger| {
            let message = first_turn(&t.prompt, None);
            (
                serde_json::to_vec(&message).unwrap(),
                first_taint(t, &message),
            )
        };
        assert_eq!(opening(&t), opening(&plain));
        Ok(())
    }

    #[test]
    fn cli_takes_programs_only_from_files_or_stdin() {
        use clap::Parser;
        for verb in ["run", "--manual"] {
            let cli = crate::Cli::try_parse_from(["mecha", "trigger", verb, "basket"]).unwrap();
            assert!(matches!(
                cli.command,
                crate::Command::Trigger(Args {
                    cmd: Some(Cmd::Run { .. })
                })
            ));
        }
        let parse = |args: &[&str]| {
            crate::Cli::try_parse_from(
                [
                    "mecha",
                    "trigger",
                    "add",
                    "basket",
                    "--schedule",
                    "@hourly",
                    "--prompt",
                    "Count",
                ]
                .into_iter()
                .chain(args.iter().copied()),
            )
        };
        assert!(matches!(
            parse(&["--list-asks"]).unwrap().command,
            crate::Command::Trigger(Args {
                cmd: Some(Cmd::Add(AddArgs {
                    list_asks: true,
                    ..
                }))
            })
        ));
        assert!(parse(&["--watching", "the count"]).is_err());
        assert!(parse(&["--program-file", "count.py"]).is_err());
        assert!(parse(&["--watching", "the count", "--program", "'six'"]).is_err());
        for file in ["count.py", "-"] {
            parse(&["--watching", "the count", "--program-file", file]).unwrap();
        }
    }

    #[tokio::test]
    async fn accepted_watch_skips_the_first_equal_slot_and_carries_both_sources_into_a_change() {
        use mecha_core::agent::Taint;
        use mecha_core::job_proposal::{self, JobProposalStore, ProposedCheck};
        let home = crate::testenv::HomeGuard::new("watch-fire");
        let proposals = JobProposalStore::open_default().unwrap();
        let store = TriggerStore::open_default().unwrap();
        let mut request = job_proposal::admit(
            "basket",
            "Cart count",
            "Report the change",
            "@hourly",
            chrono_tz::UTC,
            Utc::now(),
        )
        .unwrap();
        request.check = Some(ProposedCheck {
            check: ScheduleCheck {
                address: None,
                watching: "cart count".into(),
                program: "fs_list()".into(),
            },
            reading: Some(Reading {
                text: "six".into(),
                tools: vec!["fs_list".into()],
                taint: Taint {
                    private: true,
                    untrusted: false,
                },
            }),
            reach: serde_json::from_value(serde_json::json!({"check_tools":["fs_list"]})).unwrap(),
        });
        let p = proposals
            .propose(
                request,
                chrono_tz::UTC,
                "chat",
                Taint {
                    private: false,
                    untrusted: true,
                },
                Utc::now(),
            )
            .unwrap();
        crate::commands::proposed_jobs::accept_as(
            &proposals,
            &store,
            &p,
            job_proposal::Acceptance::Auto,
        )
        .unwrap();
        let t = store.get("basket").unwrap();
        assert_eq!(check_options(&t).unwrap().tools, ["fs_list", "code"]);
        let first = t.next_fire(Utc::now(), None).unwrap();
        let attempt = store
            .scheduled(&t, None, first, None)
            .claim(&store, &t, first, None)
            .unwrap()
            .unwrap();
        let mut plan = CheckPlan::load(&store, &t, &attempt.record, chrono_tz::UTC)
            .unwrap()
            .unwrap();
        let sample = |text: &str| Reading {
            text: text.into(),
            tools: vec!["fs_list".into()],
            taint: Default::default(),
        };
        let reach = plan.reach().unwrap().clone();
        assert_eq!(
            reach.workspace(),
            Some(&*t.workspace.as_ref().unwrap().canonicalize().unwrap())
        );
        plan.sample(&store, &t, Ok((sample("six"), reach.clone())))
            .unwrap();
        // If the slot tries to set up a model it cannot even load config.
        std::fs::write(home.dir.join("config.toml"), "[invalid").unwrap();
        assert!(!fire(&GlobalOpts::default(), &store, &t, attempt, None)
            .await
            .unwrap());
        let rows = store.runs().unwrap();
        assert_eq!(rows[0].status, RunStatus::Unchanged);
        assert!(rows[0].session_id.is_none());
        let row = RunRecord::started("basket", Some(first + chrono::Duration::hours(1)), false);
        let mut plan = CheckPlan::load(&store, &t, &row, chrono_tz::UTC)
            .unwrap()
            .unwrap();
        plan.sample(&store, &t, Ok((sample("seven"), reach)))
            .unwrap();
        assert!(!plan.unchanged());
        let (mut taint, block) = plan.opening(&t);
        assert!(taint.private && !taint.untrusted);
        let text = block.unwrap();
        assert!(
            text.contains("six") && text.contains("seven") && text.contains("untrusted-content")
        );
        taint.merge(first_taint(&t, &first_turn(&t.prompt, Some(text))));
        assert!(taint.trifecta_armed());
        // A seeded watch keeps a failure through an edit like any other.
        let row = RunRecord::started("basket", Some(first + chrono::Duration::hours(2)), false);
        let mut plan = CheckPlan::load(&store, &t, &row, chrono_tz::UTC)
            .unwrap()
            .unwrap();
        plan.sample(&store, &t, Err(Failure::Timeout)).unwrap();
        let mut reworded = t.clone();
        reworded.prompt = "Report it briefly".into();
        let failures = store.check_failures(&reworded, chrono_tz::UTC).unwrap();
        assert_eq!(failures.unwrap().count, 1);
    }

    #[tokio::test]
    async fn only_an_equal_reading_stops_before_model_setup() {
        let home = crate::testenv::HomeGuard::new("schedule-fire");
        // The first operation of run_agent fails, before any provider.
        std::fs::write(home.dir.join("config.toml"), "[invalid").unwrap();
        assert!(mecha_core::config::Config::load_global().is_err());
        let store = TriggerStore::open_default().unwrap();
        let mut t = morning();
        t.timezone = Some("UTC".into());
        t.check = Some(ScheduleCheck {
            address: None,
            watching: "the count".into(),
            program: "'six'".into(),
        });
        store.save(&t, false).unwrap();
        let first: DateTime<Utc> = "2031-05-02T07:00:00Z".parse().unwrap();
        let sample = |value: &str| {
            Ok((
                Reading {
                    text: value.into(),
                    tools: vec![],
                    taint: Default::default(),
                },
                CheckReach::default(),
            ))
        };
        let mut cx = RunContext::new(
            Default::default(),
            std::sync::Arc::new(mecha_core::tool::ModeApprover {
                mode: PermissionMode::ReadOnly,
            }),
        );
        for (i, reading) in [
            sample("six"),
            sample("six"),
            sample("seven"),
            Err(Failure::Timeout),
        ]
        .into_iter()
        .enumerate()
        {
            let now = first + chrono::Duration::days(i as i64);
            let attempt = store
                .scheduled(&t, store.last_scheduled().unwrap().get(&t.name), now, None)
                .claim(&store, &t, now, None)
                .unwrap()
                .unwrap();
            let mut plan = CheckPlan::load(&store, &t, &attempt.record, chrono_tz::UTC)
                .unwrap()
                .unwrap();
            plan.sample(&store, &t, reading).unwrap();
            if i == 0 {
                // Seed the first successful run. The rest exercise a clock
                // restarting between sampling and dispatching a slot.
                plan.observe(&mut cx);
                cx.response_received
                    .as_ref()
                    .unwrap()
                    .store(true, std::sync::atomic::Ordering::Relaxed);
                store.append_run(&attempt.record).unwrap();
                plan.commit(&store, &t).unwrap();
                continue;
            }
            let ran = fire(&GlobalOpts::default(), &store, &t, attempt, None)
                .await
                .unwrap();
            assert_eq!(ran, i != 1);
            assert!(store.live_marker(&t.name).unwrap().is_none());
            assert!(!store.root().join("locks/morning.running").exists());
            let rows = store.runs().unwrap();
            assert_eq!(rows.len(), i + 1);
            assert_eq!(
                rows[i].status,
                if ran {
                    RunStatus::Error
                } else {
                    RunStatus::Unchanged
                }
            );
            assert!(rows[i].session_id.is_none());
        }
    }

    #[tokio::test]
    async fn setup_refusals_are_typed_and_never_forward_arbitrary_details() {
        let home = crate::testenv::HomeGuard::new("check-off");
        std::fs::write(home.dir.join("config.toml"), "[features]\ncode=false\n").unwrap();
        let mut t = morning();
        t.no_mcp = true;
        t.check = Some(ScheduleCheck {
            address: None,
            watching: "the count".into(),
            program: "'six'".into(),
        });
        let error = run_sample(&t, None).await.unwrap_err();
        assert_eq!(setup_failure(&error), Failure::CodeOff);
        t.workspace = Some(home.dir.join("not-there"));
        let error = run_sample(&t, None).await.unwrap_err();
        assert_eq!(setup_failure(&error), Failure::WorkspaceMoved);
        // A link in the path is not a move. The same link pointed at another
        // folder is, for a check that has a saved reading.
        let folders = mecha_core::testdir::TestDir::new("check-link");
        for name in ["one", "two"] {
            std::fs::create_dir(folders.join(name)).unwrap();
        }
        let link = folders.join("link");
        std::os::unix::fs::symlink(folders.join("one"), &link).unwrap();
        t.workspace = Some(link.clone());
        let error = run_sample(&t, None).await.unwrap_err();
        assert_eq!(setup_failure(&error), Failure::CodeOff);
        let one = folders.join("one").canonicalize().unwrap();
        let saved: CheckReach =
            serde_json::from_value(serde_json::json!({ "check_workspace": one })).unwrap();
        let error = run_sample(&t, Some(&saved)).await.unwrap_err();
        assert_eq!(setup_failure(&error), Failure::CodeOff);
        std::fs::remove_file(&link).unwrap();
        std::os::unix::fs::symlink(folders.join("two"), &link).unwrap();
        let error = run_sample(&t, Some(&saved)).await.unwrap_err();
        assert_eq!(setup_failure(&error), Failure::WorkspaceMoved);
        assert_eq!(
            setup_failure(&anyhow::anyhow!("outside text")),
            Failure::Unavailable
        );
    }

    #[tokio::test]
    async fn a_schedule_check_gets_only_its_own_read_tools_and_workspace() {
        let _home = crate::testenv::HomeGuard::new("schedule-read");
        let workspace = mecha_core::testdir::TestDir::new("schedule-files");
        let mut t = morning();
        t.workspace = Some(workspace.canonicalize().unwrap());
        t.no_mcp = true;
        t.check = Some(ScheduleCheck {
            address: None,
            watching: "the count".into(),
            program: "'six'".into(),
        });
        for mode in [
            PermissionMode::ReadOnly,
            PermissionMode::Ask,
            PermissionMode::Allow,
        ] {
            t.permission_mode = mode;
            for limited in [true, false] {
                t.tools = if limited {
                    vec!["fs_list".into()]
                } else {
                    vec![]
                };
                let opts = check_options(&t).unwrap();
                assert!(opts.no_code_library && opts.no_browse && opts.global_config_only);
                assert_eq!(opts.read_only, mode == PermissionMode::ReadOnly);
                assert_eq!(opts.yes, mode == PermissionMode::Allow);
                let tools = setup::prepare_tools(&opts, false).await.unwrap();
                assert_eq!(tools.workspace, *t.workspace.as_ref().unwrap());
                assert!(tools.registry.get("fs_list").is_some());
                assert_eq!(tools.registry.get("fs_read").is_none(), limited);
            }
        }
    }

    #[test]
    fn scheduled_browse_requires_the_owners_prompt_and_no_carry() {
        use mecha_core::feature::{set_switch, Feature};
        use mecha_core::followup::Acceptance;
        use mecha_core::harness::Lever;
        let mut cfg = mecha_core::config::Config::default();
        set_switch(&mut cfg, Feature::Browser, true);
        let global = GlobalOpts::default();
        let check = |t: &Trigger, withheld: bool| {
            let opts = run_options(&global, t);
            assert_eq!(opts.no_browse, withheld);
            assert_eq!(
                setup::levers_off(&opts, &cfg).contains(&Lever::Browse),
                // Where there is a browser: Linux, and a Mac (step 7).
                withheld || !cfg!(any(target_os = "linux", target_os = "macos"))
            );
        };

        let mut t = Trigger::new("daily", "@daily".parse().unwrap(), "Read the title");
        check(&t, false);
        // BRM9 refuses a scheduled run whose browser cannot start by this
        // mark alone (`setup::browse_skipped`); without it the run reads as
        // one someone watches, and would go on without the page.
        assert_eq!(
            run_options(&global, &t).surface,
            Some(mecha_core::session::SessionKind::Trigger)
        );
        let off = GlobalOpts {
            no_browse: true,
            ..GlobalOpts::default()
        };
        assert!(run_options(&off, &t).no_browse);
        t.carry_last_answer = true;
        check(&t, true);
        t.carry_last_answer = false;
        t.proposal = Some("proposal-1".into());
        check(&t, true);
        for by in [Acceptance::Auto, Acceptance::Unknown, Acceptance::Owner] {
            t.accepted_by = Some(by);
            check(&t, by != Acceptance::Owner);
        }
        t.tools = vec!["browse".into()];
        t.carry_last_answer = true;
        check(&t, true);
    }

    /// The join between a run's ledger row and the bell: a run that failed
    /// lands in the log the web app reads, under the mecha home. A done run
    /// and a repeated failure of the same slot stay quiet.
    #[test]
    fn a_failed_scheduled_run_lands_in_the_log_the_bell_reads() {
        let home = crate::testenv::HomeGuard::new("trigger-notifies");
        let reader = || {
            NotificationStore::at(NotificationStore::root_under(&home.dir))
                .list(10)
                .unwrap()
        };

        let mut done = RunRecord::started("morning", None, false);
        done.status = RunStatus::Ok;
        post_notification(&done);
        let mut by_hand = RunRecord::started("check", None, true);
        post_notification(&by_hand);
        assert_eq!(reader().items.len(), 0);

        by_hand.status = RunStatus::Error;
        post_notification(&by_hand);
        let manual = reader();
        assert_eq!(manual.unread, 1);
        assert_eq!(manual.items.len(), 1);
        let n = &manual.items[0].notification;
        assert_eq!(n.started_by, mecha_core::notification::StartedBy::Owner);
        assert_eq!(n.source, mecha_core::notification::Source::Schedule);
        assert_eq!(n.conclusion, Conclusion::Failed);

        let mut failed = RunRecord::started("morning", Some(Utc::now()), false);
        failed.status = RunStatus::Error;
        post_notification(&failed);
        failed.attempt = Some(2);
        failed.started_at += chrono::Duration::minutes(5);
        post_notification(&failed);
        let listing = reader();
        assert_eq!(listing.unread, 2);
        assert_eq!(
            listing
                .items
                .iter()
                .filter(|n| n.notification.name == "morning")
                .count(),
            1
        );
    }

    #[test]
    fn a_failed_delivery_reaches_the_bell_without_failing_the_slot() {
        let home = crate::testenv::HomeGuard::new("trigger-delivery");
        let t = trigger_with_notify("exit 3");
        let mut row = RunRecord::started(&t.name, None, false);
        row.notify_error = notify(&t, &home.dir, "42");
        assert!(row.notify_error.is_some());
        assert_eq!(row.status, RunStatus::Ok);
        post_notification(&row);

        let bell = NotificationStore::at(NotificationStore::root_under(&home.dir));
        let listing = bell.list(10).unwrap();
        assert_eq!(listing.unread, 1);
        assert_eq!(listing.items[0].notification.conclusion, row.conclusion());
    }

    /// A trigger store and a sessions directory in one scratch place.
    /// The third value is the guard: the place is removed when it drops.
    fn carry_home(
        name: &str,
    ) -> (
        TriggerStore,
        std::path::PathBuf,
        mecha_core::testdir::TestDir,
    ) {
        let dir = mecha_core::testdir::TestDir::new(&format!("trigger-carry-{name}"));
        let store = TriggerStore::open(dir.join("triggers")).unwrap();
        let sessions = dir.join("sessions");
        (store, sessions, dir)
    }

    /// One finished run of `morning`: its transcript written as the runner
    /// writes one, and its ledger row. `taint` is what the session records
    /// after the answer; `None` writes no taint record at all.
    fn ran(
        store: &TriggerStore,
        sessions: &std::path::Path,
        when: &str,
        answer: &str,
        taint: Option<mecha_core::agent::Taint>,
    ) -> String {
        ran_as(store, sessions, when, answer, taint, RunStatus::Ok)
    }

    /// [`ran`], with the row's status.
    fn ran_as(
        store: &TriggerStore,
        sessions: &std::path::Path,
        when: &str,
        answer: &str,
        taint: Option<mecha_core::agent::Taint>,
        status: RunStatus,
    ) -> String {
        let session = Session::create(
            sessions,
            SessionMeta {
                id: Session::new_id(),
                created_at: Utc::now(),
                provider: "scripted".into(),
                model: "scripted".into(),
                workspace: sessions.to_path_buf(),
                title: None,
                kind: Some(mecha_core::session::SessionKind::Trigger),
            },
        )
        .unwrap();
        session
            .append(&Record::Message(Message::user("brief me")))
            .unwrap();
        session
            .append(&Record::Message(Message::assistant(vec![
                mecha_core::Block::text(answer),
            ])))
            .unwrap();
        if let Some(taint) = taint {
            session.append(&Record::Taint(taint)).unwrap();
        }
        let mut row = RunRecord::started("morning", None, false);
        row.started_at = when.parse().unwrap();
        row.session_id = Some(session.meta.id.clone());
        row.taint = taint.unwrap_or_default();
        row.status = status;
        store.append_run(&row).unwrap();
        session.meta.id.clone()
    }

    fn morning() -> Trigger {
        Trigger::new("morning", "0 7 * * *".parse().unwrap(), "brief me")
    }

    #[tokio::test]
    async fn asks_change_delivery_only_even_when_the_model_stays_quiet() {
        use mecha_core::{conclusion::QUIET_TOKEN, notification::Notification, questions::Resume};
        let home = crate::testenv::HomeGuard::new("asks-delivery");
        let mut t = morning();
        let mut row = RunRecord::started("morning", Some(Utc::now()), false);
        row.tool_denied = Some(0);
        let notice = settle(&t, &mut row, Ok(QUIET_TOKEN.into()), |_| unreachable!());
        assert!(notice.is_none() && row.is_quiet());
        let before = Notification::of_trigger_run(&row);
        t.list_asks = true;
        assert!(delivery(&t, &mut row, None, Utc::now()).await.is_none());
        assert!(row.is_quiet());
        let store = QuestionStore::open(home.dir.join("questions")).unwrap();
        let q = store
            .park_as(
                Resume::Chat,
                "Private question?",
                vec![],
                "sky",
                None,
                None,
                Default::default(),
                None,
                Some("fog".into()),
            )
            .unwrap();
        assert!(delivery(&morning(), &mut row, None, Utc::now())
            .await
            .is_none());
        let text = delivery(&t, &mut row, None, Utc::now()).await.unwrap();
        assert_eq!(text, "1 thing waiting on you\ntell · fog · waiting 0m");
        assert_eq!(row.ask_briefing.as_deref(), Some(text.as_str()));
        assert!(!row.is_quiet());
        assert_eq!(row.quiet_token, Some(true));
        assert_eq!(Notification::of_trigger_run(&row), before);
        let mut normal = RunRecord::started("morning", Some(Utc::now()), false);
        let notice = settle(&t, &mut normal, Ok("Rain".into()), |_| unreachable!());
        assert_eq!(
            delivery(&t, &mut normal, notice, Utc::now()).await.unwrap(),
            format!("Rain\n\n{text}")
        );
        assert_eq!(normal.summary, "Rain");
        assert_eq!(t.prompt, morning().prompt);
        store.dismiss(&q.id).unwrap();
        assert_eq!(
            delivery(
                &t,
                &mut RunRecord::started("morning", None, false),
                Some("Rain".into()),
                Utc::now()
            )
            .await
            .as_deref(),
            Some("Rain")
        );
    }

    #[tokio::test]
    async fn week_is_spent_only_by_delivery_in_the_local_iso_week() {
        use mecha_core::conclusion::QUIET_TOKEN;
        let home = crate::testenv::HomeGuard::new("week-delivery");
        let store = open().unwrap();
        let mut t = morning();
        t.workspace = Some(home.dir.clone());
        t.timezone = Some("America/New_York".into());
        t.list_asks = true;
        // Monday in UTC can still be Sunday here. The clock springs
        // forward on March 14, so next Monday arrives an hour earlier.
        for (when, fail, expected) in [
            ("2026-12-30T13:00:00Z", true, Some("2026-W53")),
            ("2026-12-31T13:00:00Z", false, Some("2026-W53")),
            ("2027-01-01T13:00:00Z", false, None),
            ("2027-01-04T04:59:00Z", false, None),
            ("2027-01-04T05:00:00Z", false, Some("2027-W01")),
            ("2027-03-08T05:00:00Z", false, Some("2027-W10")),
            ("2027-03-15T03:59:00Z", false, None),
            ("2027-03-15T04:00:00Z", false, Some("2027-W11")),
        ] {
            let now: DateTime<Utc> = when.parse().unwrap();
            let slot = now - chrono::Duration::hours(2);
            let mut prior = RunRecord::started("lights", Some(slot), false);
            prior.started_at = slot;
            store.append_run(&prior).unwrap();
            let mut row = RunRecord::started("morning", Some(slot), false);
            row.started_at = slot;
            row.tool_denied = Some(0);
            t.notify = fail.then(|| "exit 3".into());
            let notice = settle(&t, &mut row, Ok(QUIET_TOKEN.into()), |_| unreachable!());
            let text = delivery(&t, &mut row, notice, now).await;
            assert_eq!(text.is_some(), expected.is_some(), "{when}");
            assert_eq!(row.notify_error.is_some(), fail);
            assert_eq!(row.week_of.as_deref(), expected.filter(|_| !fail));
            if let Some(text) = text {
                assert!(text.starts_with("Past 7 days\nmecha did"), "{text}");
                assert!(!row.is_quiet());
                assert_eq!(row.summary, "Weekly summary");
            }
            store.append_run(&row).unwrap();
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn week_follows_the_asks_and_never_reaches_the_next_prompt() -> Result<()> {
        use crate::testenv::{GraphBin, HomeGuard};
        use mecha_core::{notification::StartedBy, workflow::WorkflowStore};
        use std::fs;
        let home = HomeGuard::new("week-prompt");
        let graph = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../eval/fixtures/board_server.py");
        fs::write(home.dir.join("config.toml"),format!(
            "[features]\ngraph=true\n[[mcp]]\nname=\"graph\"\ncommand=\"python3\"\nargs=[{graph:?}]\n[mcp.env]\nMECHA_FIXTURE_DIR={:?}\n",home.dir
        ))?;
        fs::write(
            home.dir.join("board.json"),
            r#"{"v":1,"next":3,"tasks":[
            {"id":"a","name":"Fold\ncranes","status":"done"},
            {"id":"b","name":"Sort pebbles","status":"next"}]}"#,
        )?;
        let _bin = GraphBin::new(
            &home,
            r#"[ "$*" = "task-log --json" ] || exit 2
cat "$MECHA_HOME/events""#,
        );
        let now = Utc::now();
        let then = now - chrono::Duration::hours(1);
        assert!(super::super::asks::week()
            .await?
            .unwrap()
            .contains("task log could not be read"));
        let mut partial = morning();
        partial.list_asks = true;
        let mut row = RunRecord::started("morning", Some(now), false);
        let text = delivery(&partial, &mut row, Some("Rain".into()), now).await;
        assert!(text.unwrap().contains("task log could not be read"));
        let key = now.format("%G-W%V").to_string();
        assert_eq!(row.week_of, Some(format!("{key} partial")), "still owed");
        // One more try, and then the week is spent. Another store, so the
        // rest of this test starts with the week owed.
        let ledger = home.dir.join("triggers");
        open()?.append_run(&row)?;
        for sent in [Some(key), None] {
            let mut next = RunRecord::started("morning", Some(now), false);
            let text = delivery(&partial, &mut next, Some("Rain".into()), now).await;
            assert_eq!(text.unwrap() != "Rain", sent.is_some());
            assert_eq!(next.week_of, sent);
            open()?.append_run(&next)?;
        }
        fs::remove_dir_all(&ledger)?;
        fs::write(
            home.dir.join("events"),
            serde_json::json!([
                {"task_id":"a","kind":"status","at":then,"to":"done","actor":"owner"}
            ])
            .to_string(),
        )?;
        let work = WorkflowStore::default_store()?;
        for (id, by) in [("b", StartedBy::Manager), ("c", StartedBy::Owner)] {
            let run = work.start_task(id, "Pebbles", "fog", &home.dir, by, then)?;
            work.finish_task(id, run.run_id(), true, vec![], vec![], then)?;
        }
        let store = open()?;
        let sessions = Session::default_dir()?;
        let id = ran(&store, &sessions, &then.to_rfc3339(), "Rain", CLEAN);
        let mut row = RunRecord::started("morning", Some(now), false);
        row.session_id = Some(id.clone());
        let mut t = morning();
        t.carry_last_answer = true;
        let notice = settle(&t, &mut row, Ok("Rain".into()), |_| unreachable!());
        let preview = super::super::asks::week().await?.unwrap();
        assert_eq!(
            preview,
            "Past 7 days\nFinished (1)\nFold cranes\nStuck (1)\n\
            Sort pebbles · last run failed\nmecha did · 1 run (1 failed)"
        );
        QuestionStore::open(home.dir.join("questions"))?.park_as(
            Resume::Chat,
            "Private?",
            vec![],
            "sky",
            None,
            None,
            Default::default(),
            None,
            Some("fog".into()),
        )?;
        assert_eq!(delivery(&t, &mut row, notice.clone(), now).await, notice);
        assert!(row.ask_briefing.is_none() && row.week_of.is_none());
        t.list_asks = true;
        let text = delivery(&t, &mut row, notice, Utc::now()).await.unwrap();
        assert!(
            text.starts_with("Rain\n\n1 thing waiting on you\n")
                && text.ends_with(&format!("\n\n{preview}")),
            "{text}"
        );
        assert_eq!(row.summary, "Rain");
        store.append_run(&row)?;
        let (from, block) = last_answer(&store, &sessions, &t, chrono_tz::UTC)?.unwrap();
        assert_eq!(from, id);
        let prompt = first_turn(&t.prompt, Some(block)).text();
        assert!(prompt.contains("Rain"));
        for secret in ["Fold cranes", "Sort pebbles", "Past 7 days"] {
            assert!(!prompt.contains(secret));
            assert!(!fs::read_to_string(Session::find(&sessions, &id)?)?.contains(secret));
        }
        Ok(())
    }

    fn armed_by(block: Option<String>) -> mecha_core::agent::Taint {
        let turn = first_turn("brief me", block);
        first_taint(&morning(), &turn)
    }

    /// A job whose prompt nobody read starts every run as one that has read
    /// what its conversation had read; a job without the mark starts clean,
    /// as the owner's own always have.
    #[test]
    fn a_job_whose_prompt_nobody_read_starts_its_run_having_read_it() {
        use mecha_core::agent::Taint;
        let turn = first_turn("brief me", None);
        assert_eq!(first_taint(&morning(), &turn), Taint::default());

        let both = Taint {
            private: true,
            untrusted: true,
        };
        let mut proposed = morning();
        proposed.prompt_taint = Some(both);
        let taint = first_taint(&proposed, &turn);
        assert_eq!(taint, both);
        assert!(taint.trifecta_armed());

        // Each leg as recorded: outside content alone does not arm private.
        proposed.prompt_taint = Some(Taint {
            private: false,
            untrusted: true,
        });
        let taint = first_taint(&proposed, &turn);
        assert!(taint.untrusted && !taint.private);
    }

    /// The mark is on the transcript *before* the prompt it marks, so no
    /// prefix of the file holds the unread prompt and reads clean: the
    /// transcript is cut after each record in turn and read back. An
    /// unmarked job writes no taint record at its start, as before. And
    /// `run_agent` opens its run through this door, ahead of the first
    /// request (a run cannot be fired here without a provider, so that one
    /// step is pinned in the source).
    #[test]
    fn a_carried_mark_is_recorded_before_the_prompt_it_marks() {
        use mecha_core::agent::Taint;
        let home = crate::testenv::HomeGuard::new("trigger-open-run");
        let sessions = home.dir.join("sessions");
        let open = |t: &Trigger| {
            let session = Session::create(
                &sessions,
                SessionMeta {
                    id: Session::new_id(),
                    created_at: Utc::now(),
                    provider: "scripted".into(),
                    model: "scripted".into(),
                    workspace: sessions.clone(),
                    title: None,
                    kind: Some(mecha_core::session::SessionKind::Trigger),
                },
            )
            .unwrap();
            let mut convo = Conversation::new();
            open_run(&session, &mut convo, t, first_turn(&t.prompt, None)).unwrap();
            (session, convo)
        };

        let both = Taint {
            private: true,
            untrusted: true,
        };
        let mut proposed = morning();
        proposed.prompt_taint = Some(both);
        let (session, convo) = open(&proposed);
        assert_eq!(convo.taint, both);
        assert_eq!(convo.messages.len(), 1);
        let text = std::fs::read_to_string(&session.path).unwrap();
        let mut cut = String::new();
        let mut saw_prompt = false;
        for line in text.lines() {
            cut.push_str(line);
            cut.push('\n');
            let read = Session::parse(&session.path, &cut).unwrap();
            if !read.convo.messages.is_empty() {
                saw_prompt = true;
                assert_eq!(
                    read.convo.taint, both,
                    "a prefix holds the prompt and not its mark"
                );
            }
        }
        assert!(saw_prompt);

        let (session, convo) = open(&morning());
        assert_eq!(convo.taint, Taint::default());
        let text = std::fs::read_to_string(&session.path).unwrap();
        assert!(
            !text
                .lines()
                .any(|l| matches!(serde_json::from_str::<Record>(l), Ok(Record::Taint(_)))),
            "a job without the mark starts with no taint record"
        );

        let src = include_str!("trigger.rs");
        let body = &src[src.find("async fn run_agent(").unwrap()..];
        let opened = body
            .find("open_run(&session, &mut convo, t, user)")
            .expect("run_agent opens its run through open_run");
        let ran = body.find(".run_in(&cx, &mut convo, Some(events))").unwrap();
        let armed = body.find("convo.taint.merge(check_taint)").unwrap();
        assert!(armed < opened && opened < ran);
    }

    const CLEAN: Option<mecha_core::agent::Taint> = Some(mecha_core::agent::Taint {
        private: false,
        untrusted: false,
    });

    #[test]
    fn a_carrying_trigger_s_first_turn_holds_the_last_answer_and_arms_for_it() {
        let (store, sessions, _home) = carry_home("holds");
        ran(
            &store,
            &sessions,
            "2026-03-01T12:00:00Z",
            "An older briefing.",
            CLEAN,
        );
        let id = ran(
            &store,
            &sessions,
            "2026-03-02T12:00:00Z",
            "Two meetings, and the grant report is due Friday.",
            CLEAN,
        );
        let (from, block) = last_answer(&store, &sessions, &morning(), chrono_tz::UTC)
            .unwrap()
            .expect("an answer to carry");
        assert_eq!(from, id, "the newest run is the one carried");

        let turn = first_turn("brief me", Some(block.clone()));
        assert_eq!(turn.content.len(), 2, "the prompt, then the block");
        assert!(turn.text().contains("the grant report is due Friday"));
        let taint = armed_by(Some(block));
        assert!(taint.private, "an answer written for the owner is private");
        assert!(
            !taint.untrusted,
            "the run it came from recorded itself clean"
        );
    }

    /// A run that parked and then failed its bookkeeping is still waiting,
    /// keeps its error, and still tells the owner a question is there.
    #[test]
    fn a_run_that_asked_then_failed_is_waiting_and_says_so() {
        let t = morning();
        let mut record = RunRecord::started("morning", None, false);
        record.question_id = Some("q-1".into());
        let notice = settle(
            &t,
            &mut record,
            Err(anyhow::anyhow!("the transcript could not be written")),
            |_| "Which room is the review in?".into(),
        )
        .expect("the owner is told");
        assert_eq!(record.status, RunStatus::Waiting);
        assert!(record
            .error
            .as_deref()
            .unwrap()
            .contains("could not be written"));
        assert!(
            notice.starts_with("The `morning` run has a question for you"),
            "{notice}"
        );
        assert!(notice.contains("Which room is the review in?"), "{notice}");
    }

    #[test]
    fn incomplete_and_failed_deliveries_say_what_the_run_left() {
        let t = morning();
        // A run its wall clock ended keeps `ok` for the slot, and the
        // delivery and the summary both say it is partial.
        let mut record = RunRecord::started("morning", None, false);
        record.stop_cause = Some(mecha_core::agent::StopCause::Shutdown);
        let notice = settle(&t, &mut record, Ok("Two meetings so far".into()), |_| {
            String::new()
        })
        .expect("the partial answer is still delivered");
        assert_eq!(record.status, RunStatus::Ok);
        assert_eq!(
            notice,
            "The `morning` run did not finish cleanly (incomplete, it was shut down). \
             What follows is what it left.\n\nTwo meetings so far"
        );
        assert!(
            record.summary.starts_with("incomplete"),
            "{}",
            record.summary
        );

        // A run that produced no answer comes back `Ok` with empty text. It
        // is said, and not delivered as an empty message.
        let mut record = RunRecord::started("morning", None, false);
        record.stop_cause = Some(mecha_core::agent::StopCause::NoOutput);
        let notice = settle(&t, &mut record, Ok(String::new()), |_| String::new())
            .expect("a run with no answer is still said");
        assert_eq!(record.status, RunStatus::Ok);
        assert_eq!(
            notice,
            "The `morning` run did not finish cleanly (failed, it produced no answer, \
             and did not recover when asked). It left nothing."
        );
        assert!(record.summary.starts_with("failed"), "{}", record.summary);
    }

    #[test]
    fn a_blocked_delivery_says_the_run_finished_and_what_was_refused() {
        let t = morning();
        for (sends, denied, reason) in [
            (1, 0, "1 send was refused"),
            (2, 0, "2 sends were refused"),
            (0, 2, "every call it made was refused"),
        ] {
            let mut record = RunRecord::started("morning", None, false);
            record.tool_calls = 2;
            record.tool_denied = Some(denied);
            record.blocked_sends = sends;
            let notice = settle(&t, &mut record, Ok("Two meetings".into()), |_| {
                String::new()
            })
            .unwrap();
            assert_eq!(
                notice,
                format!("The `morning` run finished, but {reason}.\n\nTwo meetings")
            );
            assert_eq!(record.summary, format!("blocked, {reason}: Two meetings"));
        }
    }

    #[test]
    fn a_token_cannot_hide_a_problem_or_an_ask() {
        use mecha_core::{agent::StopCause, conclusion::QUIET_TOKEN};
        for end in [
            Conclusion::Failed,
            Conclusion::Blocked,
            Conclusion::NeedsYou,
            Conclusion::Incomplete,
        ] {
            let mut row = RunRecord::started("morning", Some(Utc::now()), false);
            row.tool_denied = Some(0);
            match end {
                Conclusion::Failed => row.stop_cause = Some(StopCause::NoOutput),
                Conclusion::Blocked => row.blocked_sends = 1,
                Conclusion::NeedsYou => row.staged = 1,
                Conclusion::Incomplete => row.stop_cause = Some(StopCause::Shutdown),
                _ => unreachable!(),
            }
            let notice = settle(
                &morning(),
                &mut row,
                Ok(QUIET_TOKEN.into()),
                |_| unreachable!(),
            );
            assert!(notice.is_some() && !row.is_quiet());
            assert_eq!(Notification::of_trigger_run(&row).unwrap().conclusion, end);
        }
        // A run that read outside content answers the token: delivered in
        // words, and the token is in neither the delivery nor the summary.
        let mut row = RunRecord::started("morning", Some(Utc::now()), false);
        row.tool_denied = Some(0);
        row.taint.untrusted = true;
        let notice = settle(
            &morning(),
            &mut row,
            Ok(QUIET_TOKEN.into()),
            |_| unreachable!(),
        );
        assert!(!row.is_quiet());
        assert_eq!(notice.as_deref(), Some("Nothing to report."));
        assert_eq!(row.summary, "Nothing to report.");
        let mut row = RunRecord::started("morning", Some(Utc::now()), false);
        row.tool_denied = Some(0);
        row.question_id = Some("pending".into());
        let notice = settle(&morning(), &mut row, Ok(QUIET_TOKEN.into()), |_| {
            "Which day?".into()
        });
        let notice = notice.unwrap();
        assert!(notice.contains("Which day?") && !notice.contains(QUIET_TOKEN));
        assert!(!row.is_quiet());
        assert_eq!(
            Notification::of_trigger_run(&row).unwrap().conclusion,
            Conclusion::NeedsYou
        );
    }

    #[test]
    fn a_clean_answer_is_delivered_bare_and_an_error_sends_nothing() {
        let t = morning();
        let mut record = RunRecord::started("morning", None, false);
        let notice = settle(&t, &mut record, Ok("All quiet".into()), |_| String::new()).unwrap();
        assert_eq!(notice, "All quiet");
        assert_eq!(record.summary, "All quiet");

        // Without a question, a failure is an error and nothing is sent.
        let mut record = RunRecord::started("morning", None, false);
        assert!(settle(&t, &mut record, Err(anyhow::anyhow!("boom")), |_| {
            String::new()
        })
        .is_none());
        assert_eq!(record.status, RunStatus::Error);
    }

    /// An unanswered park, as the run leaves it: the last assistant message
    /// is the lone `ask_user` call.
    fn parked(store: &TriggerStore, sessions: &std::path::Path, when: &str) {
        let session = Session::create(
            sessions,
            SessionMeta {
                id: Session::new_id(),
                created_at: Utc::now(),
                provider: "scripted".into(),
                model: "scripted".into(),
                workspace: sessions.to_path_buf(),
                title: None,
                kind: Some(mecha_core::session::SessionKind::Trigger),
            },
        )
        .unwrap();
        session
            .append(&Record::Message(Message::user("brief me")))
            .unwrap();
        session
            .append(&Record::Message(Message::assistant(vec![
                mecha_core::Block::ToolUse {
                    id: "a1".into(),
                    name: "ask_user".into(),
                    input: serde_json::json!({"question": "Which room?"}),
                },
            ])))
            .unwrap();
        session.append(&Record::Taint(CLEAN.unwrap())).unwrap();
        let mut row = RunRecord::started("morning", None, false);
        row.started_at = when.parse().unwrap();
        row.session_id = Some(session.meta.id.clone());
        row.status = RunStatus::Waiting;
        row.question_id = Some("q-1".into());
        store.append_run(&row).unwrap();
    }

    /// A week of unanswered parks spends none of the lookback: the last
    /// finished answer behind them is still carried, and a trigger that has
    /// only ever parked has nothing to carry and no fault.
    #[test]
    fn unanswered_parks_spend_no_lookback_and_are_no_fault() {
        let (store, sessions, _home) = carry_home("parks");
        let id = ran(
            &store,
            &sessions,
            "2026-03-01T12:00:00Z",
            "The grant report is due Friday.",
            CLEAN,
        );
        for day in 2..=(1 + 2 * CARRY_LOOKBACK as u32 - 1) {
            parked(&store, &sessions, &format!("2026-03-{day:02}T12:00:00Z"));
        }
        let (from, block) = last_answer(&store, &sessions, &morning(), chrono_tz::UTC)
            .unwrap()
            .expect("the finished answer behind the parks");
        assert_eq!(from, id);
        assert!(block.contains("due Friday"));

        // One more park and the scan stops on its cap before the finished
        // run: said, never read as a first run.
        parked(
            &store,
            &sessions,
            &format!("2026-03-{:02}T12:00:00Z", 1 + 2 * CARRY_LOOKBACK as u32),
        );
        let err = last_answer(&store, &sessions, &morning(), chrono_tz::UTC).unwrap_err();
        assert!(
            format!("{err:#}").contains("questions not yet answered"),
            "{err:#}"
        );

        let (store, sessions, _home) = carry_home("parks-only");
        parked(&store, &sessions, "2026-03-02T12:00:00Z");
        assert!(
            last_answer(&store, &sessions, &morning(), chrono_tz::UTC)
                .unwrap()
                .is_none(),
            "only unanswered questions: nothing to carry, and no error"
        );
    }

    /// A run that parked a question is carried like a finished one: its
    /// answered transcript's last words are what the next briefing needs.
    #[test]
    fn a_run_that_waited_on_a_question_is_carried() {
        let (store, sessions, _home) = carry_home("waited");
        // Its only run parked a question: the old reader saw no `ok` run and
        // called this a first run with nothing to carry.
        let id = ran_as(
            &store,
            &sessions,
            "2026-03-02T12:00:00Z",
            "Moved the review to Thursday, as you said.",
            CLEAN,
            RunStatus::Waiting,
        );
        let (from, block) = last_answer(&store, &sessions, &morning(), chrono_tz::UTC)
            .unwrap()
            .expect("the waiting run is carried, not skipped as a first run");
        assert_eq!(from, id);
        assert!(block.contains("Moved the review to Thursday"));
    }

    #[test]
    fn a_trigger_that_does_not_carry_starts_clean_and_a_first_run_carries_nothing() {
        // The negative of the test above: the prompt alone arms nothing.
        let taint = armed_by(None);
        assert!(!taint.private && !taint.untrusted);
        // And a trigger with no earlier run is not a fault.
        let (store, sessions, _home) = carry_home("first");
        assert!(last_answer(&store, &sessions, &morning(), chrono_tz::UTC)
            .unwrap()
            .is_none());
    }

    #[test]
    fn the_last_run_s_taint_comes_with_its_answer() {
        let (store, sessions, _home) = carry_home("taint");
        let outside = mecha_core::agent::Taint {
            private: true,
            untrusted: true,
        };
        ran(
            &store,
            &sessions,
            "2026-03-02T12:00:00Z",
            "From a fetched page.",
            Some(outside),
        );
        let (_, block) = last_answer(&store, &sessions, &morning(), chrono_tz::UTC)
            .unwrap()
            .unwrap();
        let taint = armed_by(Some(block));
        assert!(taint.private && taint.untrusted);
    }

    #[test]
    fn a_run_that_recorded_no_taint_is_carried_as_untrusted() {
        // Recorded before taint was: the ledger row and the session's merged
        // taint both read clean, and neither is a record of anything.
        let (store, sessions, _home) = carry_home("unknown");
        ran(
            &store,
            &sessions,
            "2026-03-02T12:00:00Z",
            "From who knows where.",
            None,
        );
        let (_, block) = last_answer(&store, &sessions, &morning(), chrono_tz::UTC)
            .unwrap()
            .unwrap();
        assert!(armed_by(Some(block)).untrusted, "unknown is never clean");
    }

    #[test]
    fn the_carry_reads_the_ledger_s_tail_past_a_torn_old_line() {
        use std::io::Write;
        let (store, sessions, _home) = carry_home("torn");
        {
            let mut file = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(store.ledger_path())
                .unwrap();
            file.write_all(b"{\"trigger\": \"morning\xff\xfe\n")
                .unwrap();
        }
        ran(
            &store,
            &sessions,
            "2026-03-02T12:00:00Z",
            "Still here.",
            CLEAN,
        );
        assert!(store.runs().is_err(), "the whole-file read does fail on it");
        let carried = last_answer(&store, &sessions, &morning(), chrono_tz::UTC).unwrap();
        assert!(carried.is_some_and(|(_, block)| block.contains("Still here.")));
    }

    #[test]
    fn quiet_runs_do_not_spend_the_carry_lookback() {
        let (store, sessions, _home) = carry_home("quiet");
        let id = ran(
            &store,
            &sessions,
            "2031-04-01T07:00:00Z",
            "Two changes.",
            CLEAN,
        );
        for _ in 0..=CARRY_LOOKBACK {
            let mut r = RunRecord::started("morning", Some(Utc::now()), false);
            r.session_id = Some(Session::new_id());
            r.tool_denied = Some(0);
            r.record_quiet_token(mecha_core::conclusion::QUIET_TOKEN);
            store.append_run(&r).unwrap();
        }
        let (from, text) = last_answer(&store, &sessions, &morning(), chrono_tz::UTC)
            .unwrap()
            .unwrap();
        assert_eq!(from, id);
        assert!(text.contains("Two changes."));
    }

    #[test]
    fn a_night_cut_short_is_stepped_over_to_the_last_run_that_answered() {
        let (store, sessions, _home) = carry_home("stepped");
        let good = ran(
            &store,
            &sessions,
            "2026-03-01T12:00:00Z",
            "The real one.",
            CLEAN,
        );
        ran(&store, &sessions, "2026-03-02T12:00:00Z", "  ", CLEAN);
        let (from, block) = last_answer(&store, &sessions, &morning(), chrono_tz::UTC)
            .unwrap()
            .unwrap();
        assert_eq!(from, good);
        assert!(block.contains("The real one."));
    }

    #[test]
    fn runs_with_nothing_to_carry_are_an_error_and_not_a_first_run() {
        // Every earlier run said nothing: told apart from "never ran".
        let (store, sessions, _home) = carry_home("silent");
        let id = ran(&store, &sessions, "2026-03-02T12:00:00Z", "", CLEAN);
        let err = last_answer(&store, &sessions, &morning(), chrono_tz::UTC).unwrap_err();
        assert!(format!("{err:#}").contains(&format!("run {id} ended with no answer")));

        // And a transcript that is gone is said, by its id.
        let (store, sessions, _home) = carry_home("gone");
        let id = ran(
            &store,
            &sessions,
            "2026-03-02T12:00:00Z",
            "Deleted since.",
            CLEAN,
        );
        std::fs::remove_dir_all(&sessions).unwrap();
        let err = last_answer(&store, &sessions, &morning(), chrono_tz::UTC).unwrap_err();
        assert!(format!("{err:#}").contains(&format!("run {id}'s transcript could not be read")));
    }

    fn trigger_with_notify(command: &str) -> Trigger {
        let mut t = Trigger::new("t", "0 7 * * *".parse().unwrap(), "p");
        t.notify = Some(command.to_string());
        t
    }

    /// The failure that actually happened on the first real scheduled run: a
    /// systemd unit hands its children a minimal environment, so a `notify`
    /// calling anything installed by cargo exits 127 under the daemon while
    /// working perfectly by hand.
    ///
    /// The unit now sets `PATH`, which is the fix. This is the *reporting* —
    /// because the run itself succeeds either way, and a briefing that has
    /// quietly not rendered for a week has to look different from one that has.
    #[test]
    fn a_notify_that_could_not_run_is_reported_rather_than_swallowed() {
        let dir = std::env::temp_dir();

        let failure = notify(
            &trigger_with_notify("definitely-not-a-real-command-3f9a"),
            &dir,
            "the answer",
        )
        .expect("a command that is not on PATH has to be reported");
        assert!(failure.contains("127"), "{failure}");
        assert!(
            failure.contains("PATH"),
            "the hint names the actual cause: {failure}"
        );

        // A command that runs and fails is reported too, without the hint —
        // which would be a wrong explanation.
        let failure = notify(&trigger_with_notify("exit 3"), &dir, "x").unwrap();
        assert!(failure.contains("exit"), "{failure}");
        assert!(!failure.contains("PATH"), "{failure}");

        // And silence when it worked, or every successful run would carry a
        // line saying something went wrong.
        assert!(notify(&trigger_with_notify("true"), &dir, "x").is_none());
        assert!(notify(
            &Trigger::new("t", "0 7 * * *".parse().unwrap(), "p"),
            &dir,
            "x"
        )
        .is_none());
    }

    /// `notify` delivers the answer on stdin and runs **in the run's
    /// workspace**, which is what makes a relative path in the command mean the
    /// place the run's own files are.
    #[test]
    fn notify_writes_the_answer_into_the_runs_workspace() {
        let workspace = std::env::temp_dir().join(format!("mecha-notify-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&workspace);
        std::fs::create_dir_all(&workspace).unwrap();

        assert!(notify(
            &trigger_with_notify("cat > out.md"),
            &workspace,
            "the briefing"
        )
        .is_none());
        assert_eq!(
            std::fs::read_to_string(workspace.join("out.md")).unwrap(),
            "the briefing"
        );
        let _ = std::fs::remove_dir_all(&workspace);
    }

    /// A short flag that collides with a global one is a **runtime panic**, on
    /// the subcommand that has it and nowhere else — so `mecha trigger add`
    /// can be uninvokable while every other command works and the whole suite
    /// passes. That is what `-s` for `--schedule` did, colliding with the
    /// global `--system`. `debug_assert` runs clap's own consistency checks
    /// over the entire command tree; it costs one test and covers every
    /// subcommand this project will ever add.
    #[test]
    fn the_cli_has_no_conflicting_flags() {
        crate::Cli::command().debug_assert();
    }

    #[test]
    fn the_unattended_preamble_says_the_three_things_that_change_the_answer() {
        // Each of these corresponds to a way an unattended run goes wrong: it
        // asks a question nobody will answer, it reports a staged draft as
        // sent, or it writes an answer that only makes sense to someone who
        // watched it work.
        // The quiet token is told in the user turn, never in this cached
        // preamble.
        assert!(!UNATTENDED.contains(mecha_core::conclusion::QUIET_TOKEN));
        assert!(UNATTENDED.contains("no one to answer"));
        // The assumption stays the default; asking is for a decision the run
        // cannot make (A1), and the run is told it ends there.
        assert!(UNATTENDED.contains("make the reasonable assumption"));
        assert!(UNATTENDED.contains("`ask_user`") && UNATTENDED.contains("this run ends there"));
        assert!(UNATTENDED.contains("never as sent"));
        assert!(UNATTENDED.contains("out of context"));
        // And it must not tell the model to use its best judgment on missing
        // information — measured on this project's own eval set, that wording
        // makes models invent. See `ask_user`'s decline text.
        assert!(!UNATTENDED.contains("best judgment"));
    }

    /// The run names its transcript on the marker `fire` wrote, as soon as
    /// the transcript exists and before anything can park a question on it:
    /// the answer door tells this run from an older fire's by that name, and
    /// Background opens a running row's chat by it (review of #904). A run
    /// cannot be fired here without a provider and the global config, so
    /// the order is pinned in the source.
    #[test]
    fn a_fire_names_its_session_on_its_marker_before_it_can_ask() {
        let src = include_str!("trigger.rs");
        let body = &src[src.find("async fn run_agent(").unwrap()..];
        let created = body.find("let session = Session::create(").unwrap();
        let named = body
            .find("store.name_session(&t.name, &session.meta.id)")
            .expect("run_agent names its session on the run marker");
        let asks = body.find("ParkingAsker::new(").unwrap();
        assert!(created < named && named < asks, "named out of order");
    }

    /// Every other test of the retry gate installs the observer by hand.
    /// Without these three lines no fire would ever record a response, and
    /// every failed scheduled run would be tried again, answered or not.
    #[test]
    fn a_fire_observes_its_run_and_settles_the_retry_from_what_it_saw() {
        let src = include_str!("trigger.rs");
        let body = &src[src.find("async fn run_agent(").unwrap()..];
        let brief = body.find("setup::brief_run(").unwrap();
        let observe = body
            .find("progress.observe(&mut cx);")
            .expect("run_agent installs the observer");
        let run = body.find(".run_in(&cx, &mut convo, Some(events))").unwrap();
        let ended = body
            .find("progress.ended(&cx, &convo);")
            .expect("run_agent reads the run's ending into the observer");
        let teardown = body[ended..].find("token.cancel()").map(|i| i + ended);
        assert!(
            brief < observe && observe < run && run < ended,
            "out of order"
        );
        assert!(
            teardown.is_some_and(|t| ended < t),
            "read after the teardown"
        );
        let fire = &src[src.find("async fn fire(").unwrap()..];
        let finish = fire
            .find("attempt.finish(store, Utc::now());")
            .expect("fire settles the retry");
        let append = fire.find("store.append_run(&attempt.record)?;").unwrap();
        assert!(
            finish < append,
            "the row is written before the retry is settled"
        );
    }

    #[test]
    fn gaps_read_the_way_a_person_would_say_them() {
        assert_eq!(human_gap(chrono::Duration::seconds(30)), "30s");
        assert_eq!(human_gap(chrono::Duration::minutes(5)), "5m");
        assert_eq!(human_gap(chrono::Duration::minutes(90)), "1h 30m");
        assert_eq!(human_gap(chrono::Duration::hours(30)), "1d 6h");
    }

    #[test]
    fn a_summary_is_one_line_and_bounded() {
        assert_eq!(first_line("\n\nthe answer\nmore"), "the answer");
        assert_eq!(first_line(&"x".repeat(200)).chars().count(), 101);
    }
}
