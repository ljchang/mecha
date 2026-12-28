//! `mecha exp` — the experiment surface (`docs/EXPERIMENT-DESIGN.md` §3,
//! Part II §14): `new` writes a design, `run` drives its trials, `status`
//! and `judge` read them back, `export` hands the whole record over.
//!
//! An arm is a model and a harness configuration, and an experiment may
//! vary either or both. `mecha eval` is the special case — arms that name
//! models under the `bare` preset, run in-process, printed as a scorecard —
//! and the intended end state is eval as a thin front over this (the
//! owner's ruling, 2026-09-04). The two share the substrate today: the case
//! file and its graders, the fixture staging, the candidate gate.
//!
//! **Every trial is a child `mecha run`** (D3), started with `MECHA_HOME`
//! pointing at its arm's home under the experiment directory, whose
//! `config.toml` *is* the arm (D12), marked `SessionKind::Experiment`
//! (D13), and told which trial it is through `MECHA_EXPERIMENT_REF` so its
//! session record names the trial back (§4). Nothing in a trial home is
//! ever copied into the real one.

use anyhow::{Context, Result};
use mecha_core::batch::Prompt;
use mecha_core::experiment::{
    judge, ArmMemory, ChildInvocation, ExperimentRef, ExperimentStore, Manifest, Trial, TrialKind,
    TrialStatus, EXPERIMENT_REF_ENV,
};
use mecha_core::experiment::{rewrite_manifest, ArmEdits, PrincipalPoint, StageLever};
use mecha_core::harness::{Lever, OverrideKey};
use std::path::{Path, PathBuf};

/// How long a case's `expect.verify` command may run in the trial's
/// workspace. Eval's own default; a verify that needs longer is a case
/// that needs a smaller check.
const VERIFY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(120);

/// The session kind a trial's child is marked with. A driven manifest's
/// children are `driven`, so D1b's guardrails (the tool allowlist, the
/// forced levers, the start refusals) hold for a measured run exactly as for
/// an explored one; everything else is `experiment` (D13).
fn trial_kind(driven: bool) -> &'static str {
    // Through the enum the child parses the mark back with, not a literal.
    if driven {
        mecha_core::session::SessionKind::Driven.as_str()
    } else {
        mecha_core::session::SessionKind::Experiment.as_str()
    }
}

/// What a driven child needs beyond the cleared environment: `CARGO_HOME`
/// inside its clone. `[sandbox] env` names the variable and the value comes
/// from this process's environment (R7, `DRIVER-DESIGN.md` §8), and cargo
/// writes under it even offline, so it must be the clone's own.
fn driven_child_env(driven: bool, workspace: &Path) -> Vec<(String, String)> {
    if !driven {
        return Vec::new();
    }
    vec![(
        "CARGO_HOME".to_string(),
        workspace.join(".cargo-home").to_string_lossy().into_owned(),
    )]
}

/// A driven trial's teardown, once `run_one` has returned however it went:
/// a child that crashed, printed no JSON or failed to parse returns before
/// any grade, and its row is `Failed` and never rerun (`exp run` picks up
/// only `Pending` and `Running`), so nothing later would remove its marker
/// or reclaim its clone (review of #859, pass 1). `--spent` tells the source
/// this tree will never be graded, so its build products go even ungraded.
/// A clone that setup never made is nothing to tear down; a teardown that
/// fails is reported, never the row's — the row says what the run did.
async fn teardown_driven(
    store: &ExperimentStore,
    manifest: &Manifest,
    mecha: &Path,
    home: &Path,
    case: &mecha_core::eval::EvalCase,
    trial: &Trial,
) {
    let workspace = store.trial_workspace(&manifest.tasks, &trial.id);
    if !workspace.exists() {
        return;
    }
    let env = source_env_for(true, mecha, home, &workspace, &case.id);
    if let Err(e) = source_call(
        &manifest.tasks,
        &["teardown", &case.id, "--spent"],
        &env,
        &workspace,
        None,
    )
    .await
    {
        eprintln!("  {}: teardown of `{}` failed: {e:#}", trial.id, case.id);
    }
}

/// The source's environment for one task. A driven source also gets
/// `MECHA_BIN`, this binary, because its setup writes the driven marker with
/// `mecha driven mark` and the marker must be written by the build that
/// will read it, not by whichever `mecha` comes first on `PATH`.
fn source_env_for(
    driven: bool,
    mecha: &Path,
    home: &Path,
    workspace: &Path,
    task: &str,
) -> Vec<(String, String)> {
    let mut env = mecha_core::experiment::source_env(home, workspace, Some(task));
    if driven {
        env.push((
            "MECHA_BIN".to_string(),
            mecha.to_string_lossy().into_owned(),
        ));
    }
    env
}

/// Does this arm move `key` through an override? An arm that does is the
/// treatment for that knob, and a case's own value for it must not be
/// passed as a flag over the arm's config.
fn arm_moves(arm: &mecha_core::experiment::Arm, key: &str) -> bool {
    arm.overrides.iter().any(|o| {
        o.split_once('=')
            .map(|(k, _)| k.trim() == key)
            .unwrap_or(false)
    })
}

#[derive(clap::Args, Debug)]
pub struct Args {
    #[command(subcommand)]
    pub cmd: Cmd,
}

#[derive(clap::Subcommand, Debug)]
pub enum Cmd {
    /// Create an experiment from a manifest file. The design is written
    /// once, before anything runs; a second `new` over the same name refuses.
    ///
    /// The one `exp` verb that takes global options, and only the ones a
    /// manifest can say: `-p`, `-m`, `-e`, `--max-turns`,
    /// `--max-output-tokens`, `--compact-at` and the `--no-<lever>` flags are
    /// written into every arm of the stored manifest (with `--name`), so the
    /// same design runs on another model as a new experiment. A flag never
    /// replaces what an arm already says.
    New {
        /// The manifest (TOML). Its `name` names the experiment, unless
        /// `--name` gives another.
        manifest: PathBuf,
        /// Store the design under this name instead of the file's. Needed
        /// when a flag writes into the arms: the result is a different
        /// experiment from the file's.
        #[arg(long)]
        name: Option<String>,
    },
    /// Drive every trial the design calls for that has not finished. Resumes:
    /// a trial found `running` at start crashed with its runner and is
    /// rerun; a finished one is never rerun.
    Run {
        name: String,
        /// Stop after this many trials this invocation.
        #[arg(long)]
        limit: Option<usize>,
        /// Plan and print the trials without spawning anything.
        #[arg(long)]
        dry_run: bool,
        /// Trials in flight at once, never two of one arm (they share its
        /// home). Above 1, each trial holds one of the background model
        /// seats and waits for one when none is free, so a fan-out never
        /// makes the owner's own turn queue. `single` only.
        #[arg(long, default_value_t = 1, value_parser = clap::value_parser!(u32).range(1..))]
        jobs: u32,
    },
    /// Where the trials stand, per arm.
    Status {
        name: String,
        #[arg(long)]
        json: bool,
    },
    /// Judge every treatment arm against the control through the gate.
    Judge {
        name: String,
        #[arg(long)]
        json: bool,
    },
    /// What the trials say, apart from the verdict: per arm (pass rate,
    /// pass^k and pass@k across seeds, turns, tokens, wall time, tool
    /// errors), per task, and for a lifetime the pass rate along the
    /// sequence.
    Report {
        name: String,
        #[arg(long)]
        json: bool,
    },
    /// The whole record — manifest, trials, judgements — as one JSON.
    Export { name: String },
}

/// No `GlobalOpts` parameter on purpose: `exp` honours no global option, and
/// `dispatch` refuses one given (`refuse_global_options`), so there is
/// nothing a caller could hand a trial through it. `edits` are the flags
/// `exp new` writes into a manifest (`arm_edits`), and any other verb
/// refuses them.
pub async fn execute(args: Args, edits: ArmEdits) -> Result<()> {
    if !matches!(args.cmd, Cmd::New { .. }) {
        anyhow::ensure!(
            edits.is_empty(),
            "only `mecha exp new` writes a flag into a manifest"
        );
    }
    match args.cmd {
        Cmd::New { manifest, name } => new(&manifest, name.as_deref(), &edits),
        Cmd::Run {
            name,
            limit,
            dry_run,
            jobs,
        } => run(&name, limit, dry_run, jobs).await,
        Cmd::Status { name, json } => status(&name, json).await,
        Cmd::Judge { name, json } => judge_cmd(&name, json),
        Cmd::Report { name, json } => report_cmd(&name, json).await,
        Cmd::Export { name } => export(&name),
    }
}

fn new(path: &Path, name: Option<&str>, edits: &ArmEdits) -> Result<()> {
    let text =
        std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    // A provider is a key in the operator's `[providers]`, and a typo would
    // be stored and found only when `exp run` fails on it (review of #917).
    // Checked against the config when there is one to read; a file written
    // here to run elsewhere is the exception that only warns.
    if let Some(p) = &edits.provider {
        match mecha_core::config::Config::load_global() {
            Ok(cfg) => anyhow::ensure!(
                cfg.providers.contains_key(p),
                "`-p {p}` names no provider in your config (configured: {}): a trial runs on a \
                 key in [providers]",
                cfg.providers.keys().cloned().collect::<Vec<_>>().join(", ")
            ),
            Err(e) => eprintln!(
                "mecha exp: could not read your config to check `-p {p}` against it ({e:#}); \
                 `exp run` will refuse it if no provider has that name"
            ),
        }
    }
    let mut narrowed = Vec::new();
    let text = match (name, edits.is_empty()) {
        (None, true) => text,
        (None, false) => anyhow::bail!(
            "a flag written into the arms makes a different experiment from {}'s: give it a \
             name with `--name <new-name>`",
            path.display()
        ),
        (Some(name), _) => {
            let written = edits.describe();
            let provenance = format!(
                "Written by `mecha exp new --name {name}` from {}{}.",
                path.display(),
                if written.is_empty() {
                    String::new()
                } else {
                    format!(", with {} in every arm", written.join(", "))
                }
            );
            let out = rewrite_manifest(&text, name, edits, &provenance)
                .with_context(|| path.display().to_string())?;
            narrowed = out.narrowed;
            out.text
        }
    };
    let manifest = Manifest::parse(&text).with_context(|| path.display().to_string())?;
    let store = ExperimentStore::open_default(&manifest.name)?;
    store.create(&text)?;
    println!(
        "created {} — {} arms ({}), kind {:?}",
        store.root().display(),
        manifest.arms.len(),
        control_label(&manifest),
        manifest.kind
    );
    for line in edits.describe() {
        println!("  every arm: {line}");
    }
    for line in &narrowed {
        eprintln!(
            "mecha exp: the flags erased a difference between arms — {line}; they still differ \
             in what else the file says"
        );
    }
    // A prediction is written for a design: every edit — the model, a knob,
    // a lever — moved the design under the file's words (review of #917:
    // levers were left out, and a lever is what a prediction is most often
    // about).
    if !edits.is_empty() && manifest.arms.values().any(|a| a.prediction.is_some()) {
        eprintln!(
            "mecha exp: the arms' predictions are the file's, written before these flags — read \
             them in {} before `exp run`; if one no longer says what you expect of this model, \
             fix the file and `exp new` it under another name",
            store.manifest_path().display()
        );
    }
    Ok(())
}

/// `control \`x\`` for a comparison, or what a measurement is.
fn control_label(manifest: &Manifest) -> String {
    manifest
        .control
        .as_deref()
        .map(|c| format!("control `{c}`"))
        .unwrap_or_else(|| "a measurement, no control".into())
}

/// The tasks a manifest names, as eval cases — **in the manifest's order**
/// when `ids` names them, the file's otherwise. For a lifetime the
/// sequence *is* the design, and `position` on every row and the pairing
/// in `judge` follow it; the first cut kept the file's order, so a
/// manifest saying `["cross-file", "read-readme"]` walked them the other
/// way round with the manifest still claiming the sequence it did not run
/// (found on review). A single fans out over a set, so the same order
/// costs it nothing.
async fn cases_for(manifest: &Manifest) -> Result<Vec<mecha_core::eval::EvalCase>> {
    let cases = match manifest.tasks.cases_path() {
        Some(path) => crate::commands::eval::load_cases(path, &manifest.tasks.tags)?,
        // A task source: `list` answers with the tasks, the driver filters
        // by tag exactly as it filters a case file.
        None => source_list(&manifest.tasks)
            .await?
            .into_iter()
            .filter(|c| {
                manifest.tasks.tags.is_empty()
                    || c.tags.iter().any(|t| manifest.tasks.tags.contains(t))
            })
            .collect(),
    };
    let cases: Vec<_> = if manifest.tasks.ids.is_empty() {
        cases
    } else {
        let mut ordered = Vec::with_capacity(manifest.tasks.ids.len());
        for id in &manifest.tasks.ids {
            let case = cases.iter().find(|c| &c.id == id).with_context(|| {
                format!(
                    "task `{id}` is not among the tasks {}",
                    task_origin(&manifest.tasks)
                )
            })?;
            ordered.push(case.clone());
        }
        ordered
    };
    anyhow::ensure!(!cases.is_empty(), "the manifest names no tasks");
    // A trial is a child `mecha run` given a prompt, which cannot carry
    // pixels: a task that attaches pictures would be graded on a prompt
    // naming a picture its model was never shown. Refused here, where the
    // design is read, not at its first trial (review of #450) — as `run_one`
    // refuses a multi-turn case.
    if let Some(case) = cases.iter().find(|c| !c.attach.is_empty()) {
        anyhow::bail!(
            "task `{}` attaches pictures, and `exp` runs each trial as a child `mecha run`, \
             which cannot put them on its turn — measure it with `mecha eval`",
            case.id
        );
    }
    for (id, fixture) in &manifest.tasks.mismatch_cases {
        let case = cases
            .iter()
            .find(|case| &case.id == id)
            .with_context(|| format!("mismatch fixture names unselected task `{id}`"))?;
        anyhow::ensure!(
            case.prompt.turns() == [fixture.prompt.as_str()],
            "mismatch fixture prompt differs for `{id}`"
        );
    }
    for id in manifest.tasks.confirmed_goals.keys() {
        anyhow::ensure!(
            cases.iter().any(|case| &case.id == id),
            "confirmed goal names unselected task `{id}`"
        );
    }

    anyhow::ensure!(
        cases.iter().all(|c| c.expect.judge.is_none()) || manifest.judge.is_some(),
        "cases with expect.judge require an explicit [judge] provider and model"
    );
    Ok(cases)
}

/// Where the tasks came from, for a message.
fn task_origin(tasks: &mecha_core::experiment::Tasks) -> String {
    match tasks.cases_path() {
        Some(p) => format!("in {}", p.display()),
        None => format!("the source `{}` lists", tasks.source.join(" ")),
    }
}

/// Run one of the task source's verbs (Part II §21.1: `list`, `setup
/// <task>`, `grade <task>`) as a child process on the run child's base
/// environment plus the pointers `source_env` names, from `cwd`, with
/// `stdin` handed over and the answer read from stdout. Fail-closed on
/// every edge: a non-zero exit, a timeout, no JSON, or JSON in a shape this
/// build does not know is an error, never an empty list or a pass. The
/// source's relative file paths resolve against the checkout `exp run`
/// starts from, like a fixture server's.
async fn source_call(
    tasks: &mecha_core::experiment::Tasks,
    verb: &[&str],
    env: &[(String, String)],
    cwd: &Path,
    stdin: Option<String>,
) -> Result<String> {
    let mut command = tasks.source.clone();
    let base = std::env::current_dir().context("cannot determine the working directory")?;
    mecha_core::experiment::resolve_file_args(&mut command, &base);
    let (exe, args) = command
        .split_first()
        .context("the task source names no executable")?;
    let mut cmd = tokio::process::Command::new(exe);
    cmd.args(args).args(verb);
    cmd.env_clear();
    for (k, v) in mecha_core::sandbox::Sandbox::child_env(&[]) {
        cmd.env(k, v);
    }
    for (k, v) in env {
        cmd.env(k, v);
    }
    std::fs::create_dir_all(cwd)?;
    cmd.current_dir(cwd)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    let mut child = cmd
        .spawn()
        .with_context(|| format!("spawning the task source `{exe}`"))?;
    let _covered = child.id().map(crate::follow::cover_child);
    let mut pipe = child.stdin.take().context("the task source's stdin")?;
    let payload = stdin.unwrap_or_default();
    let exchange = async move {
        use tokio::io::AsyncWriteExt;
        let write = async move {
            pipe.write_all(payload.as_bytes()).await?;
            pipe.shutdown().await?;
            drop(pipe);
            Ok::<(), std::io::Error>(())
        };
        let (written, output) = tokio::join!(write, child.wait_with_output());
        // The child's own account first: a source that exits before
        // draining a large payload closes the pipe, and reporting the
        // broken pipe ahead of its exit status and stderr lost the
        // diagnosis (found on review). The write error stands only when
        // the child itself said nothing was wrong.
        let output = output.context("waiting for the task source")?;
        if let Err(e) = written {
            anyhow::ensure!(
                !output.status.success(),
                "the task source exited 0 without reading its input: {e}"
            );
        }
        Ok::<_, anyhow::Error>(output)
    };
    let output = match tokio::time::timeout(
        std::time::Duration::from_secs(tasks.source_timeout_secs),
        exchange,
    )
    .await
    {
        Ok(o) => o?,
        Err(_) => anyhow::bail!(
            "the task source did not answer `{}` within {}s",
            verb.join(" "),
            tasks.source_timeout_secs
        ),
    };
    // Uncovered once reaped: the pid may belong to something else now.
    drop(_covered);
    anyhow::ensure!(
        output.status.success(),
        "the task source exited {} on `{}`: {}",
        output.status,
        verb.join(" "),
        String::from_utf8_lossy(&output.stderr).trim()
    );
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// The JSON a verb answered with, from wherever it starts on stdout — a
/// source may print a line first. `setup` answers with its exit code alone
/// and never comes through here.
fn source_json<'a>(text: &'a str, verb: &str) -> Result<&'a str> {
    let start = text
        .find(['{', '['])
        .with_context(|| format!("the task source printed no JSON on `{verb}`"))?;
    Ok(&text[start..])
}

/// `list`: the source's tasks as cases, in the source's order.
async fn source_list(
    tasks: &mecha_core::experiment::Tasks,
) -> Result<Vec<mecha_core::eval::EvalCase>> {
    // A directory of this call's own: two drivers listing at once shared one
    // (found on review), and one per process left a directory behind on
    // every run. The listing is read from the output, so it goes at once.
    let scratch = std::env::temp_dir().join(format!(
        "mecha-exp-source-list-{}-{}",
        std::process::id(),
        uuid::Uuid::new_v4().simple()
    ));
    let text = source_call(tasks, &["list"], &[], &scratch, None).await;
    let _ = std::fs::remove_dir_all(&scratch);
    let text = text?;
    let listed: Vec<mecha_core::experiment::SourceTask> =
        serde_json::from_str(source_json(&text, "list")?)
            .context("the task source's `list` is not the contract's shape")?;
    anyhow::ensure!(!listed.is_empty(), "the task source lists no tasks");
    let mut seen = std::collections::BTreeSet::new();
    let mut cases = Vec::with_capacity(listed.len());
    for t in listed {
        anyhow::ensure!(
            seen.insert(t.id.clone()),
            "the task source lists `{}` twice",
            t.id
        );
        cases.push(t.into_case()?);
    }
    Ok(cases)
}

/// The provider and model the trials will run against, from the operator's
/// config — recorded into every trial's condition hash, so a trial run
/// against a different model later does not pair with one run today.
fn provider_and_model(cfg: &mecha_core::config::Config) -> Result<(String, String)> {
    let provider = cfg.default_provider.clone();
    let p = cfg
        .providers
        .get(&provider)
        .with_context(|| format!("no [providers.{provider}] in the operator's config"))?;
    Ok((
        provider,
        p.model.clone().unwrap_or_else(|| "(default)".into()),
    ))
}

/// The environment variable that rewrites a run's effort, which `mecha exp`
/// would drop: `Config::merge_env` puts it in the operator's `[agent]`
/// table, and a trial home's `[agent]` is its environment's, never the
/// operator's (`trial_env`). `MECHA_PROVIDER` and `MECHA_MODEL` are not
/// here: they rewrite the operator's default provider, which is a machine
/// fact the trial home copies, which `plan` hashes, and which `exp run`'s
/// first line names — honoured end to end, as editing `default_provider`
/// would be.
pub(crate) const DROPPED_ENV: &str = "MECHA_EFFORT";

/// What `exp new` writes for a global option, by its long name: the model,
/// an override, or a lever off. `None` is an option a manifest cannot say,
/// which every `exp` verb refuses. The `--no-<lever>` flags are read off the
/// closed lever set, so a lever with a flag is writable without a line here.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Writes {
    Provider,
    Model,
    Override(OverrideKey),
    LeverOff(Lever),
}

fn writes(long: &str) -> Option<Writes> {
    Some(match long {
        "provider" => Writes::Provider,
        "model" => Writes::Model,
        "effort" => Writes::Override(OverrideKey::Effort),
        "max-turns" => Writes::Override(OverrideKey::MaxTurns),
        "max-output-tokens" => Writes::Override(OverrideKey::MaxOutputTokens),
        "compact-at" => Writes::Override(OverrideKey::CompactAtTokens),
        _ => {
            let lever = long.strip_prefix("no-")?.replace('-', "_");
            Writes::LeverOff(Lever::parse(&lever)?)
        }
    })
}

/// The global options set on the command line, with what each would write.
fn given<'a>(
    cmd: &'a clap::Command,
    matches: &'a clap::ArgMatches,
) -> impl Iterator<Item = (&'a clap::Arg, Option<Writes>)> + 'a {
    cmd.get_arguments()
        .filter(|a| a.is_global_set())
        .filter(|a| {
            matches.value_source(a.get_id().as_str())
                == Some(clap::parser::ValueSource::CommandLine)
        })
        .map(|a| (a, a.get_long().and_then(writes)))
}

/// The edits `exp new` writes into every arm, from the global options on
/// the command line. Values are taken as typed and canonicalised by
/// `harness::parse_change`, the parser the manifest's own `overrides` go
/// through; an option a manifest cannot say is not here, and
/// `refuse_global_options` has refused it already.
pub(crate) fn arm_edits(cmd: &clap::Command, matches: &clap::ArgMatches) -> Result<ArmEdits> {
    let mut edits = ArmEdits::default();
    for (arg, w) in given(cmd, matches) {
        let Some(w) = w else { continue };
        let id = arg.get_id().as_str();
        let raw = || -> Result<String> {
            matches
                .get_raw(id)
                .and_then(|mut v| v.next())
                .and_then(|v| v.to_str())
                .map(String::from)
                .with_context(|| format!("`--{id}` carries no value"))
        };
        match w {
            Writes::Provider => edits.provider = Some(raw()?),
            Writes::Model => edits.model = Some(raw()?),
            Writes::Override(key) => edits.overrides.push(
                mecha_core::harness::parse_change(&format!("{}={}", key.as_str(), raw()?))
                    .with_context(|| format!("`--{}`", arg.get_long().unwrap_or(id)))?,
            ),
            Writes::LeverOff(l) => edits.levers_off.push(l),
        }
    }
    Ok(edits)
}

/// Refuse every global option `mecha exp` was given on the command line,
/// and the environment override it would drop. `exp` honours none of them:
/// a trial is a child `mecha run` whose argv and home it builds from the
/// manifest (`provider`/`model` on an arm, an `effort=` override, the
/// environment's harness and system prompt), and `status` and `report` plan
/// their condition hashes from the same manifest and config — so a `-p` on
/// `status` would show the default's rows under the flag's name. Refused
/// rather than ignored, for every subcommand: `exp run -p <name>` once ran
/// every trial on the config's default provider and said so only in its
/// first line (2026-11-22).
///
/// Read off clap's value sources, not a list of fields: a global option
/// added later is refused without anyone remembering this function (the
/// first cut named four, and every other global — `--max-turns`, `--no-mcp`,
/// `-w` — was still accepted and dropped). Called from `dispatch` before
/// the router is held or observed, so a refused command takes no hold on
/// the provider it named; `execute` takes no `GlobalOpts`, so no other
/// caller can hand a trial one.
///
/// `writes_manifest` is `exp new`: it takes the options a manifest can say
/// (`arm_edits`) and refuses the rest like every other verb.
pub(crate) fn refuse_global_options(
    cmd: &clap::Command,
    matches: &clap::ArgMatches,
    env: impl Fn(&str) -> Option<std::ffi::OsString>,
    writes_manifest: bool,
) -> Result<()> {
    let named: Vec<String> = given(cmd, matches)
        .filter(|(_, w)| !(writes_manifest && w.is_some()))
        .map(|(a, _)| match (a.get_long(), a.get_short()) {
            (Some(l), Some(s)) => format!("--{l}/-{s}"),
            (Some(l), None) => format!("--{l}"),
            (None, Some(s)) => format!("-{s}"),
            (None, None) => a.get_id().to_string(),
        })
        .collect();
    let dropped = env(DROPPED_ENV).is_some();
    if named.is_empty() && !dropped {
        return Ok(());
    }
    let mut why = Vec::new();
    if !named.is_empty() {
        why.push(format!(
            "`mecha exp` takes no global option, and was given {}: the manifest decides what \
             every trial runs with, and the option would be ignored. The model is named on each \
             arm — `provider = \"<name>\"` (a key in [providers]) and/or `model = \"<id>\"` under \
             `[arms.<arm>]`; an arm that names no provider runs on the config's \
             `default_provider`. Effort is `overrides = [\"effort=<level>\"]`, a lever is \
             `levers_off`/`levers_on`, and the system prompt, turn limit and the rest of the \
             harness are the arm's or manifest's `[environment]`. The manifest is written once \
             at `exp new`, so a different model is a new experiment: `mecha exp new <file> \
             --name <new-name> -p <provider>` writes -p, -m, -e, --max-turns, \
             --max-output-tokens, --compact-at and the --no-<lever> flags into every arm.",
            named.join(", ")
        ));
    }
    if dropped && writes_manifest {
        // `exp new` writes its command line, never the environment, and
        // runs no trial: the reason the other verbs give does not apply,
        // and the effort is one flag away (review of #917).
        why.push(format!(
            "`{DROPPED_ENV}` is set, and `exp new` writes only its command line into the arms: \
             pass `-e <level>` to write an effort into every arm, and run this as `env -u \
             {DROPPED_ENV} mecha exp new …`."
        ));
    } else if dropped {
        why.push(format!(
            "`{DROPPED_ENV}` is set, and a trial would not run at that effort: a trial's \
             `[agent]` table is its environment's, not your config's. Set effort on an arm \
             with `overrides = [\"effort=<level>\"]`, and run this as `env -u {DROPPED_ENV} \
             mecha exp …`."
        ));
    }
    anyhow::bail!(why.join(" "));
}

/// An experiment names the model it measures. A default provider that
/// names none asks its server for whatever is loaded when each trial starts
/// (`router::asks_its_server`), and the condition hash records
/// `"(default)"` — so two halves of one arm could run on two models and be
/// paired (review of #637). Refused before anything runs.
///
/// Every arm is checked against the provider it runs on — its own, or the
/// operator's default — and an arm that names its `model` passes whatever
/// that provider says (review of #637). An environment file may not set
/// `default_provider` or `providers` (`MACHINE_TABLES`), and a principal may
/// not carry `--model` (`PRINCIPAL_BLOCKED_OPTIONS`), so these are the only
/// doors. Widen this if either changes.
fn refuse_an_unnamed_model(
    cfg: &mecha_core::config::Config,
    arms: &std::collections::BTreeMap<String, mecha_core::experiment::Arm>,
) -> Result<()> {
    for (arm, a) in arms {
        if a.model.is_some() {
            continue;
        }
        let name = a.provider.as_deref().unwrap_or(&cfg.default_provider);
        if cfg
            .providers
            .get(name)
            .is_some_and(mecha_core::provider::router::asks_its_server)
        {
            anyhow::bail!(
                "arm `{arm}` runs on [providers.{name}], which names no `model`, so each trial \
                 would run on whatever its server has loaded when it starts, and the condition \
                 hash could not say which — an experiment must name the model it measures. Set \
                 `model` in [providers.{name}] (`mecha setup --write` writes it from the \
                 server) or in the arm."
            );
        }
    }
    Ok(())
}

/// Each arm's world, by arm name.
type Worlds = std::collections::BTreeMap<String, mecha_core::trial_env::World>;

/// Prepare every arm's world — its own environment or the manifest's —
/// each distinct environment resolved and built once, under the
/// experiment's own directory.
fn prepare_worlds(
    store: &ExperimentStore,
    manifest: &Manifest,
    loaded: &mecha_core::config::Config,
    base: &Path,
) -> Result<Worlds> {
    let mut seen: Vec<(
        mecha_core::trial_env::Environment,
        mecha_core::trial_env::World,
    )> = Vec::new();
    let mut out = Worlds::new();
    for arm in manifest.arms.keys() {
        let env = manifest.environment_for(arm);
        let world = match seen.iter().find(|(e, _)| *e == env) {
            Some((_, w)) => w.clone(),
            None => {
                let w = env
                    .prepare(loaded, base, &store.environments())
                    .with_context(|| format!("arm `{arm}`'s environment"))?;
                seen.push((env, w.clone()));
                w
            }
        };
        out.insert(arm.clone(), world);
    }
    Ok(out)
}

async fn run(name: &str, limit: Option<usize>, dry_run: bool, jobs: u32) -> Result<()> {
    let store = ExperimentStore::open_default(name)?;
    let manifest = store.manifest()?;
    // A lifetime walks its sequence with stages between tasks, and §18 keeps
    // a stage from contending with a task for the server's seats; running
    // lifetimes side by side needs that rule restated, so it is refused
    // until it is, rather than half-honoured.
    anyhow::ensure!(
        jobs == 1 || manifest.kind == TrialKind::Single,
        "--jobs above 1 runs `single` trials only; a lifetime's stages must not contend with its tasks for the model's seats, and running lifetimes side by side is not built"
    );
    // Each driven trial builds a crate's tests in its clone, inside a jail
    // with a memory ceiling: one build at a time (`DRIVER-DESIGN.md` §8).
    anyhow::ensure!(
        jobs == 1 || !manifest.tasks.driven,
        "--jobs above 1 is refused for `[tasks] driven`: each trial builds in its own clone, one build at a time"
    );
    if let Some(why) = manifest
        .tasks
        .driven_root_refusal(&mecha_core::work::mecha_home()?)
    {
        anyhow::bail!(why);
    }
    let cases = cases_for(&manifest).await?;
    let loaded = mecha_core::config::Config::load_global()?;
    refuse_an_unnamed_model(&loaded, &manifest.arms)?;
    let (provider, model) = provider_and_model(&loaded)?;
    let task_ids: Vec<String> = cases.iter().map(|c| c.id.clone()).collect();
    // The manifest's paths resolve against the checkout `exp run` starts
    // from, and the fixture charter's text is a term of every row's hash.
    let base = std::env::current_dir().context("cannot determine the working directory")?;
    let (planned, skipped) = store.plan(&manifest, &task_ids, &provider, &model, &base, &loaded)?;
    if skipped > 0 {
        eprintln!(
            "mecha exp: {skipped} trial file(s) could not be read and are counted, not rerun"
        );
    }
    let todo: Vec<&Trial> = planned
        .iter()
        .filter(|t| matches!(t.status, TrialStatus::Pending | TrialStatus::Running))
        .collect();
    let done = planned.len() - todo.len();
    let envs = manifest.env_conditions(&base, &loaded)?;
    for group in manifest.identical_arms(&provider, &model, Some(&envs)) {
        eprintln!(
            "mecha exp: arms {} run under one condition (the same hash on every row) — every difference between them is noise; fine for an A/A design, a mistake otherwise",
            group
                .iter()
                .map(|a| format!("`{a}`"))
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
    eprintln!(
        "mecha exp `{name}`: {} trials planned, {done} finished, {} to run{} · {provider} ({model})",
        planned.len(),
        todo.len(),
        limit.map(|l| format!(" (limit {l})")).unwrap_or_default()
    );
    // The worlds homes are rendered from (`trial_env`), one per arm — its
    // own environment or the manifest's — each the environment's harness
    // with this machine's facts, never the operator's file, whose servers
    // and hooks, copied into trial homes, once wrote trials into the
    // owner's live graph. Prepared before the dry-run returns, so a plan
    // check refuses a bad environment rather than the real run.
    let worlds = prepare_worlds(&store, &manifest, &loaded, &base)?;
    if dry_run {
        if manifest.kind == TrialKind::Lifetime {
            let s = &manifest.schedule;
            println!(
                "schedule: reflect every {} · validate every {} · learn every {} · retire every {} (0 = never)",
                s.reflect, s.validate, s.learn, s.retire
            );
        }
        for t in &todo {
            println!(
                "{}  arm={} task={} seed={} rep={}{} hash={}",
                t.id,
                t.arm,
                t.task,
                t.seed.map(|s| s.to_string()).unwrap_or_else(|| "-".into()),
                t.repetition,
                t.position.map(|p| format!(" pos={p}")).unwrap_or_default(),
                t.condition_hash
            );
        }
        return Ok(());
    }
    if manifest.fixtures.is_empty() {
        let mut built = std::collections::BTreeSet::new();
        for world in worlds.values() {
            if built.insert(world.digest.clone()) {
                mecha_core::trial_env::build_stores(
                    &world.dir,
                    &world.config,
                    &store.stores_cache(&world.digest),
                    &mecha_core::work::mecha_home()?,
                )
                .await
                .context("building the experiment environment's server stores")?;
            }
        }
    }
    if cases.iter().any(|c| c.expect.judge.is_some()) {
        let judge = experiment_judge(&manifest, &loaded)?;
        eprintln!("  rubric judge: {} (model verdicts require transcript review; a shared model is not independent)", judge.model());
        judge.preflight().await?;
    }
    let mecha = std::env::current_exe().context("locating this binary")?;
    let ran = match manifest.kind {
        TrialKind::Single => {
            run_single_trials(
                &store, &manifest, &mecha, &worlds, &cases, &todo, limit, jobs,
            )
            .await?
        }
        TrialKind::Lifetime => {
            run_lifetimes(&store, &manifest, &mecha, &worlds, &cases, &planned, limit).await?
        }
    };
    eprintln!("mecha exp `{name}`: {ran} trial(s) run this invocation");
    Ok(())
}

/// The `single` driver: each pending row is one child run in its arm's home.
///
/// Up to `jobs` rows in flight, and **never two of one arm**: a single
/// trial re-renders its arm's home — config, fixture stores, the clock —
/// before its child starts, so two of one arm at once would each run in
/// the other's world. Rows are taken in plan order, skipping any whose arm
/// is busy, which interleaves arms rather than running them in blocks.
///
/// Above one job every trial holds a background seat (`permit.rs`), the
/// pool detached task runs share, and the driver waits for one rather than
/// failing: it holds no slot in anyone else's queue while it waits, which
/// is the reason `Permits::take` never blocks. One job is an attended run
/// from a terminal and takes no seat, as `mecha tasks work` does not.
#[allow(clippy::too_many_arguments)]
async fn run_single_trials(
    store: &ExperimentStore,
    manifest: &Manifest,
    mecha: &Path,
    worlds: &Worlds,
    cases: &[mecha_core::eval::EvalCase],
    todo: &[&Trial],
    limit: Option<usize>,
    jobs: u32,
) -> Result<usize> {
    let pending: Vec<&Trial> = todo
        .iter()
        .copied()
        .take(limit.unwrap_or(usize::MAX))
        .collect();
    let permits = if jobs > 1 {
        Some(super::tasks::permits()?)
    } else {
        None
    };
    // More jobs than seats would hold every seat and then report waiting on
    // itself; the pool is the real limit, so it is the one used (found on
    // review), and the one each row records.
    let jobs = match &permits {
        Some(pool) if (jobs as usize) > pool.capacity() => {
            eprintln!(
                "mecha exp: --jobs {jobs} is above the {} background model seat(s); running at most {}",
                pool.capacity(),
                pool.capacity()
            );
            pool.capacity() as u32
        }
        _ => jobs,
    };
    schedule(&pending, jobs, permits.as_ref(), &manifest.name, |t| {
        drive_single(store, manifest, mecha, worlds, cases, t, jobs)
    })
    .await
}

/// The scheduler, apart from what a trial does: up to `jobs` rows in
/// flight, never two of one arm, each holding a seat when `permits` is
/// given, and a `drive` error — or a seat that cannot be taken — stopping
/// new starts while the rows in flight finish. Taking `drive` as a closure
/// is what lets that drain be tested with a scripted failure; it was the
/// one guarantee here nothing measured (found on review).
async fn schedule<'a, F, Fut>(
    rows: &[&'a Trial],
    jobs: u32,
    permits: Option<&mecha_core::permit::Permits>,
    experiment: &str,
    drive: F,
) -> Result<usize>
where
    F: Fn(&'a Trial) -> Fut,
    Fut: std::future::Future<Output = Result<()>> + 'a,
{
    use futures::stream::{FuturesUnordered, StreamExt};
    let mut pending: std::collections::VecDeque<&'a Trial> = rows.iter().copied().collect();
    let mut busy: std::collections::BTreeSet<String> = Default::default();
    let mut inflight = FuturesUnordered::new();
    let mut ran = 0usize;
    let mut announced: Option<(std::time::Instant, std::collections::BTreeSet<String>)> = None;
    // A row that could not be saved stops new starts but not the rows in
    // flight: returning at once would drop their futures while their
    // children run on, orphaned, with rows saved as `running`.
    let mut first_err: Option<anyhow::Error> = None;
    loop {
        let mut seat_short = false;
        while inflight.len() < jobs as usize {
            let Some(at) = next_startable(&pending, &busy) else {
                break;
            };
            let held = match &permits {
                None => None,
                Some(pool) => {
                    // A seat that could not be taken (the pool's directory
                    // unwritable, a full disk) is the save failure's shape:
                    // start no more, drain what is in flight. A `?` here
                    // dropped the running trials' futures (found on review).
                    let taken = match pool.take(&format!("exp {experiment} {}", pending[at].id)) {
                        Ok(taken) => taken,
                        Err(e) => {
                            eprintln!(
                                "mecha exp: {e:#}; finishing the trials in flight, starting no more"
                            );
                            first_err.get_or_insert(e);
                            pending.clear();
                            break;
                        }
                    };
                    match taken {
                        Ok(held) => Some(held),
                        Err(holders) => {
                            seat_short = true;
                            // Said when the *other* holders change — a new
                            // stall — and every five minutes of the same
                            // one, naming who holds the seats then. One
                            // line then a silent poll reads as a hang;
                            // saying it after every start of our own spams
                            // a partly contended pool (both found on review).
                            let ours = format!("exp {experiment} ");
                            // A set: `Permits::live` lists in directory
                            // order, which a peer's re-take reshuffles.
                            let others: std::collections::BTreeSet<String> = holders
                                .iter()
                                .filter_map(|p| p.what.clone())
                                .filter(|w| !w.starts_with(&ours))
                                .collect();
                            let due = announced.as_ref().is_none_or(|(at, before)| {
                                *before != others
                                    || at.elapsed() >= std::time::Duration::from_secs(300)
                            });
                            if due {
                                announced = Some((std::time::Instant::now(), others));
                                eprintln!(
                                "mecha exp: all {} background model seat(s) are held ({}); waiting",
                                pool.capacity(),
                                holders
                                    .iter()
                                    .map(|p| p.what.as_deref().unwrap_or("unnamed"))
                                    .collect::<Vec<_>>()
                                    .join(", ")
                            );
                            }
                            break;
                        }
                    }
                }
            };
            let planned_trial = pending.remove(at).expect("found above");
            busy.insert(planned_trial.arm.clone());
            ran += 1;
            eprintln!("· {} ({ran})", planned_trial.id);
            let run = drive(planned_trial);
            inflight.push(async move {
                let out = run.await;
                drop(held);
                (planned_trial.arm.clone(), out)
            });
        }
        if inflight.is_empty() {
            if pending.is_empty() {
                break;
            }
            // Nothing running and nothing startable: only a seat can free
            // us, and seats are other processes' — look again shortly.
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
            continue;
        }
        let retry = async {
            if seat_short {
                tokio::time::sleep(std::time::Duration::from_secs(5)).await;
            } else {
                std::future::pending::<()>().await;
            }
        };
        tokio::select! {
            Some((arm, out)) = inflight.next() => {
                busy.remove(&arm);
                if let Err(e) = out {
                    eprintln!("mecha exp: {e:#}; finishing the trials in flight, starting no more");
                    first_err.get_or_insert(e);
                    pending.clear();
                }
            }
            _ = retry => {}
        }
    }
    match first_err {
        Some(e) => {
            eprintln!("mecha exp: stopped after starting {ran} trial(s) this invocation");
            Err(e)
        }
        None => Ok(ran),
    }
}

/// The first pending row, in plan order, whose arm has nothing in flight:
/// the scheduler's one decision, kept pure so it is tested apart from the
/// children it starts.
fn next_startable(
    pending: &std::collections::VecDeque<&Trial>,
    busy: &std::collections::BTreeSet<String>,
) -> Option<usize> {
    pending.iter().position(|t| !busy.contains(&t.arm))
}

/// One `single` row, start to saved: a failure of the run is the row's
/// `failed` status; only a failure to save it is the driver's error.
async fn drive_single(
    store: &ExperimentStore,
    manifest: &Manifest,
    mecha: &Path,
    worlds: &Worlds,
    cases: &[mecha_core::eval::EvalCase],
    planned_trial: &Trial,
    jobs: u32,
) -> Result<()> {
    let mut trial = planned_trial.clone();
    trial.jobs = Some(jobs);
    let case = cases
        .iter()
        .find(|c| c.id == trial.task)
        .expect("planned from these cases");
    let arm = &manifest.arms[&trial.arm];
    // The arm's home is the environment's, not the row's: a home refused or
    // unwritable is the driver's error — start no more, drain, and leave
    // this row pending for a later `run` — never a terminal `failed` that
    // would drop the cell from the design (found on review).
    let world = &worlds[&trial.arm];
    let home = store.arm_home(&trial.arm, &world.dir)?;
    let outcome = run_one(store, manifest, mecha, world, arm, case, &home, &mut trial).await;
    if manifest.tasks.driven {
        teardown_driven(store, manifest, mecha, &home, case, &trial).await;
    }
    if let Err(e) = outcome {
        trial.status = TrialStatus::Failed;
        trial.error = Some(format!("{e:#}"));
        trial.finished_at = Some(chrono::Utc::now().to_rfc3339());
        eprintln!("  {}: failed: {e:#}", trial.id);
    }
    store.save_trial(&trial)
}

/// The `lifetime` driver (Part II §14): one home per arm × seed ×
/// repetition, the sequence walked in position order, and after each task
/// the stages the schedule makes due — minus the arm's stage levers off,
/// minus what the ledger already shows done — run as child `mecha` verbs
/// in that home, sequentially, so a stage never contends with a task for
/// the model server's seats (§18). Resume is the store: a finished row is
/// not rerun, a stage the ledger lacks after a finished position runs
/// before the next task, and a lifetime whose sequence reaches a row this
/// build cannot read stops there rather than running the rest on a broken
/// history. `--limit` counts task runs; the stages due after the last
/// task run still run, because they belong to that position.
async fn run_lifetimes(
    store: &ExperimentStore,
    manifest: &Manifest,
    mecha: &Path,
    worlds: &Worlds,
    cases: &[mecha_core::eval::EvalCase],
    planned: &[Trial],
    limit: Option<usize>,
) -> Result<usize> {
    use mecha_core::experiment::stages_due;
    // Rows are contiguous per lifetime and in position order as planned;
    // grouped here without reordering so the walk is the design's.
    if !manifest.fixtures.is_empty() {
        let routed = manifest.fixtures.routed();
        eprintln!(
            "mecha exp: fixture world {} · outbox route: {}",
            manifest.fixtures.names().join(", "),
            if routed.is_empty() {
                "none — every fixture send executes unrouted into its store, and no draft will pend"
                    .to_string()
            } else {
                routed.join(", ")
            }
        );
    }
    let mut lifetimes: Vec<(String, Vec<&Trial>)> = Vec::new();
    for t in planned {
        let Some(id) = &t.lifetime else {
            anyhow::bail!(
                "row `{}` carries no lifetime; the plan is not a lifetime's",
                t.id
            );
        };
        match lifetimes.last_mut() {
            Some((last, rows)) if last == id => rows.push(t),
            _ => lifetimes.push((id.clone(), vec![t])),
        }
    }
    let mut ran = 0usize;
    for (lifetime, rows) in lifetimes {
        let first = rows[0];
        let arm = &manifest.arms[&first.arm];
        let stages_off = arm.resolve_stages()?;
        let world = &worlds[&first.arm];
        let home = store.lifetime_home(&lifetime, &world.dir)?;
        let (mut ledger, torn) = store.stage_runs(&lifetime)?;
        if torn > 0 {
            eprintln!(
                "mecha exp: {torn} line(s) of `{lifetime}`'s stage ledger could not be read and are counted, not rerun"
            );
        }
        // The arm's CLI-only levers ride as flags, and a stage that runs a
        // model — validate's probes — is a run
        // against this home like any task's: the flags go with every stage,
        // or the stages run levers the row's hash says are off (found on
        // review).
        let ChildInvocation {
            flags, passthrough, ..
        } = mecha_core::experiment::child_invocation(&world.config, arm, first.seed)?;
        // The first position whose notes were never written. Everything after
        // it lacks that experience, which is not the arm its rows name.
        let mut notes_lost_at = None;
        for planned_trial in rows.iter().copied() {
            let position = planned_trial
                .position
                .context("a lifetime row without a position")?;
            let mut trial = planned_trial.clone();
            let case = cases
                .iter()
                .find(|c| c.id == trial.task)
                .expect("planned from these cases");
            // A due stage — or a principal's act after a task — can run
            // only while no later position has finished: past that it
            // would act on sessions its tasks never ran under, and its
            // success would release the judge's hold on a treatment that
            // did not occur. Recorded skipped instead.
            let late = mecha_core::experiment::out_of_sequence(position, rows.iter().copied());
            // Whether this position's home was rendered for it. False only
            // when the render ahead of the principal failed: the row fails
            // and neither principal point is asked, since an owner act at a
            // position that never had its world is a line the ledger must
            // not carry.
            let mut world_ready = true;
            let mut world_error = String::new();
            match trial.status {
                TrialStatus::Pending | TrialStatus::Running => {
                    if limit.is_some_and(|l| ran >= l) {
                        return Ok(ran);
                    }
                    ran += 1;
                    eprintln!("· {} ({ran}) · {lifetime} position {position}", trial.id);
                    // The principal first: it may script refusals for this
                    // task, which the run child reads from the home — and
                    // its verbs run against the home's config, so the home
                    // is rendered for this task before it is asked. A
                    // failure here **fails the row and asks the principal
                    // nothing at this position**: the first cut printed and
                    // went on, so the owner's verbs ran against a home that
                    // was still the last position's, and the ledger carried
                    // an owner act at a position that never had its world
                    // (found on review).
                    // Rendered here for every lifetime, principal or not: a
                    // render that failed only inside `run_one` left the
                    // stages running against a home with no config for the
                    // position (found on review).
                    let ready = match notes_lost_at {
                        Some(at) => Err(anyhow::anyhow!(
                            "the work notes of position {at} were not written"
                        )),
                        None => render_home(store, manifest, world, arm, trial.seed, &home, false)
                            .and_then(|_| manifest.fixtures.apply_clock(&home, &case.id))
                            .context("the home could not be rendered"),
                    };
                    if let Err(e) = ready {
                        world_ready = false;
                        world_error = format!("{e:#}");
                        trial.status = TrialStatus::Failed;
                        trial.error = Some(format!("position {position} was not run: {e:#}"));
                        trial.finished_at = Some(chrono::Utc::now().to_rfc3339());
                        eprintln!("  failed: {e:#}");
                        // The refusal is a record, not a local: a resumed
                        // driver finds the row `Failed`, re-initialises
                        // its own flag and would ask the principal after
                        // the task at a position that never had its
                        // world — unless the ledger already says both
                        // points were skipped for that reason (found on
                        // review).
                        for point in [PrincipalPoint::BeforeTask, PrincipalPoint::AfterTask] {
                            if manifest.principal.is_some()
                                && !principal_done(&ledger, position, point)
                            {
                                let run = unrendered_line(
                                    &lifetime,
                                    &trial.arm,
                                    position,
                                    ExperimentStore::next_attempt(
                                        &ledger,
                                        torn,
                                        position,
                                        StageLever::Principal,
                                    ),
                                    point,
                                    &format!("{e:#}"),
                                );
                                store.record_stage(&run)?;
                                ledger.push(run);
                            }
                        }
                    } else if let Some(principal) = &manifest.principal {
                        if !principal_done(&ledger, position, PrincipalPoint::BeforeTask) {
                            let run = principal_call(
                                store,
                                mecha,
                                &home,
                                &flags,
                                &passthrough,
                                manifest,
                                principal,
                                arm,
                                &trial,
                                case,
                                &lifetime,
                                position,
                                PrincipalPoint::BeforeTask,
                                ExperimentStore::next_attempt(
                                    &ledger,
                                    torn,
                                    position,
                                    StageLever::Principal,
                                ),
                            )
                            .await;
                            store.record_stage(&run)?;
                            ledger.push(run);
                        }
                    }
                    if world_ready {
                        match run_one(store, manifest, mecha, world, arm, case, &home, &mut trial)
                            .await
                        {
                            Ok(()) => {}
                            Err(e) => {
                                trial.status = TrialStatus::Failed;
                                trial.error = Some(format!("{e:#}"));
                                trial.finished_at = Some(chrono::Utc::now().to_rfc3339());
                                eprintln!("  failed: {e:#}");
                            }
                        }
                    }
                    store.save_trial(&trial)?;
                }
                TrialStatus::Done | TrialStatus::Failed => {}
                TrialStatus::Unknown => {
                    eprintln!(
                        "mecha exp: `{lifetime}` stops at position {position}: row `{}` is in a state this build does not know",
                        trial.id
                    );
                    break;
                }
            }
            if notes_lost_at.is_none() && notes_lost(arm, &trial) {
                notes_lost_at = Some(position);
            }
            // The principal after the task: it judges what the run left and
            // closes what gold closes. Due while the task has finished and
            // the ledger lacks its line; skipped, like a stage, once a later
            // position has finished.
            if let Some(principal) = &manifest.principal {
                if world_ready
                    && matches!(trial.status, TrialStatus::Done | TrialStatus::Failed)
                    && !principal_done(&ledger, position, PrincipalPoint::AfterTask)
                {
                    let attempt = ExperimentStore::next_attempt(
                        &ledger,
                        torn,
                        position,
                        StageLever::Principal,
                    );
                    let run = if late {
                        skipped_line(
                            &lifetime,
                            &trial.arm,
                            StageLever::Principal,
                            position,
                            attempt,
                            Some(PrincipalPoint::AfterTask),
                        )
                    } else {
                        principal_call(
                            store,
                            mecha,
                            &home,
                            &flags,
                            &passthrough,
                            manifest,
                            principal,
                            arm,
                            &trial,
                            case,
                            &lifetime,
                            position,
                            PrincipalPoint::AfterTask,
                            attempt,
                        )
                        .await
                    };
                    if run.status == mecha_core::experiment::StageStatus::Skipped {
                        eprintln!(
                            "  ↳ principal (after_task) · skipped: a later position had already finished"
                        );
                    }
                    trial.owner_actions = Some(run.acts.len());
                    store.record_stage(&run)?;
                    ledger.push(run);
                    store.save_trial(&trial)?;
                }
                // Grade state while this position still owns the world. A later
                // task may legitimately change it, so never regrade historical rows.
                if world_ready
                    && !late
                    && trial.fixture_checked.is_none()
                    && matches!(trial.status, TrialStatus::Done | TrialStatus::Failed)
                {
                    if let Some(checks) = principal.postconditions.get(&case.id) {
                        let results: Vec<_> = checks
                            .iter()
                            .map(|c| c.grade(&home.join("fixtures")))
                            .collect();
                        let passed = !results.is_empty() && results.iter().all(|c| c.passed);
                        trial.passed = Some(trial.passed == Some(true) && passed);
                        trial.fixture_checked = Some(passed);
                        trial.checks.extend(results);
                        store.save_trial(&trial)?;
                    }
                }
            }
            for stage in stages_due(&manifest.schedule, position, &stages_off, &ledger) {
                let attempt = ExperimentStore::next_attempt(&ledger, torn, position, stage);
                // A stage after a position whose home was never rendered would
                // run against a home with no config for it — at position 0,
                // with no config at all — and record `Done`; skipped with the
                // render's reason instead, which holds the judge, as a stage
                // that did not run must (found on review).
                if !world_ready {
                    let mut run =
                        skipped_line(&lifetime, &trial.arm, stage, position, attempt, None);
                    run.error = Some(format!(
                        "position {position} was not run, so neither was the stage: {world_error}"
                    ));
                    eprintln!("  ↳ {} · skipped: {world_error}", stage.as_str());
                    store.record_stage(&run)?;
                    ledger.push(run);
                    continue;
                }
                if late {
                    let run = skipped_line(&lifetime, &trial.arm, stage, position, attempt, None);
                    eprintln!(
                        "  ↳ {} · skipped: a later position had already finished; a stage after {position} cannot run in sequence",
                        stage.as_str()
                    );
                    store.record_stage(&run)?;
                    ledger.push(run);
                    continue;
                }
                let run = run_stage(
                    store,
                    mecha,
                    &home,
                    &flags,
                    &passthrough,
                    manifest,
                    &trial,
                    &lifetime,
                    stage,
                    position,
                    attempt,
                )
                .await;
                store.record_stage(&run)?;
                ledger.push(run);
            }
        }
    }
    Ok(ran)
}

/// A ledger line for a stage — or a principal's call — the driver could
/// no longer run in sequence.
fn skipped_line(
    lifetime: &str,
    arm: &str,
    stage: StageLever,
    position: u32,
    attempt: u32,
    point: Option<PrincipalPoint>,
) -> mecha_core::experiment::StageRun {
    let now = chrono::Utc::now().to_rfc3339();
    mecha_core::experiment::StageRun {
        lifetime: lifetime.to_string(),
        arm: arm.to_string(),
        stage,
        after_position: position,
        attempt,
        started_at: now.clone(),
        finished_at: now,
        status: mecha_core::experiment::StageStatus::Skipped,
        exit_code: None,
        error: Some(format!(
            "a later position had finished before this could run after {position}; out of sequence, not run"
        )),
        point,
        acts: Vec::new(),
        refusals: Vec::new(),
    }
}

/// Whether a finished position of a notes arm left no notes behind it. A row
/// that failed after its notes were written has lost nothing.
fn notes_lost(arm: &mecha_core::experiment::Arm, trial: &Trial) -> bool {
    arm.memory == Some(ArmMemory::RecallNotes)
        && trial.status == TrialStatus::Failed
        && !trial.notes_write.as_ref().is_some_and(|w| w.completed)
}

/// The principal's line for a position that was not run, its home not
/// rendered or an earlier one's notes lost: skipped, with why, at both points — so `principal_done`
/// holds on every later pass and no owner act is ever asked for at a
/// position that never had its world.
fn unrendered_line(
    lifetime: &str,
    arm: &str,
    position: u32,
    attempt: u32,
    point: PrincipalPoint,
    error: &str,
) -> mecha_core::experiment::StageRun {
    let mut run = skipped_line(
        lifetime,
        arm,
        StageLever::Principal,
        position,
        attempt,
        Some(point),
    );
    run.error = Some(format!(
        "position {position} was not run, so the principal was not asked: {error}"
    ));
    run
}

/// Whether the ledger shows the principal's call at this point done.
fn principal_done(
    ledger: &[mecha_core::experiment::StageRun],
    position: u32,
    point: PrincipalPoint,
) -> bool {
    ledger.iter().any(|r| {
        r.stage == StageLever::Principal
            && r.after_position == position
            && r.point == Some(point)
            && matches!(
                r.status,
                mecha_core::experiment::StageStatus::Done
                    | mecha_core::experiment::StageStatus::Skipped
            )
    })
}

/// The draft a release names, resolved by **the CLI's own selection rule**
/// (`outbox::select`, over every item in the store as `outbox approve`
/// itself resolves it) and then required to be pending — so the item the
/// driver vets is the item the verb will act on, and there is one rule,
/// not a mirror of it (the first cut hand-mirrored the prefix rule, and
/// nothing would have caught the two drifting apart; found on review).
fn release_target(
    items: &[mecha_core::outbox::OutboxItem],
    named: &str,
) -> std::result::Result<mecha_core::outbox::OutboxItem, String> {
    let selection = crate::commands::outbox::Selection {
        ids: vec![named.to_string()],
        ..Default::default()
    };
    let chosen = crate::commands::outbox::select(items.to_vec(), &selection)
        .map_err(|e| format!("{e:#}"))?;
    match chosen.as_slice() {
        [one] if one.status == "pending" => Ok(one.clone()),
        [one] => Err(format!(
            "`{named}` names draft {}, which is {} rather than pending",
            one.id, one.status
        )),
        _ => Err(format!("`{named}` names {} drafts; name one", chosen.len())),
    }
}

/// The principal's call at one point of one position (Part II §16, §21.1):
/// the trial's state on its stdin — the case, the graded row after the
/// task, what the run left in the outbox and the question store — and its
/// answer read back as the owner's verbs to run and the refusals to
/// script. **The driver runs the verbs**, each a child `mecha` against
/// the trial home from the closed set `allowed_verb` names, so the
/// principal is pure and the record is the driver's: every act, with its
/// exit status, is on the ledger line. Never an `Err`: a principal that
/// could not act is a failed line, and `stage_health` holds the verdict
/// over it — a treatment not known to have occurred.
#[allow(clippy::too_many_arguments)]
async fn principal_call(
    store: &ExperimentStore,
    mecha: &Path,
    home: &Path,
    flags: &[String],
    passthrough: &[String],
    manifest: &Manifest,
    principal: &mecha_core::experiment::Principal,
    arm: &mecha_core::experiment::Arm,
    trial: &Trial,
    case: &mecha_core::eval::EvalCase,
    lifetime: &str,
    position: u32,
    point: PrincipalPoint,
    attempt: u32,
) -> mecha_core::experiment::StageRun {
    use mecha_core::experiment::{PrincipalInput, PrincipalOutput, StageRun, StageStatus};
    let started = std::time::Instant::now();
    let mut run = StageRun {
        lifetime: lifetime.to_string(),
        arm: trial.arm.clone(),
        stage: StageLever::Principal,
        after_position: position,
        attempt,
        started_at: chrono::Utc::now().to_rfc3339(),
        finished_at: String::new(),
        status: StageStatus::Running,
        exit_code: None,
        error: None,
        point: Some(point),
        acts: Vec::new(),
        refusals: Vec::new(),
    };
    if let Err(e) = store.record_stage(&run) {
        run.status = StageStatus::Failed;
        run.error = Some(format!("the ledger could not take the running line: {e:#}"));
        run.finished_at = chrono::Utc::now().to_rfc3339();
        return run;
    }
    run.status = StageStatus::Failed;
    let log = store.stage_log(lifetime, position, StageLever::Principal, attempt);
    let workspace = store.stage_workspace(lifetime);
    let reference = ExperimentRef {
        exp_id: manifest.name.clone(),
        trial_id: lifetime.to_string(),
        arm: trial.arm.clone(),
        actor: lifetime.to_string(),
        role: Some("principal".into()),
        task: format!("principal:{}", point.as_str()),
        repetition: trial.repetition,
        condition_hash: trial.condition_hash.clone(),
    };
    // Two environments: the `mecha` children need the provider and search
    // key variables the run child gets; the principal executable — pure by
    // contract, never a model call, a third party named by a path — gets
    // the base set only, on the rule `connect` keeps for MCP servers
    // (found on review).
    let env_for = |cmd: &mut tokio::process::Command, keys: &[String]| -> Result<()> {
        cmd.env_clear();
        for (k, v) in mecha_core::sandbox::Sandbox::child_env(keys) {
            cmd.env(k, v);
        }
        cmd.env("MECHA_HOME", home)
            .env(mecha_core::session::SESSION_KIND_ENV, "experiment")
            .env(EXPERIMENT_REF_ENV, serde_json::to_string(&reference)?)
            .env("MECHA_BIN", mecha)
            .current_dir(&workspace);
        Ok(())
    };
    // The open questions, read once: the principal sees them, and an
    // answer's act is resolved against the same list.
    let open_questions: Vec<mecha_core::questions::Question> = if home.join("questions").is_dir() {
        mecha_core::questions::QuestionStore::open(home.join("questions"))
            .and_then(|s| s.open_items())
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    // The pending drafts, read once for the same reason: a release names
    // one, and the driver checks the draft it names against this list. The
    // snapshot predates the principal's answer, and that is safe only
    // because `outbox edit` rewrites a draft's args and never its tool, and
    // a draft resolved between here and the act is refused by the CLI's own
    // pending check — an edit verb that could move a draft's tool would
    // invalidate this vet (found on review). A
    // read: open only what exists, on the doctor's rule that an
    // examination must not create what it was about to report. An
    // unreadable store is a failed call, never an empty queue.
    let outbox_items: Result<Vec<mecha_core::outbox::OutboxItem>> = if home.join("outbox").is_dir()
    {
        mecha_core::outbox::OutboxStore::open(home.join("outbox")).and_then(|s| s.items())
    } else {
        Ok(Vec::new())
    };
    let pending_outbox: Result<Vec<mecha_core::outbox::OutboxItem>> = outbox_items
        .as_ref()
        .map(|items| {
            items
                .iter()
                .filter(|i| i.status == "pending")
                .cloned()
                .collect()
        })
        .map_err(|e| anyhow::anyhow!("{e:#}"));
    // The fixture servers this arm's verbs can reach: the manifest's, or
    // none when the arm has MCP off — `--no-mcp` rides on every verb the
    // driver runs for the principal, so the board and the mailbox are out
    // of reach for that arm and the principal is told so.
    let fixtures: Vec<String> = if flags.iter().any(|f| f == "--no-mcp") {
        Vec::new()
    } else {
        manifest.fixtures.names()
    };
    let outcome: Result<PrincipalOutput> = async {
        // First, before anything else can fail: a principal that failed to
        // answer must not leave the last position's refusals armed for
        // this task — the failure is on the ledger, but the task would
        // have run under a treatment nobody asked for (found on review).
        if point == PrincipalPoint::BeforeTask {
            mecha_core::experiment::write_denials(home, &[])
                .context("clearing the last position's refusals")?;
        }
        std::fs::create_dir_all(&workspace)?;
        if let Some(parent) = log.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let input = PrincipalInput {
            point,
            experiment: manifest.name.clone(),
            lifetime: lifetime.to_string(),
            arm: trial.arm.clone(),
            position,
            home: home.to_path_buf(),
            workspace: workspace.clone(),
            case: case.clone(),
            trial: (point == PrincipalPoint::AfterTask).then(|| trial.clone()),
            pending_outbox: pending_outbox
                .as_ref()
                .map(|v| v.clone())
                .map_err(|e| anyhow::anyhow!("the home's outbox could not be read: {e:#}"))?,
            open_questions: open_questions.clone(),
            fixtures: fixtures.clone(),
        };
        // The manifest's relative file paths — the script, its policy —
        // are written against the checkout `exp run` is started from, and
        // the principal runs from the lifetime's scratch workspace, where
        // they name nothing. Resolved the way a fixture server's are; a
        // command on `PATH` and an absolute path are left alone.
        let mut command = principal.command.clone();
        let base = std::env::current_dir().context("cannot determine the working directory")?;
        mecha_core::experiment::resolve_file_args(&mut command, &base);
        let (exe, args) = command
            .split_first()
            .context("the principal names no executable")?;
        let mut cmd = tokio::process::Command::new(exe);
        cmd.args(args);
        env_for(&mut cmd, &[])?;
        let err =
            std::fs::File::create(&log).with_context(|| format!("creating {}", log.display()))?;
        cmd.stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::from(err));
        // One deadline over the whole exchange — the write of the state,
        // the wait, the read of the answer — driven concurrently, and the
        // child killed when the deadline drops it: a principal that never
        // drained a payload past the pipe buffer used to wedge the driver
        // on a running line with nothing to cancel the write (found on
        // review).
        cmd.kill_on_drop(true);
        let mut child = cmd
            .spawn()
            .with_context(|| format!("spawning the principal `{exe}`"))?;
        let _covered = child.id().map(crate::follow::cover_child);
        let mut stdin = child.stdin.take().context("the principal's stdin")?;
        let payload = serde_json::to_string(&input)?;
        let exchange = async move {
            use tokio::io::AsyncWriteExt;
            let write = async move {
                stdin.write_all(payload.as_bytes()).await?;
                stdin.shutdown().await?;
                // Dropped here, not at the end of the exchange: the drop is
                // what closes the pipe, and a principal reading its state
                // to end-of-file waits for exactly that (found on smoke).
                drop(stdin);
                Ok::<(), std::io::Error>(())
            };
            let (written, output) = tokio::join!(write, child.wait_with_output());
            // The principal's own exit status and stderr before the pipe's
            // complaint, for the same reason as the task source's.
            let output = output.context("waiting for the principal")?;
            if let Err(e) = written {
                anyhow::ensure!(
                    !output.status.success(),
                    "the principal exited 0 without reading its state: {e}"
                );
            }
            Ok::<_, anyhow::Error>(output)
        };
        let output = match tokio::time::timeout(
            std::time::Duration::from_secs(principal.timeout_secs),
            exchange,
        )
        .await
        {
            Ok(o) => o?,
            Err(_) => anyhow::bail!(
                "the principal did not answer within {}s; its stderr is at {}",
                principal.timeout_secs,
                log.display()
            ),
        };
        // Uncovered once reaped: the pid may belong to something else now.
        drop(_covered);
        anyhow::ensure!(
            output.status.success(),
            "the principal exited {}; its stderr is at {}",
            output.status,
            log.display()
        );
        let text = String::from_utf8_lossy(&output.stdout);
        let start = text.find('{').context("the principal printed no JSON")?;
        serde_json::from_str::<PrincipalOutput>(&text[start..])
            .context("the principal's answer is not the contract's shape")
    }
    .await;
    match outcome {
        Err(e) => run.error = Some(format!("{e:#}")),
        Ok(answer) => {
            let mut failures = Vec::new();
            // Refusals for the task about to run, written for the child;
            // an empty list clears what an earlier position scripted.
            if point == PrincipalPoint::BeforeTask {
                if let Err(e) = mecha_core::experiment::write_denials(home, &answer.deny) {
                    failures.push(format!("the denials file could not be written: {e:#}"));
                }
            } else if !answer.deny.is_empty() {
                failures.push("refusals are scripted before a task, not after it".into());
            }
            for request in answer.acts {
                let mut act = mecha_core::experiment::PrincipalAct::from(request);
                // The arm's fixtures, not the manifest's: under `--no-mcp`
                // the arm reaches none, and both server verbs read the same
                // word off the same scope (found on review).
                if let Err(reason) =
                    mecha_core::experiment::permitted_verb(&act.verb, !fixtures.is_empty())
                {
                    act.ok = Some(false);
                    failures.push(reason);
                    run.acts.push(act);
                    continue;
                }
                // A release is checked against the draft it names: the
                // draft must be pending in this home and its tool must be a
                // fixture server's, by prefix — a builtin sink (`http_fetch`)
                // or an unprefixed server's tool lands somewhere the driver
                // cannot see, so it is refused. `--all` is refused with them:
                // the principal names each draft, and the driver vets each.
                // And the release runs under the *local* `--yes`, the
                // driver's word: a draft written in a tainted conversation
                // confirms on a terminal the driver does not have, and the
                // principal may not carry the flag itself (found on the
                // design).
                if mecha_core::experiment::is_release(&act.verb) {
                    let refusal = match mecha_core::experiment::release_named(&act.verb) {
                        Err(e) => Some(e),
                        Ok(named) => match release_target(
                            outbox_items.as_deref().unwrap_or(&[]),
                            &named,
                        ) {
                            Err(e) => Some(e),
                            Ok(item)
                                if !mecha_core::experiment::release_target_is_fixture(
                                    &item.tool,
                                    &fixtures,
                                ) =>
                            {
                                Some(format!(
                                    "draft {} would execute `{}`, which is not a fixture server's tool ({})",
                                    item.id,
                                    item.tool,
                                    if fixtures.is_empty() {
                                        "this arm reaches none".to_string()
                                    } else {
                                        format!("fixtures: {}", fixtures.join(", "))
                                    }
                                ))
                            }
                            Ok(_) => None,
                        },
                    };
                    if let Some(reason) = refusal {
                        act.ok = Some(false);
                        failures.push(reason);
                        run.acts.push(act);
                        continue;
                    }
                    act.verb.push("--yes".into());
                }
                // A question's answer resumes a run whose jail the question
                // recorded, and the driver's `--workspace` beats the resume's
                // own fallback — so the act names that jail, and an id no
                // open question carries is refused rather than resumed
                // somewhere its run never saw (found on review). Any other
                // act runs from the point's directory: the lifetime's scratch
                // workspace before the task (the trial's is not staged yet),
                // the trial's after it.
                let resumes = act
                    .verb
                    .starts_with(&["questions".to_string(), "answer".to_string()]);
                let act_workspace: Option<PathBuf> = if resumes {
                    act.verb
                        .get(2)
                        .and_then(|id| open_questions.iter().find(|q| &q.id == id))
                        .map(|q| {
                            q.workspace.clone().unwrap_or_else(|| match point {
                                PrincipalPoint::AfterTask => store.workspace_for(&trial.id),
                                _ => workspace.clone(),
                            })
                        })
                } else {
                    Some(match point {
                        PrincipalPoint::AfterTask => store.workspace_for(&trial.id),
                        _ => workspace.clone(),
                    })
                };
                let Some(act_workspace) = act_workspace else {
                    act.ok = Some(false);
                    failures.push(format!(
                        "`{}` names no question open at this position",
                        act.verb.join(" ")
                    ));
                    run.acts.push(act);
                    continue;
                };
                let status: Result<std::process::ExitStatus> = async {
                    let mut cmd = tokio::process::Command::new(mecha);
                    // The driver's options *before* the verb: they are
                    // global, and `tasks steer` takes trailing arguments
                    // that would swallow anything after its text into the
                    // owner's steering message (found on review). The
                    // workspace is named because `[tools] workspace` rides
                    // into the home's config and beats the cwd.
                    // The trial's own workspace and the run's posture: an
                    // act may resume the parked run (`questions answer`),
                    // and a continuation jailed to the scratch directory
                    // failed every fixture read while exiting 0, and one
                    // without `--yes` had every call blocked under the
                    // operator's ask posture — both recorded done (found
                    // on review). `--workspace` and `--yes` are the
                    // driver's, so the principal cannot move either.
                    // Before the task the trial's workspace is not staged
                    // yet (run_one stages it), so an act runs from the
                    // lifetime's scratch workspace; after it, from the
                    // trial's, where the parked continuation lives (found
                    // on review).
                    cmd.arg("--workspace")
                        .arg(&act_workspace)
                        .arg("--yes")
                        .args(flags);
                    // The case's own ceilings, as the run child carries
                    // them: a verb that resumes the parked run is that task
                    // continuing, and a compaction case whose continuation
                    // compacted at the arm's threshold graded the harness
                    // rather than the arm (found on review). Under the same
                    // pins — the arm's overrides.
                    let pinned = |key: &str| arm_moves(arm, key);
                    if let Some(n) = case.max_turns.filter(|_| !pinned("max_turns")) {
                        cmd.arg("--max-turns").arg(n.to_string());
                    }
                    if let Some(n) = case
                        .compact_at_tokens
                        .filter(|_| !pinned("compact_at_tokens"))
                    {
                        cmd.arg("--compact-at").arg(n.to_string());
                    }
                    cmd.args(&act.verb);
                    // `env_for` also sets the child's cwd: the lifetime's
                    // scratch workspace beside the ledger, an empty directory
                    // the driver made, so `Config::load` finds no project
                    // `mecha.toml` there and nothing can replace the home's
                    // `[[mcp]]` under a vetted release — stricter than the
                    // trial's staged workspace, which is a fixture's copy
                    // (questioned on review; the cwd is set, here).
                    env_for(&mut cmd, passthrough)?;
                    // The refusals scripted for this task reach a verb that
                    // resumes the parked run (`questions answer`): the
                    // continuation is the same task under the same
                    // treatment (found on review).
                    let denials = mecha_core::experiment::denials_file(home);
                    if denials.exists() {
                        cmd.env(mecha_core::tool::DENIALS_FILE_ENV, &denials);
                    }
                    let out = std::fs::OpenOptions::new().append(true).open(&log)?;
                    let err = out.try_clone()?;
                    cmd.stdin(std::process::Stdio::null())
                        .stdout(std::process::Stdio::from(out))
                        .stderr(std::process::Stdio::from(err));
                    // The principal's deadline bounds each verb too, and
                    // the child dies with the dropped future: a resumed run
                    // with no ceiling used to wedge the driver on a running
                    // line (found on review).
                    cmd.kill_on_drop(true);
                    let mut child = cmd
                        .spawn()
                        .with_context(|| format!("running `mecha {}`", act.verb.join(" ")))?;
                    // Covered like a trial: a resumed run runs a model (D13).
                    let _covered = child.id().map(crate::follow::cover_child);
                    match tokio::time::timeout(
                        std::time::Duration::from_secs(principal.timeout_secs),
                        child.wait(),
                    )
                    .await
                    {
                        Ok(status) => status
                            .with_context(|| format!("running `mecha {}`", act.verb.join(" "))),
                        Err(_) => anyhow::bail!(
                            "`mecha {}` did not finish within {}s",
                            act.verb.join(" "),
                            principal.timeout_secs
                        ),
                    }
                }
                .await;
                match status {
                    Ok(s) => {
                        act.exit_code = s.code();
                        act.ok = Some(s.success());
                        if !s.success() {
                            failures.push(format!("`mecha {}` exited {s}", act.verb.join(" ")));
                        }
                    }
                    Err(e) => {
                        act.ok = Some(false);
                        failures.push(format!("{e:#}"));
                    }
                }
                run.acts.push(act);
            }
            if failures.is_empty() {
                run.status = StageStatus::Done;
                run.exit_code = Some(0);
            } else {
                run.error = Some(failures.join("; "));
            }
        }
    }
    // After the acts, not before them: an act may resume the parked run on
    // the same session, and a refusal the continuation walked into must
    // count — a refusal that never fired is on the line, and said, rather
    // than recorded like one that did (found on review, twice).
    if point == PrincipalPoint::AfterTask {
        match mecha_core::experiment::read_denials(home) {
            Ok(rules) if !rules.is_empty() => {
                // A session that cannot be read is unknown, never zero: a
                // child that crashed after the model's turns may have
                // walked into every refusal, and the line fails rather
                // than claim it did not (found on review).
                let session_text = trial.session_id.as_ref().and_then(|id| {
                    std::fs::read_to_string(home.join("sessions").join(format!("{id}.jsonl"))).ok()
                });
                run.refusals =
                    mecha_core::experiment::refusal_outcomes(&rules, session_text.as_deref());
                if session_text.is_none() {
                    run.status = StageStatus::Failed;
                    let note = "the task's session could not be read, so the refusals' firings are unknown".to_string();
                    run.error = Some(match run.error.take() {
                        Some(prior) => format!("{prior}; {note}"),
                        None => note,
                    });
                }
                for r in run.refusals.iter().filter(|r| r.fired == Some(0)) {
                    eprintln!(
                        "  ↳ the scripted refusal of `{}` ({}) never fired at position {position}",
                        r.tool, r.reason
                    );
                }
            }
            Ok(_) => {}
            // An unreadable store is a finding: a line that read like a
            // position where nothing was scripted would be the reading
            // this field exists to prevent (found on review).
            Err(e) => {
                run.status = StageStatus::Failed;
                let note = format!("the denials file could not be read back: {e:#}");
                run.error = Some(match run.error.take() {
                    Some(prior) => format!("{prior}; {note}"),
                    None => note,
                });
            }
        }
    }
    run.finished_at = chrono::Utc::now().to_rfc3339();
    eprintln!(
        "  ↳ principal ({}) · {} · {} act(s) · {}s",
        point.as_str(),
        match run.status {
            StageStatus::Done => "ok",
            _ => "FAILED",
        },
        run.acts.len(),
        started.elapsed().as_secs()
    );
    run
}

/// One loop stage as a child `mecha` verb against the lifetime's home, with
/// the run child's environment allowlist and the same session kind, run
/// from a scratch workspace beside the ledger (never from the home, which
/// a path jail refuses to cover), its output on the store. Never an `Err`: a stage that failed is
/// a ledger line saying so, and the lifetime goes on — the failure is part
/// of what the next task started from.
#[allow(clippy::too_many_arguments)]
async fn run_stage(
    store: &ExperimentStore,
    mecha: &Path,
    home: &Path,
    flags: &[String],
    passthrough: &[String],
    manifest: &Manifest,
    after: &Trial,
    lifetime: &str,
    stage: mecha_core::experiment::StageLever,
    position: u32,
    attempt: u32,
) -> mecha_core::experiment::StageRun {
    use mecha_core::experiment::{StageRun, StageStatus};
    let started = std::time::Instant::now();
    let started_at = chrono::Utc::now().to_rfc3339();
    let log = store.stage_log(lifetime, position, stage, attempt);
    let mut run = StageRun {
        lifetime: lifetime.to_string(),
        arm: after.arm.clone(),
        stage,
        after_position: position,
        attempt,
        started_at,
        finished_at: String::new(),
        status: StageStatus::Running,
        exit_code: None,
        error: None,
        point: None,
        acts: Vec::new(),
        refusals: Vec::new(),
    };
    // The running line first, so a driver killed mid-stage leaves a record
    // and the rerun takes the next attempt number rather than this one's
    // log. Its own failure is the stage's: nothing spawns over a ledger
    // that cannot be written.
    if let Err(e) = store.record_stage(&run) {
        run.status = StageStatus::Failed;
        run.error = Some(format!("the ledger could not take the running line: {e:#}"));
        run.finished_at = chrono::Utc::now().to_rfc3339();
        return run;
    }
    run.status = StageStatus::Failed;
    let outcome: Result<std::process::ExitStatus> = async {
        let argv =
            stage_argv(stage, flags).context("a config-switch lever is not a stage to run")?;
        if let Some(parent) = log.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let out =
            std::fs::File::create(&log).with_context(|| format!("creating {}", log.display()))?;
        let err = out.try_clone()?;
        let reference = ExperimentRef {
            exp_id: manifest.name.clone(),
            trial_id: lifetime.to_string(),
            arm: after.arm.clone(),
            actor: lifetime.to_string(),
            role: Some(format!("stage:{}", stage.as_str())),
            task: format!("stage:{}", stage.as_str()),
            repetition: after.repetition,
            condition_hash: after.condition_hash.clone(),
        };
        let workspace = store.stage_workspace(lifetime);
        std::fs::create_dir_all(&workspace)
            .with_context(|| format!("creating {}", workspace.display()))?;
        let mut cmd = tokio::process::Command::new(mecha);
        // Explicit, as the run child's is: `[tools] workspace` rides into
        // the trial home's config verbatim and would beat the cwd, jailing
        // a stage's probes to the operator's project directory instead
        // (found on review).
        cmd.arg("--workspace")
            .arg(&workspace)
            .args(&argv)
            .current_dir(&workspace);
        cmd.env_clear();
        for (k, v) in mecha_core::sandbox::Sandbox::child_env(passthrough) {
            cmd.env(k, v);
        }
        cmd.env("MECHA_HOME", home)
            .env(mecha_core::session::SESSION_KIND_ENV, "experiment")
            .env(EXPERIMENT_REF_ENV, serde_json::to_string(&reference)?)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::from(out))
            .stderr(std::process::Stdio::from(err));
        cmd.status()
            .await
            .with_context(|| format!("spawning mecha {}", argv.join(" ")))
    }
    .await;
    match outcome {
        Ok(status) if status.success() => {
            run.status = StageStatus::Done;
            run.exit_code = status.code();
        }
        Ok(status) => {
            run.exit_code = status.code();
            run.error = Some(format!(
                "exit {}; its output is at {}",
                status,
                log.display()
            ));
        }
        Err(e) => run.error = Some(format!("{e:#}")),
    }
    run.finished_at = chrono::Utc::now().to_rfc3339();
    eprintln!(
        "  ↳ {} · {} · {}s",
        stage.as_str(),
        match run.status {
            StageStatus::Done => "ok",
            _ => "FAILED",
        },
        started.elapsed().as_secs()
    );
    run
}

/// What rendering a trial home for one task leaves the caller: the arm's
/// CLI-only levers as flags, and the key variables the child needs.
struct Rendered {
    flags: Vec<String>,
    passthrough: Vec<String>,
}

/// Render the home's `config.toml` for the task about to run: the arm
/// (`child_invocation`), then the manifest's fixtures
/// — the `[[mcp]]` list becomes exactly the fixture servers, each with its
/// store under the home created and seeded once — and the fixture charter
/// over the seeded one — every store fresh from its seed when `fresh`, a
/// `single`'s rule. Called by `run_one`, and by the lifetime driver
/// **before position 0's `before_task` principal call**: a verb the
/// principal asks for there runs against the home's config, and until this
/// wrote one the home had none — so `tasks set` found no board and
/// `outbox approve` no server, at the one position where the fixtures were
/// meant to be reachable first (found on the design).
fn render_home(
    store: &ExperimentStore,
    manifest: &Manifest,
    world: &mecha_core::trial_env::World,
    arm: &mecha_core::experiment::Arm,
    seed: Option<u64>,
    home: &Path,
    fresh: bool,
) -> Result<Rendered> {
    let ChildInvocation {
        mut config,
        flags,
        passthrough,
    } = mecha_core::experiment::child_invocation(&world.config, arm, seed)?;
    // The manifest's paths are written against the checkout `exp run` is
    // started from; a server is spawned from the trial's workspace.
    let base = std::env::current_dir().context("cannot determine the working directory")?;
    // The environment's servers keep their state under the home, from the
    // store `run` built — unless fixture servers replace them all.
    if manifest.fixtures.is_empty() {
        mecha_core::trial_env::place_stores(
            &config,
            &store.stores_cache(&world.digest),
            home,
            fresh,
        )?;
        mecha_core::trial_env::bind_stores(&mut config, home);
    }
    manifest.fixtures.apply(&mut config, home, &base, fresh)?;
    manifest.fixtures.apply_charter(home, &base)?;
    std::fs::write(home.join("config.toml"), toml::to_string_pretty(&config)?)
        .with_context(|| format!("writing {}", home.join("config.toml").display()))?;
    Ok(Rendered { flags, passthrough })
}

fn experiment_judge(
    manifest: &Manifest,
    cfg: &mecha_core::config::Config,
) -> Result<mecha_core::eval::Judge> {
    let spec = manifest
        .judge
        .as_ref()
        .context("no experiment judge configured")?;
    let (_, provider_cfg) = cfg.provider(Some(&spec.provider))?;
    Ok(mecha_core::eval::Judge::new(
        mecha_core::provider::build(provider_cfg)?,
        Some(spec.model.clone()),
    ))
}

/// The request file naming a trial home's memory store, creating the store
/// on the arm's first task. Outside the trial's workspace, as a request
/// must be, and private.
///
/// The store is made by a child whose `MECHA_HOME` is the trial home, never
/// by this process: a store under a mecha home is admitted only to the
/// process whose own home it is (`memory_session::authority::admit_home`),
/// and the driver's home is the operator's. Made here, the first real run
/// was refused with "live Mecha directories are not memory roots", because a
/// trial home sits under the operator's.
#[cfg(feature = "memory-prototype")]
fn memory_request(mecha: &Path, home: &Path) -> Result<PathBuf> {
    use mecha_core::memory_home;
    use std::os::unix::fs::OpenOptionsExt;
    if !memory_home::initialized(home) {
        let mut init = std::process::Command::new(mecha);
        init.args(["memory-session", "init"]).env_clear();
        for (k, v) in mecha_core::sandbox::Sandbox::child_env(&[]) {
            init.env(k, v);
        }
        let made = init
            .env("MECHA_HOME", home)
            .stdin(std::process::Stdio::null())
            .output()
            .context("starting `mecha memory-session init` for the trial home")?;
        anyhow::ensure!(
            made.status.success() && memory_home::initialized(home),
            "the trial home's memory store could not be made: {}",
            String::from_utf8_lossy(&made.stderr).trim()
        );
    }
    let request = memory_home::request(home)?;
    let path = memory_home::dir(home).join("request.json");
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&path)
        .with_context(|| format!("writing {}", path.display()))?;
    std::io::Write::write_all(&mut file, &serde_json::to_vec(&request)?)?;
    Ok(path)
}
#[cfg(not(feature = "memory-prototype"))]
fn memory_request(_mecha: &Path, _home: &Path) -> Result<PathBuf> {
    anyhow::bail!(
        "this build has no agent memory; a memory arm needs the `memory-prototype` feature"
    )
}

/// No grade or workspace enters the writer's invocation.
#[cfg(feature = "memory-prototype")]
const NOTES_TRIES: usize = 3;

#[cfg(feature = "memory-prototype")]
async fn write_notes(
    mecha: &Path,
    home: &Path,
    reference: &ExperimentRef,
    passthrough: &[String],
    provider: &str,
    model: &str,
) -> Result<mecha_core::work_notes::Report> {
    let child = tokio::process::Command::new(mecha)
        .args([
            "notes",
            "write",
            "--json",
            "--provider",
            provider,
            "--model",
            model,
        ])
        .env_clear()
        .envs(mecha_core::sandbox::Sandbox::child_env(passthrough))
        .current_dir(home)
        .env("MECHA_HOME", home)
        .env(mecha_core::session::SESSION_KIND_ENV, trial_kind(false))
        .env(EXPERIMENT_REF_ENV, serde_json::to_string(reference)?)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .context("starting `mecha notes write`")?;
    let _covered = child.id().map(crate::follow::cover_child);
    let out = child.wait_with_output().await?;
    anyhow::ensure!(
        out.status.success(),
        "notes write ({}): {}",
        out.status,
        String::from_utf8_lossy(&out.stderr).trim()
    );
    serde_json::from_slice(&out.stdout).context("notes write did not report its work")
}

/// One trial: the arm's home and config, a fresh workspace, the child, the
/// grade, the stats. Everything the trial learned is on its row when this
/// returns; a failure anywhere is the row's `error`, never a missing row.
#[allow(clippy::too_many_arguments)]
async fn run_one(
    store: &ExperimentStore,
    manifest: &Manifest,
    mecha: &Path,
    world: &mecha_core::trial_env::World,
    arm: &mecha_core::experiment::Arm,
    case: &mecha_core::eval::EvalCase,
    home: &Path,
    trial: &mut Trial,
) -> Result<()> {
    let prompt = match &case.prompt {
        Prompt::One(p) => p.clone(),
        Prompt::Many(_) => anyhow::bail!(
            "case `{}` is multi-turn; `exp` drives one prompt per trial today",
            case.id
        ),
    };
    let home = home.to_path_buf();
    let Rendered { flags, passthrough } = render_home(
        store,
        manifest,
        world,
        arm,
        trial.seed,
        &home,
        // A `single`'s per-arm home is shared by every trial of the arm, so
        // each starts its fixture stores from the seed; a lifetime carries
        // what the last task left (found on review).
        manifest.kind == TrialKind::Single,
    )?;
    manifest.fixtures.apply_clock(&home, &case.id)?;
    // A knob is pinned for this task if the arm moves it: the case's
    // ceiling flag below must not override
    // it, since a flag beats the rendered config.
    let pinned = |key: &str| arm_moves(arm, key);

    let driven = manifest.tasks.driven;
    let workspace = store.trial_workspace(&manifest.tasks, &trial.id);
    if workspace.exists() {
        std::fs::remove_dir_all(&workspace)?;
    }
    if driven {
        // The clone is the source's to make, and it refuses a tree that is
        // not empty: the fixture is not staged over it.
        std::fs::create_dir_all(&workspace)
            .with_context(|| format!("creating {}", workspace.display()))?;
    } else {
        mecha_core::eval::stage_workspace(&manifest.tasks.fixture, &workspace)
            .with_context(|| format!("staging {}", manifest.tasks.fixture.display()))?;
    }
    // A task source puts the world in this task's starting state — after
    // the home and its fixture stores are rendered, before the child runs.
    // Its failure is the row's: a task run against a world that was not
    // set up would grade something else under this task's name.
    if manifest.tasks.has_source() {
        let env = source_env_for(driven, mecha, &home, &workspace, &case.id);
        source_call(
            &manifest.tasks,
            &["setup", &case.id],
            &env,
            &workspace,
            None,
        )
        .await
        .with_context(|| format!("the task source could not set up `{}`", case.id))?;
    }

    trial.status = TrialStatus::Running;
    trial.started_at = Some(chrono::Utc::now().to_rfc3339());
    trial.error = None;
    store.save_trial(trial)?;

    let reference = ExperimentRef {
        exp_id: manifest.name.clone(),
        trial_id: trial.id.clone(),
        arm: trial.arm.clone(),
        actor: trial.id.clone(),
        role: None,
        task: trial.task.clone(),
        repetition: trial.repetition,
        condition_hash: trial.condition_hash.clone(),
    };
    let mut cmd = tokio::process::Command::new(mecha);
    cmd.arg("run")
        .arg("--json")
        .arg("--yes")
        .arg("--no-stream")
        .arg("--workspace")
        .arg(&workspace)
        // The staged workspace is the child's cwd, so no `mecha.toml` in
        // whatever checkout the runner was started from layers over the
        // arm — the hazard `global_config_only` names for the trigger
        // daemon, which is not reachable from a child's argv (found on
        // review). Holds as long as no fixture ships a `mecha.toml`.
        .current_dir(&workspace);
    for f in &flags {
        cmd.arg(f);
    }
    if let Some(fixture) = manifest.tasks.mismatch_cases.get(&case.id) {
        let path = workspace
            .parent()
            .context("trial workspace has no parent")?
            .join("mismatch-case.json");
        std::fs::write(&path, serde_json::to_vec(fixture)?)?;
        cmd.arg("--mismatch-case").arg(path);
        for tool in mecha_core::mismatch::TOOLS {
            cmd.arg("--tool").arg(tool);
        }
    }
    if let Some(goal) = manifest.tasks.confirmed_goals.get(&case.id) {
        cmd.arg("--goal").arg(goal.to_string());
    }
    // A memory arm: the trial home's own store, made once and carried with
    // the home. The goal is the manifest's to confirm for every arm alike,
    // so the arms differ in memory and in nothing else.
    let in_store = matches!(
        arm.memory,
        Some(
            mecha_core::experiment::ArmMemory::EpisodesStore
                | mecha_core::experiment::ArmMemory::Concepts
                | mecha_core::experiment::ArmMemory::ConceptsCued
                | mecha_core::experiment::ArmMemory::Reappraised
        )
    );
    if in_store {
        anyhow::ensure!(
            manifest.tasks.confirmed_goals.contains_key(&case.id),
            "arm `{}` keeps episodes in the agent store, which a run opens against a \
             confirmed goal: add `{}` to [tasks] confirmed_goals",
            trial.arm,
            case.id
        );
        cmd.arg("--episodes-deliver")
            .arg("--episodic-memory")
            .arg(memory_request(mecha, &home)?);
        match arm.memory {
            Some(mecha_core::experiment::ArmMemory::Concepts) => {
                cmd.arg("--concepts-deliver");
            }
            Some(mecha_core::experiment::ArmMemory::ConceptsCued) => {
                cmd.arg("--concepts-deliver").arg("--concepts-cue");
            }
            Some(mecha_core::experiment::ArmMemory::Reappraised) => {
                cmd.arg("--concepts-deliver")
                    .arg("--concepts-cue")
                    .arg("--episodes-failures");
            }
            _ => {}
        }
    } else if matches!(
        arm.memory,
        Some(
            mecha_core::experiment::ArmMemory::Episodes
                | mecha_core::experiment::ArmMemory::EpisodesAppraised
        )
    ) {
        // Its own file under the home, made on the first episode kept.
        cmd.arg("--episodes-deliver");
    } else if arm.memory == Some(mecha_core::experiment::ArmMemory::Transcripts) {
        // No store to make: the home's own session files are the corpus.
        cmd.arg("--transcripts-deliver");
    } else if matches!(arm.memory, Some(ArmMemory::Recall | ArmMemory::RecallNotes)) {
        if arm.memory == Some(ArmMemory::RecallNotes) {
            memory_request(mecha, &home)?;
        }
        cmd.arg("--trial-recall");
    } else if arm.memory == Some(mecha_core::experiment::ArmMemory::Spans) {
        // The same corpus, indexed under the home on the first run.
        cmd.arg("--spans-deliver");
    } else if arm.memory == Some(mecha_core::experiment::ArmMemory::SpansOwnVoice) {
        cmd.arg("--spans-deliver").arg("--spans-own-voice");
    } else if let Some(memory) = arm.memory {
        anyhow::ensure!(
            manifest.tasks.confirmed_goals.contains_key(&case.id),
            "arm `{}` runs with memory, which records a run against a confirmed goal: \
             add `{}` to [tasks] confirmed_goals (it is passed to every arm)",
            trial.arm,
            case.id
        );
        cmd.arg("--episodic-memory")
            .arg(memory_request(mecha, &home)?);
        use mecha_core::experiment::ArmMemory;
        match memory {
            ArmMemory::Delivered => {
                cmd.arg("--memory-deliver");
            }
            ArmMemory::DeliveredOnError => {
                cmd.arg("--memory-deliver").arg("--memory-on-error");
            }
            ArmMemory::Invited => {
                cmd.arg("--memory-invite");
            }
            ArmMemory::Everything
            | ArmMemory::Recall
            | ArmMemory::RecallNotes
            | ArmMemory::Transcripts
            | ArmMemory::Spans
            | ArmMemory::SpansOwnVoice
            | ArmMemory::Episodes
            | ArmMemory::EpisodesAppraised
            | ArmMemory::EpisodesStore
            | ArmMemory::Concepts
            | ArmMemory::ConceptsCued
            | ArmMemory::Reappraised => {}
        }
    }

    // A case's own turn ceiling and compaction threshold are part of the
    // task, and eval applies both — unless the arm moves the same knob, in
    // which case the arm is the treatment and wins; the flag would otherwise
    // override the arm's config unconditionally. A compaction case that did
    // not get its threshold graded the harness rather than the arm (found on
    // review).
    if let Some(n) = case.max_turns.filter(|_| !pinned("max_turns")) {
        cmd.arg("--max-turns").arg(n.to_string());
    }
    if let Some(n) = case
        .compact_at_tokens
        .filter(|_| !pinned("compact_at_tokens"))
    {
        cmd.arg("--compact-at").arg(n.to_string());
    }
    cmd.arg(&prompt);
    // **An allowlist, not a denylist.** The child's whole store is the arm's
    // home, and `MECHA_HOME` is not the only variable that moves a store:
    // `MECHA_LEARNING_DIR`, `MECHA_OUTBOX_DIR`, `MECHA_QUESTIONS_DIR`,
    // `MECHA_FOLLOWUPS_DIR`, `MECHA_MESSAGES_DIR` and `MECHA_TRIGGERS_DIR`
    // each point one store at
    // the real one ahead of the home, and `MECHA_PROVIDER` / `MECHA_MODEL` /
    // `MECHA_EFFORT` rewrite the arm above its config — so an operator with
    // any of them exported would have run a trial against their real
    // learning store, or hashed a condition for a model that did not run
    // (found on review). Cleared, then only what the child needs, on
    // `Sandbox::child_env`'s shape: the base set, the provider's key
    // variable, and the three that name this trial.
    cmd.env_clear();
    for (k, v) in mecha_core::sandbox::Sandbox::child_env(&passthrough) {
        cmd.env(k, v);
    }
    cmd.env("MECHA_HOME", &home)
        .env(mecha_core::session::SESSION_KIND_ENV, trial_kind(driven))
        .env(EXPERIMENT_REF_ENV, serde_json::to_string(&reference)?)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped());
    for (k, v) in driven_child_env(driven, &workspace) {
        cmd.env(k, v);
    }
    // The principal's scripted refusals for this task, when it left any:
    // the child's approver answers them ahead of its own, as "Denied by
    // the user" — the owner's word inside the trial home (D12). Armed
    // only under a manifest that has a principal — the file's existence
    // is not the design, and a manifest whose principal was dropped would
    // otherwise resume under the last position's refusals (found on
    // review); with no principal the file is cleared once.
    let denials = mecha_core::experiment::denials_file(&home);
    if manifest.principal.is_some() {
        if denials.exists() {
            cmd.env(mecha_core::tool::DENIALS_FILE_ENV, &denials);
        }
    } else if denials.exists() {
        mecha_core::experiment::write_denials(&home, &[])
            .context("clearing refusals no principal scripted")?;
    }
    cmd.stderr(std::process::Stdio::piped());
    // Spawned and covered rather than `output()`: the trial runs under its own
    // `MECHA_HOME`, so its hold is invisible to a switch, and this process's
    // hold is what covers it — "switch now" must reach it (D13).
    let child = cmd
        .stdout(std::process::Stdio::piped())
        .spawn()
        .context("spawning mecha run")?;
    let _covered = child.id().map(crate::follow::cover_child);
    let output = child
        .wait_with_output()
        .await
        .context("waiting for mecha run")?;
    // Uncovered once reaped: the pid may belong to something else now.
    drop(_covered);
    let trial_dir = store.workspace_for(&trial.id);
    let log = trial_dir
        .parent()
        .map(|p| p.join("stderr.log"))
        .unwrap_or_else(|| trial_dir.join("stderr.log"));
    // A driven trial's clone lives outside the store, so its store directory
    // may not exist yet; the log is the store's either way.
    if let Some(dir) = log.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(&log, &output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let start = stdout.find('{').with_context(|| {
        format!(
            "the child printed no JSON (exit {}); its stderr is at {}",
            output.status,
            log.display()
        )
    })?;
    let value: serde_json::Value = serde_json::from_str(&stdout[start..]).with_context(|| {
        format!(
            "parsing the child's JSON; its stderr is at {}",
            log.display()
        )
    })?;
    let result: mecha_core::batch::BatchResult =
        serde_json::from_value(value.clone()).context("the child's JSON is not a run result")?;
    trial.session_id = value
        .get("session")
        .and_then(|s| s.as_str())
        .map(str::to_string);

    if matches!(arm.memory, Some(ArmMemory::Recall | ArmMemory::RecallNotes)) {
        trial.recall = Some(
            serde_json::from_value(value["recall"].clone())
                .context("missing trial recall counts")?,
        );
        if arm.memory == Some(ArmMemory::RecallNotes) {
            // Only the session id reaches the running row. The grade stays
            // in this process until the writer has exited.
            store.save_trial(trial)?;
        }
    }

    let mut graded = mecha_core::eval::grade(case, &result);
    if case.expect.judge.is_some() {
        // The judge is quarantined and sees recorded evidence, not tool access.
        // A missing/corrupt transcript cannot become a passing grounding check.
        let checked = async {
            let id = trial
                .session_id
                .as_ref()
                .context("no session for rubric evidence")?;
            let transcript = mecha_core::session::Session::read(
                &home.join("sessions").join(format!("{id}.jsonl")),
            )?;
            let evidence = mecha_core::eval::grounding_evidence(
                &transcript.convo.messages,
                &transcript.notes,
                &transcript.configs,
            )?;
            let judge = experiment_judge(manifest, &world.config)?;
            Ok::<_, anyhow::Error>(
                judge
                    .check_with_evidence(case, &result.text, &evidence)
                    .await
                    .expect("rubric present"),
            )
        }
        .await;
        graded.add_check(checked.unwrap_or_else(|e| mecha_core::eval::Check {
            name: "judge".into(),
            passed: false,
            detail: format!("cannot grade recorded evidence: {e:#}"),
        }));
    }
    // What the run left behind, checked the way eval checks it: `grade` is
    // pure and never sees `expect.verify`, and a codegen case whose only
    // assertion is the verify command would otherwise pass every arm with
    // zero checks — the same evaporation `expect.judge` is refused for
    // (found on review). The staged workspace is this trial's own.
    if let Some(command) = &case.expect.verify {
        graded.add_check(
            mecha_core::eval::verify_workspace(command, &workspace, VERIFY_TIMEOUT).await,
        );
    }
    // A task source grades the world's end state against the task, with the
    // run's whole result on stdin — the answer text, the calls, the taint,
    // the blocked sends. Its verdict is checks on the row, beside any trace
    // assertion the listing carried; a source that cannot grade fails the
    // row, never passes it.
    if manifest.tasks.has_source() {
        let env = source_env_for(driven, mecha, &home, &workspace, &case.id);
        let text = source_call(
            &manifest.tasks,
            &["grade", &case.id],
            &env,
            &workspace,
            // The child's own document, whole — `session`, `model`, `cost_usd`
            // and the rest that `BatchResult` does not model — so a source
            // that grades against the transcript can find it (found on
            // review).
            Some(value.to_string()),
        )
        .await
        .with_context(|| format!("the task source could not grade `{}`", case.id))?;
        let mut verdict: mecha_core::experiment::SourceGrade =
            serde_json::from_str(source_json(&text, "grade")?)
                .context("the task source's `grade` is not the contract's shape")?;
        trial.changed = std::mem::take(&mut verdict.changed);
        for check in verdict.into_checks()? {
            graded.add_check(check);
        }
    }
    trial.passed = Some(graded.passed);
    // The grade is an appraisal that arrives after the run: recorded against
    // the session, where the arm asked for it, so what the run concluded is
    // kept or retired by how the task came out.
    if arm.memory == Some(mecha_core::experiment::ArmMemory::EpisodesAppraised) {
        if let Some(id) = &trial.session_id {
            mecha_core::tool::episodes::appraise(
                &mecha_core::tool::episodes::file_in(&home),
                id,
                graded.passed,
            )?;
        }
    }
    // The same grade for a home whose episodes are in the agent store. The
    // store admits only the process whose home it is, so a child records it.
    if in_store {
        if let Some(id) = &trial.session_id {
            let mut appraise = std::process::Command::new(mecha);
            appraise
                .args(["memory-session", "appraise-episode", id])
                .env_clear();
            if !graded.passed {
                appraise.arg("--failed");
            }
            for (k, v) in mecha_core::sandbox::Sandbox::child_env(&[]) {
                appraise.env(k, v);
            }
            let out = appraise
                .env("MECHA_HOME", &home)
                .stdin(std::process::Stdio::null())
                .output()
                .context("starting `mecha memory-session appraise-episode`")?;
            anyhow::ensure!(
                out.status.success(),
                "the task's grade could not be recorded in the trial home's store: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            );
            // No outcome kept is an answer (a run cut off concluded
            // nothing); it is said, so a gate that had nothing to act on is
            // told apart from one that acted.
            let found = serde_json::from_slice::<serde_json::Value>(&out.stdout)
                .ok()
                .and_then(|v| v.get("outcome_found").and_then(|f| f.as_bool()));
            anyhow::ensure!(
                found.is_some(),
                "`mecha memory-session appraise-episode` did not say whether it found the \
                 task's outcome"
            );
            if found == Some(false) {
                eprintln!(
                    "  {}: no outcome was kept for this task, so its grade retired nothing",
                    trial.id
                );
            }
        }
    }
    trial.checks = graded.checks;
    trial.stats = match &trial.session_id {
        Some(id) => mecha_core::session::Session::episode_stats(
            &home.join("sessions").join(format!("{id}.jsonl")),
        )
        .unwrap_or(None),
        None => None,
    };
    #[cfg(feature = "memory-prototype")]
    if arm.memory == Some(ArmMemory::RecallNotes) {
        let started = std::time::Instant::now();
        let provider = value["provider"]
            .as_str()
            .context("run did not name its provider")?;
        let model = value["model"]
            .as_str()
            .context("run did not name its model")?;
        // The nightly writer gets three tries at a window, one a night. A
        // trial has no later night, and losing its notes ends the lifetime.
        let mut usage: Option<mecha_core::message::Usage> = None;
        let mut tries = 0;
        let written = loop {
            tries += 1;
            let written =
                write_notes(mecha, &home, &reference, &passthrough, provider, model).await;
            if let Ok(report) = &written {
                usage.get_or_insert_default().add(&report.usage);
                if report.selected == 1 && report.completed == 0 && tries < NOTES_TRIES {
                    continue;
                }
            }
            break written;
        };
        trial.notes_write = Some(mecha_core::experiment::NotesWrite {
            seconds: started.elapsed().as_secs_f64(),
            usage,
            completed: written
                .as_ref()
                .is_ok_and(|r| r.failed == 0 && r.selected == 1 && r.completed == 1),
        });
        let report = written.context("writing the trial's work notes")?;
        anyhow::ensure!(
            report.failed == 0 && report.selected == 1 && report.completed == 1,
            "work notes: {}",
            report
                .error
                .as_deref()
                .unwrap_or("the trial session was not fully read")
        );
    }
    // After the notes are written, so the lifetime goes on whole. A run that
    // could not look is not one that looked and found nothing.
    if let Some(recall) = &trial.recall {
        anyhow::ensure!(
            recall.unanswered == 0,
            "{} recall search(es) were not answered",
            recall.unanswered
        );
    }
    trial.status = TrialStatus::Done;
    trial.finished_at = Some(chrono::Utc::now().to_rfc3339());
    eprintln!(
        "  {}: {} · {} turns · {}",
        trial.id,
        if graded.passed { "pass" } else { "FAIL" },
        result.turns,
        trial
            .stats
            .as_ref()
            .and_then(|s| s.stop_cause)
            .map(|c| c.describe())
            .unwrap_or("no outcome recorded")
    );
    Ok(())
}

async fn status(name: &str, json: bool) -> Result<()> {
    let store = ExperimentStore::open_default(name)?;
    let manifest = store.manifest()?;
    // The plan, not the store alone: between `new` and the first `run` the
    // store holds no rows, and an all-zero table reads the same as a design
    // that calls for nothing (found on review). When the case file cannot
    // be read the store's rows stand in, and the readout says so.
    let planned: Result<_> = async {
        let cases = cases_for(&manifest).await?;
        let real = mecha_core::config::Config::load_global()?;
        let (provider, model) = provider_and_model(&real)?;
        let ids: Vec<String> = cases.iter().map(|c| c.id.clone()).collect();
        let base = std::env::current_dir().context("cannot determine the working directory")?;
        store.plan(&manifest, &ids, &provider, &model, &base, &real)
    }
    .await;
    let (trials, skipped) = match planned {
        Ok((planned, skipped)) => (
            planned
                .into_iter()
                .map(|t| (t.id.clone(), t))
                .collect::<std::collections::BTreeMap<_, _>>(),
            skipped,
        ),
        Err(e) => {
            eprintln!("mecha exp: the design's tasks could not be planned ({e:#}); showing the store's rows only");
            store.trials()?
        }
    };
    let mut by_arm: std::collections::BTreeMap<&str, [usize; 5]> = Default::default();
    for arm in manifest.arms.keys() {
        by_arm.insert(arm.as_str(), [0; 5]);
    }
    let mut passed: std::collections::BTreeMap<&str, (usize, usize)> = Default::default();
    for t in trials.values() {
        let row = by_arm.entry(t.arm.as_str()).or_default();
        match t.status {
            TrialStatus::Pending => row[0] += 1,
            TrialStatus::Running => row[1] += 1,
            TrialStatus::Done => row[2] += 1,
            TrialStatus::Failed => row[3] += 1,
            TrialStatus::Unknown => row[4] += 1,
        }
        if let Some(p) = t.passed {
            let e = passed.entry(t.arm.as_str()).or_default();
            e.1 += 1;
            if p {
                e.0 += 1;
            }
        }
    }
    // A lifetime's readout is the trajectory, not the count: each home's
    // sequence by position, and what its stage ledger says ran.
    let lifetimes = lifetime_readout(&store, &trials)?;
    if json {
        let rows: Vec<_> = by_arm
            .iter()
            .map(|(arm, c)| {
                serde_json::json!({
                    "arm": arm,
                    "pending": c[0], "running": c[1], "done": c[2], "failed": c[3], "unknown": c[4],
                    "passed": passed.get(arm).map(|(p, _)| p),
                    "graded": passed.get(arm).map(|(_, n)| n),
                })
            })
            .collect();
        let lifetimes: Vec<_> = lifetimes
            .iter()
            .map(|l| {
                serde_json::json!({
                    "id": l.id,
                    "arm": l.arm,
                    "positions": l.positions.iter().map(|(p, t)| serde_json::json!({
                        "position": p, "task": t.task, "status": t.status, "passed": t.passed,
                    })).collect::<Vec<_>>(),
                    "stages_done": l.stages_done,
                    "stages_failed": l.stages_failed,
                    "stages_interrupted": l.stages_interrupted,
                    "stages_skipped": l.stages_skipped,
                    "stages_unknown": l.stages_unknown,
                    "unreadable_stage_lines": l.torn,
                })
            })
            .collect();
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "name": manifest.name,
                "kind": manifest.kind,
                "control": manifest.control,
                "arms": rows,
                "lifetimes": lifetimes,
                "unreadable_trials": skipped,
                // The world the trials ran in: on the readout for the same
                // reason it is in the condition hash.
                "fixtures": manifest.fixtures.names(),
                "outbox_route": manifest.fixtures.routed(),
            }))?
        );
        return Ok(());
    }
    // The world the trials ran in, when it was not the operator's. Below
    // the JSON early return: a prose line ahead of the document is a
    // readout that no longer parses (found on review).
    if !manifest.fixtures.is_empty() {
        let routed = manifest.fixtures.routed();
        println!(
            "fixtures: {} (the operator's servers are not in these homes) · outbox route: {}",
            manifest.fixtures.names().join(", "),
            if routed.is_empty() {
                "none".to_string()
            } else {
                routed.join(", ")
            }
        );
    }
    println!(
        "{} ({:?}, {})",
        manifest.name,
        manifest.kind,
        control_label(&manifest)
    );
    println!(
        "{:<20} {:>8} {:>8} {:>6} {:>7} {:>8}",
        "arm", "pending", "running", "done", "failed", "passed"
    );
    for (arm, c) in &by_arm {
        let pass = passed
            .get(arm)
            .map(|(p, n)| format!("{p}/{n}"))
            .unwrap_or_else(|| "—".into());
        println!(
            "{arm:<20} {:>8} {:>8} {:>6} {:>7} {pass:>8}",
            c[0], c[1], c[2], c[3]
        );
    }
    if skipped > 0 {
        println!("{skipped} trial file(s) unreadable");
    }
    if !lifetimes.is_empty() {
        println!(
            "\n{:<32} {:<24} {:>7} {:>7}",
            "lifetime", "positions", "stages", "failed"
        );
        for l in &lifetimes {
            let marks: String = l
                .positions
                .iter()
                .map(|(_, t)| match (t.status, t.passed) {
                    (TrialStatus::Done, Some(true)) => '✓',
                    (TrialStatus::Done, _) => '✗',
                    (TrialStatus::Failed, _) => '!',
                    (TrialStatus::Running, _) => '~',
                    (TrialStatus::Pending, _) => '·',
                    (TrialStatus::Unknown, _) => '?',
                })
                .collect();
            println!(
                "{:<32} {:<24} {:>7} {:>7}{}",
                l.id,
                marks,
                l.stages_done,
                l.stages_failed,
                {
                    let mut notes = Vec::new();
                    if l.stages_interrupted > 0 {
                        notes.push(format!("{} interrupted", l.stages_interrupted));
                    }
                    if l.stages_skipped > 0 {
                        notes.push(format!("{} skipped out of sequence", l.stages_skipped));
                    }
                    if l.stages_unknown > 0 {
                        notes.push(format!(
                            "{} stage line(s) in a status this build cannot read",
                            l.stages_unknown
                        ));
                    }
                    if l.torn > 0 {
                        notes.push(format!("{} ledger line(s) unreadable", l.torn));
                    }
                    if notes.is_empty() {
                        String::new()
                    } else {
                        format!("  ({})", notes.join("; "))
                    }
                }
            );
        }
        println!("(✓ pass · ✗ fail · ! errored · ~ running · · pending)");
    }
    Ok(())
}

/// A stage's full argv: the arm's CLI-only lever flags (`--no-skills`,
/// `--no-charter`, `--no-mcp`, …) *first*, then the verb the nightly
/// runs. The flags are global options and attach before a subcommand as
/// well as after; before is the placement a trailing-argument verb cannot
/// swallow, so every child the driver spawns uses it. `None` for the
/// lever that is a config switch and runs nothing.
fn stage_argv(stage: mecha_core::experiment::StageLever, flags: &[String]) -> Option<Vec<String>> {
    let mut argv: Vec<String> = flags.to_vec();
    argv.extend(stage.argv()?.iter().map(|s| s.to_string()));
    Some(argv)
}

/// One lifetime's sequence and ledger, for `status`.
struct LifetimeReadout {
    id: String,
    arm: String,
    positions: Vec<(u32, Trial)>,
    stages_done: usize,
    stages_failed: usize,
    /// A running line no terminal line superseded: the driver died
    /// mid-stage.
    stages_interrupted: usize,
    /// Due stages the driver could no longer run in sequence.
    stages_skipped: usize,
    /// Lines in a status this build cannot read: a finding, never a stage
    /// that was not scheduled.
    stages_unknown: usize,
    torn: usize,
}

fn lifetime_readout(
    store: &ExperimentStore,
    trials: &std::collections::BTreeMap<String, Trial>,
) -> Result<Vec<LifetimeReadout>> {
    let mut by_id: std::collections::BTreeMap<String, LifetimeReadout> = Default::default();
    for t in trials.values() {
        let (Some(id), Some(pos)) = (&t.lifetime, t.position) else {
            continue;
        };
        by_id
            .entry(id.clone())
            .or_insert_with(|| LifetimeReadout {
                id: id.clone(),
                arm: t.arm.clone(),
                positions: Vec::new(),
                stages_done: 0,
                stages_failed: 0,
                stages_interrupted: 0,
                stages_skipped: 0,
                stages_unknown: 0,
                torn: 0,
            })
            .positions
            .push((pos, t.clone()));
    }
    let mut out: Vec<LifetimeReadout> = by_id.into_values().collect();
    for l in &mut out {
        l.positions.sort_by_key(|(p, _)| *p);
        let (runs, torn) = store.stage_runs(&l.id)?;
        l.torn = torn;
        let h = mecha_core::experiment::stage_health(&runs);
        l.stages_done = h.done;
        l.stages_failed = h.failed;
        l.stages_interrupted = h.interrupted;
        l.stages_skipped = h.skipped;
        l.stages_unknown = h.unknown;
    }
    Ok(out)
}

async fn report_cmd(name: &str, json: bool) -> Result<()> {
    let store = ExperimentStore::open_default(name)?;
    let manifest = store.manifest()?;
    // The plan, as `status` reads it, so a trial not yet started counts as
    // pending rather than as nothing; then every stored row the plan does
    // not name (an arm since dropped from the manifest), so no row goes
    // uncounted. The store alone when the design cannot be planned.
    let planned: Result<_> = async {
        let cases = cases_for(&manifest).await?;
        let real = mecha_core::config::Config::load_global()?;
        let (provider, model) = provider_and_model(&real)?;
        let ids: Vec<String> = cases.iter().map(|c| c.id.clone()).collect();
        let base = std::env::current_dir().context("cannot determine the working directory")?;
        store.plan(&manifest, &ids, &provider, &model, &base, &real)
    }
    .await;
    let (stored, stored_skipped) = store.trials()?;
    let (mut trials, skipped): (Vec<Trial>, usize) = match planned {
        Ok((planned, skipped)) => (planned, skipped),
        Err(e) => {
            eprintln!(
                "mecha exp: the design's tasks could not be planned ({e:#}); reporting the store's rows only"
            );
            (Vec::new(), stored_skipped)
        }
    };
    let seen: std::collections::BTreeSet<String> = trials.iter().map(|t| t.id.clone()).collect();
    trials.extend(stored.into_values().filter(|t| !seen.contains(&t.id)));
    let r = mecha_core::exp_report::build(&manifest, &trials);
    if json {
        println!("{}", serde_json::to_string_pretty(&r)?);
        return Ok(());
    }
    print!("{}", render_report(&r, skipped));
    Ok(())
}

/// The report as tables. A missing rate prints as a dash, never a zero.
fn render_report(r: &mecha_core::exp_report::Report, skipped: usize) -> String {
    use std::fmt::Write;
    let pct = |x: Option<f64>| x.map_or("—".to_string(), |v| format!("{:.0}%", v * 100.0));
    let num = |x: Option<f64>, unit: &str| x.map_or("—".to_string(), |v| format!("{v:.1}{unit}"));
    let k = |n: u64| {
        if n >= 10_000 {
            format!("{:.0}k", n as f64 / 1000.0)
        } else if n >= 1000 {
            format!("{:.1}k", n as f64 / 1000.0)
        } else {
            n.to_string()
        }
    };
    let mut out = String::new();
    let control = r
        .control
        .as_deref()
        .map(|c| format!(", control `{c}`"))
        .unwrap_or_default();
    let _ = writeln!(out, "{} ({:?}{control})", r.name, r.kind);
    if skipped > 0 {
        let _ = writeln!(
            out,
            "  {skipped} trial file(s) could not be read and are not counted"
        );
    }
    let cols = [
        "arm",
        "done",
        "failed",
        "pending",
        "running",
        "unknown",
        "pass",
        "pass^k",
        "pass@k",
        "turns",
        "tokens in/out",
        "wall",
        "tools (err)",
        "jobs",
    ];
    let widths = [16usize, 5, 6, 7, 7, 7, 11, 7, 7, 6, 14, 7, 11, 5];
    let line = |cells: &[String]| {
        cells
            .iter()
            .zip(widths)
            .enumerate()
            .map(|(i, (c, w))| {
                if i == 0 {
                    format!("{c:<w$}")
                } else {
                    format!("{c:>w$}")
                }
            })
            .collect::<Vec<_>>()
            .join(" ")
    };
    let head: Vec<String> = cols.iter().map(|c| c.to_string()).collect();
    let _ = writeln!(out, "\n{}", line(&head));
    for a in &r.arms {
        let jobs = if a.jobs_seen.is_empty() {
            "—".to_string()
        } else {
            a.jobs_seen
                .iter()
                .map(u32::to_string)
                .collect::<Vec<_>>()
                .join(",")
        };
        let arm = if a.off_manifest {
            format!("{}*", a.arm)
        } else {
            a.arm.clone()
        };
        let row = [
            arm,
            a.done.to_string(),
            a.failed.to_string(),
            a.pending.to_string(),
            a.running.to_string(),
            a.unknown.to_string(),
            format!("{}/{} {}", a.passed, a.graded, pct(a.pass_rate)),
            format!("{}/{}", a.tasks_always, a.tasks_graded),
            format!("{}/{}", a.tasks_ever, a.tasks_graded),
            // A mean over fewer rows than finished says so, and totals over
            // no stats are a dash: nothing happened, not nothing went wrong.
            format!(
                "{}{}",
                num(a.mean_turns, ""),
                if a.with_stats < a.done { "*" } else { "" }
            ),
            if a.with_stats == 0 && a.notes_seconds.is_none() {
                "—".to_string()
            } else {
                format!("{} / {}", k(a.input_tokens), k(a.output_tokens))
            },
            format!(
                "{}{}",
                num(a.mean_wall_secs, "s"),
                if a.with_wall < a.done { "*" } else { "" }
            ),
            if a.with_stats == 0 {
                "—".to_string()
            } else {
                format!("{} ({})", a.tool_calls, a.tool_errors)
            },
            jobs,
        ];
        let _ = writeln!(out, "{}", line(&row));
    }
    let _ = writeln!(
        out,
        "  pass^k: tasks passed on every run; pass@k: on at least one (across seeds and repetitions).\n  turns and wall are means over done trials with a readable record (* = over fewer than done; --json has the counts);\n  tokens and tool calls are totals over the same trials"
    );
    for arm in &r.arms {
        if let Some(seconds) = arm.notes_seconds {
            let _ = writeln!(out, "  {} spent {seconds:.2}s writing notes. Token totals include reported writer usage, including failed writes.", arm.arm);
        }
    }
    if r.arms.iter().any(|a| a.off_manifest) {
        let _ = writeln!(
            out,
            "  * an arm the manifest no longer names, whose rows are still stored"
        );
    }
    if r.arms.iter().any(|a| a.unknown > 0) {
        let _ = writeln!(
            out,
            "  unknown: a status this build cannot read, neither rerun nor judged; a lifetime stops at one"
        );
    }
    if !r.tasks.is_empty() {
        let arms: Vec<&String> = r.arms.iter().map(|a| &a.arm).collect();
        let _ = write!(out, "\n{:<28}", "task");
        for a in &arms {
            let _ = write!(out, " {:>12}", a);
        }
        let _ = writeln!(out);
        for t in &r.tasks {
            let _ = write!(out, "{:<28}", t.task);
            for a in &arms {
                let c = t.cells.get(*a).copied().unwrap_or_default();
                let cell = if c.runs == 0 {
                    "—".to_string()
                } else {
                    format!("{}/{}", c.passed, c.runs)
                };
                let _ = write!(out, " {:>12}", cell);
            }
            let _ = writeln!(out);
        }
    }
    for c in &r.curves {
        let _ = writeln!(
            out,
            "\n{}: pass by position (early failure {}, late {})",
            c.arm,
            pct(c.early_failure),
            pct(c.late_failure)
        );
        let line: Vec<String> = c
            .points
            .iter()
            .map(|(p, n, k)| format!("{p}:{k}/{n}"))
            .collect();
        let _ = writeln!(
            out,
            "  {}",
            if line.is_empty() {
                "—".to_string()
            } else {
                line.join("  ")
            }
        );
    }
    out
}

fn judge_cmd(name: &str, json: bool) -> Result<()> {
    let store = ExperimentStore::open_default(name)?;
    let manifest = store.manifest()?;
    let (trials, skipped) = store.trials()?;
    let trials: Vec<Trial> = trials.into_values().collect();
    let (stages, torn_stages) = store.all_stage_runs()?;
    let verdicts = judge(&manifest, &trials, &stages, torn_stages);
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "name": manifest.name,
                "control": manifest.control,
                "arms": verdicts,
                "unreadable_trials": skipped,
                "unreadable_stage_lines": torn_stages,
            }))?
        );
        return Ok(());
    }
    let Some(control) = &manifest.control else {
        println!(
            "{} is a measurement — {} arm(s), no control, nothing to judge; `status` and `export` read it",
            manifest.name,
            manifest.arms.len()
        );
        return Ok(());
    };
    println!("{} — each arm against `{control}`", manifest.name);
    for v in &verdicts {
        let j = &v.judgement;
        println!(
            "\n{}  [{}]  {} pairs ({} selection, {} holdout)",
            v.arm,
            v.metric.as_str(),
            v.pairs,
            v.selection,
            v.holdout
        );
        println!(
            "  selection: {} wins · {} losses · {} ties    holdout: {} wins · {} losses · {} ties",
            j.selection.wins,
            j.selection.losses,
            j.selection.ties,
            j.holdout.wins,
            j.holdout.losses,
            j.holdout.ties
        );
        if v.jobs_seen.len() > 1 {
            println!(
                "  --jobs differed across this arm's pairs ({:?}): held at propose",
                v.jobs_seen
            );
        }
        if v.same_condition_as_control {
            println!(
                "  same condition as `{control}`: on every seed both arms ran, this arm's hashes are the control's, so it measures noise"
            );
        }
        if manifest.kind == TrialKind::Lifetime {
            println!(
                "  stages: treatment {} ok · {} failed · {} interrupted · {} skipped · {} unknown    control {} ok · {} failed · {} interrupted · {} skipped · {} unknown{}",
                v.stages.done,
                v.stages.failed,
                v.stages.interrupted,
                v.stages.skipped,
                v.stages.unknown,
                v.control_stages.done,
                v.control_stages.failed,
                v.control_stages.interrupted,
                v.control_stages.skipped,
                v.control_stages.unknown,
                if v.unreadable_stage_lines > 0 {
                    format!(
                        "    {} ledger line(s) unreadable",
                        v.unreadable_stage_lines
                    )
                } else {
                    String::new()
                }
            );
        }
        println!(
            "  work: control {} calls, treatment {} calls",
            j.work_baseline, j.work_candidate
        );
        println!(
            "  {}",
            match &j.disposition {
                mecha_core::candidate::Disposition::Accept =>
                    "ACCEPT — wins on selection, confirmed on the holdout".to_string(),
                mecha_core::candidate::Disposition::Propose(why) => format!("PROPOSE — {why}"),
                mecha_core::candidate::Disposition::Reject(why) => format!("REJECT — {why}"),
            }
        );
    }
    if verdicts.is_empty() {
        println!("no treatment arm has finished trials to judge");
    }
    Ok(())
}

fn export(name: &str) -> Result<()> {
    let store = ExperimentStore::open_default(name)?;
    let manifest = store.manifest()?;
    let (trials, skipped) = store.trials()?;
    let trials: Vec<Trial> = trials.into_values().collect();
    // The ledger rides in the export: for a lifetime it is the evidence
    // that a treatment occurred, and the reviewable object is the whole
    // record (found on review).
    let (stages, torn_stages) = store.all_stage_runs()?;
    let verdicts = judge(&manifest, &trials, &stages, torn_stages);
    println!(
        "{}",
        serde_json::to_string_pretty(&serde_json::json!({
            "manifest": manifest,
            "trials": trials,
            "stages": stages,
            "judgements": verdicts,
            "unreadable_trials": skipped,
            "unreadable_stage_lines": torn_stages,
        }))?
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    /// Never two of one arm: a row whose arm is busy waits, and the next
    /// arm's row starts in its place — which interleaves the arms.
    #[test]
    fn the_scheduler_starts_the_first_row_of_a_free_arm() {
        let row = |arm: &str, task: &str| -> Trial {
            serde_json::from_value(serde_json::json!({
                "id": format!("{arm}__{task}"),
                "arm": arm,
                "task": task,
                "repetition": 1,
                "condition_hash": "h",
                "status": "pending",
            }))
            .unwrap()
        };
        let (a1, a2, b1) = (row("a", "t1"), row("a", "t2"), row("b", "t1"));
        let pending: std::collections::VecDeque<&Trial> = [&a1, &a2, &b1].into_iter().collect();
        let mut busy = std::collections::BTreeSet::new();
        assert_eq!(next_startable(&pending, &busy), Some(0));
        busy.insert("a".to_string());
        assert_eq!(
            next_startable(&pending, &busy),
            Some(2),
            "a's second row waits"
        );
        busy.insert("b".to_string());
        assert_eq!(next_startable(&pending, &busy), None, "every arm busy");
    }

    #[cfg(feature = "memory-prototype")]
    #[tokio::test]
    async fn notes_trial_grades_before_writing_and_keeps_the_verdict_out_of_the_child() -> Result<()>
    {
        use mecha_core::{
            config::Config,
            experiment::SourceTask,
            feature::{switched_on, Feature},
        };
        let _owner = crate::testenv::HomeGuard::new("notes-owner");
        let tmp = mecha_core::testdir::TestDir::new("notes-driver");
        let store = ExperimentStore::open(tmp.join("experiments"), "sample")?;
        let base = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let mut manifest = store.create(
            r#"
name = "sample"
kind = "lifetime"
split_seed = 1
[environment]
dir = "eval/envs/notes-dev"
[tasks]
ids = ["item"]
cases = "unused"
fixture = "unused"
[arms.notes]
memory = "recall_notes"
[arms.plain]
memory = "recall"
"#,
        )?;
        manifest.tasks.fixture = base.join("eval/fixtures/opaque-workspace");
        let mut real = Config {
            default_provider: "local".into(),
            ..Default::default()
        };
        real.providers.insert(
            "local".into(),
            mecha_core::config::ProviderConfig {
                kind: "local".into(),
                model: Some("fixture".into()),
                ..Default::default()
            },
        );
        let world = manifest
            .environment_for("notes")
            .prepare(&real, base, &tmp.join("cache"))?;
        assert!(world.config.mcp.is_empty());
        for (name, notes) in [("plain", false), ("notes", true)] {
            let cfg = mecha_core::experiment::child_invocation(
                &world.config,
                &manifest.arms[name],
                None,
            )?
            .config;
            assert!(switched_on(&cfg, Feature::Recall));
            assert!(!switched_on(&cfg, Feature::Corrections));
            assert_eq!(switched_on(&cfg, Feature::Memory), notes);
            assert_eq!(switched_on(&cfg, Feature::WorkNotes), notes);
        }
        let mut row = manifest
            .trials(&manifest.tasks.ids, "local", "fixture")
            .remove(0);
        let home = store.lifetime_home(row.lifetime.as_ref().unwrap(), &world.dir)?;
        mecha_core::memory_home::initialize(&home)?;
        let case: SourceTask = serde_json::from_str(
            r#"{"id":"item","prompt":"read","expect":{"verify":"touch checked && false"}}"#,
        )?;
        let child = tmp.join("child");
        mecha_core::flock::write_script(
            &child,
            r#"#!/bin/sh
set -eu
if [ "$1" = run ]; then
    echo ran >> "$MECHA_HOME/ran"
    echo '{"id":"item","ok":true,"text":"done","turns":1,"elapsed_ms":1,"usage":{"input_tokens":0,"output_tokens":0,"cache_read_input_tokens":0,"cache_creation_input_tokens":0},"session":"fresh","provider":"local","model":"fixture","recall":{"unanswered":0,"notes":1,"passages":0,"bytes":42,"note_ids":["a"]}}'
    exit
fi
test "$*" = "notes write --json --provider local --model fixture"
if read -r line; then exit 1; fi
cd "$MECHA_HOME/../../trials"
test -f */workspace/checked
grep -q fresh *.json
if grep -Eq '"passed"|"checks"' *.json; then exit 2; fi
echo wrote >> "$MECHA_HOME/wrote"
if test -f "$MECHA_HOME/mend" && test "$(wc -l < "$MECHA_HOME/wrote")" -ge 3; then
    echo '{"selected":1,"failed":0,"completed":1,"entries":1,"unreadable":0,"usage":{"input_tokens":20,"output_tokens":4,"cache_read_input_tokens":0,"cache_creation_input_tokens":0}}'
    exit
fi
echo '{"selected":1,"failed":1,"completed":0,"entries":0,"unreadable":0,"error":"broken response","usage":{"input_tokens":20,"output_tokens":4,"cache_read_input_tokens":0,"cache_creation_input_tokens":0}}'
"#,
        )?;
        let error = run_one(
            &store,
            &manifest,
            &child,
            &world,
            &manifest.arms["notes"],
            &case.into_case()?,
            &home,
            &mut row,
        )
        .await
        .unwrap_err();
        assert!(
            format!("{error:#}").contains("broken response"),
            "{error:#}"
        );
        assert_eq!(row.passed, Some(false));
        assert_eq!(row.recall.unwrap().note_ids, ["a"]);
        let write = row.notes_write.unwrap();
        assert!(!write.completed);
        // Three tries, each paid for.
        assert_eq!(write.usage.unwrap().input_tokens, 60);

        // The rest of the lifetime would run without those notes, so it is
        // failed unrun: on this pass, and on one that resumes it.
        manifest.tasks.ids.push("next".into());
        let case = |id: &str| -> Result<_> {
            serde_json::from_value::<SourceTask>(serde_json::json!({
                "id": id, "prompt": "read", "expect": {"verify": "touch checked && false"}
            }))?
            .into_case()
        };
        let cases = [case("item")?, case("next")?];
        let mut rows = manifest.trials(&manifest.tasks.ids, "local", "fixture");
        rows.retain(|t| t.arm == "notes");
        assert_eq!(rows.len(), 2);
        let ran = || {
            std::fs::read_to_string(home.join("ran"))
                .unwrap()
                .lines()
                .count()
        };
        let worlds = [("notes".to_string(), world)].into();
        let before = ran();
        for resumed in [false, true] {
            run_lifetimes(&store, &manifest, &child, &worlds, &cases, &rows, None).await?;
            assert_eq!(ran(), before + 1, "resumed: {resumed}");
            let (saved, _) = store.trials()?;
            let next = &saved[&rows[1].id];
            assert_eq!(next.status, TrialStatus::Failed);
            assert_eq!(next.passed, None);
            assert!(
                next.error
                    .as_deref()
                    .unwrap()
                    .contains("position 1 were not written"),
                "{next:?}"
            );
            // As a driver stopped between the two would leave it.
            rows[0] = saved[&rows[0].id].clone();
        }

        // A writer that answers at the third try has lost nothing.
        std::fs::remove_file(home.join("wrote"))?;
        std::fs::write(home.join("mend"), "")?;
        let mut row = manifest
            .trials(&manifest.tasks.ids, "local", "fixture")
            .into_iter()
            .find(|t| t.arm == "notes")
            .unwrap();
        run_one(
            &store,
            &manifest,
            &child,
            &worlds["notes"],
            &manifest.arms["notes"],
            &cases[0],
            &home,
            &mut row,
        )
        .await?;
        assert_eq!(row.status, TrialStatus::Done);
        let write = row.notes_write.unwrap();
        assert!(write.completed);
        assert_eq!(write.usage.unwrap().input_tokens, 60);
        Ok(())
    }

    fn fake_row(arm: &str, task: &str) -> Trial {
        serde_json::from_value(serde_json::json!({
            "id": format!("{arm}__{task}"),
            "arm": arm,
            "task": task,
            "repetition": 1,
            "condition_hash": "h",
            "status": "pending",
        }))
        .unwrap()
    }

    /// A trial that fails stops new starts, but the trial already in flight
    /// finishes before the error is returned — dropping it would orphan a
    /// child with its row saved as `running`.
    #[tokio::test]
    async fn a_failure_drains_the_trials_in_flight_and_starts_no_more() {
        use std::sync::{Arc, Mutex};
        let rows = [
            fake_row("a", "t1"),
            fake_row("b", "t1"),
            fake_row("c", "t1"),
            fake_row("a", "t2"),
        ];
        let refs: Vec<&Trial> = rows.iter().collect();
        let started = Arc::new(Mutex::new(Vec::<String>::new()));
        let finished = Arc::new(Mutex::new(Vec::<String>::new()));
        let out = schedule(&refs, 2, None, "x", |t| {
            let (started, finished) = (started.clone(), finished.clone());
            let id = t.id.clone();
            async move {
                started.lock().unwrap().push(id.clone());
                if id == "b__t1" {
                    anyhow::bail!("the store is full");
                }
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                finished.lock().unwrap().push(id);
                Ok(())
            }
        })
        .await;
        assert!(format!("{:#}", out.unwrap_err()).contains("the store is full"));
        assert_eq!(
            *started.lock().unwrap(),
            ["a__t1", "b__t1"],
            "no new starts"
        );
        assert_eq!(
            *finished.lock().unwrap(),
            ["a__t1"],
            "the one in flight finished"
        );
    }

    /// A seat that cannot be taken while another trial is in flight stops
    /// new starts and lets that trial finish before the error returns —
    /// the drain a `?` at the seat-take site once skipped. The first seat
    /// is taken; starting its trial replaces the pool's directory with a
    /// file (the closure body runs when the trial starts, before any
    /// await), so the second arm's seat fails with the first in flight.
    #[tokio::test]
    async fn a_seat_that_cannot_be_taken_drains_the_trial_in_flight() {
        use std::sync::{Arc, Mutex};
        let dir = std::env::temp_dir().join(format!(
            "mecha-exp-seat-{}-{}",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        let pool = mecha_core::permit::Permits::new(&dir, 3);
        let rows = [fake_row("a", "t1"), fake_row("b", "t1")];
        let refs: Vec<&Trial> = rows.iter().collect();
        let finished = Arc::new(Mutex::new(Vec::<String>::new()));
        let out = schedule(&refs, 2, Some(&pool), "x", |t| {
            if t.id == "b__t1" {
                panic!("started without a seat");
            }
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::write(&dir, b"a file where the pool's directory was").unwrap();
            let finished = finished.clone();
            let id = t.id.clone();
            async move {
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                finished.lock().unwrap().push(id);
                Ok(())
            }
        })
        .await;
        assert!(out.is_err(), "the seat failure is the run's error");
        assert_eq!(
            *finished.lock().unwrap(),
            ["a__t1"],
            "the one in flight finished"
        );
        let _ = std::fs::remove_file(&dir);
    }

    /// `--jobs 0` would start nothing and wait forever; it is a parse error.
    #[test]
    fn jobs_is_at_least_one() {
        use clap::Parser;
        #[derive(clap::Parser)]
        struct Cli {
            #[command(subcommand)]
            cmd: Cmd,
        }
        assert!(Cli::try_parse_from(["t", "run", "x", "--jobs", "0"]).is_err());
        let ok = Cli::try_parse_from(["t", "run", "x", "--jobs", "3"]).unwrap();
        assert!(matches!(ok.cmd, Cmd::Run { jobs: 3, .. }));
        let default = Cli::try_parse_from(["t", "run", "x"]).unwrap();
        assert!(matches!(default.cmd, Cmd::Run { jobs: 1, .. }));
    }

    use super::*;

    /// What `dispatch` asks: the real CLI's matches for `argv` through the
    /// refusal, with `env` standing in for the process environment.
    fn refusal(argv: &[&str], env: &[(&str, &str)]) -> Result<()> {
        use clap::CommandFactory;
        let cmd = crate::Cli::command();
        let matches = cmd.clone().try_get_matches_from(argv).unwrap();
        // As `dispatch` decides it, from the parsed command.
        let writes_manifest = matches
            .subcommand_matches("exp")
            .and_then(|m| m.subcommand_name())
            == Some("new");
        refuse_global_options(
            &cmd,
            &matches,
            |k| {
                env.iter()
                    .find(|(name, _)| *name == k)
                    .map(|(_, v)| v.into())
            },
            writes_manifest,
        )
    }

    /// The edits `exp new` would write for `argv`.
    fn try_edits(argv: &[&str]) -> Result<ArmEdits> {
        use clap::CommandFactory;
        let cmd = crate::Cli::command();
        let matches = cmd.clone().try_get_matches_from(argv)?;
        arm_edits(&cmd, &matches)
    }

    fn edits(argv: &[&str]) -> ArmEdits {
        try_edits(argv).unwrap()
    }

    /// The reverse guard: every global option the CLI defines — today's, and
    /// any added later — is refused by `exp`, before the subcommand or after
    /// it, and named by its own spelling. `exp run <name> -p <provider>` once
    /// parsed and ran every trial on the default provider (2026-11-22), and
    /// the first fix listed four flags by hand, leaving `--max-turns`,
    /// `--no-mcp`, `-w` and the rest accepted and dropped.
    #[test]
    fn every_global_option_is_refused_by_exp() {
        use clap::CommandFactory;
        let cmd = crate::Cli::command();
        let globals: Vec<_> = cmd.get_arguments().filter(|a| a.is_global_set()).collect();
        assert!(globals.len() > 20, "non-vacuous: {} globals", globals.len());
        for a in globals {
            let long = format!("--{}", a.get_long().expect("a global has a long name"));
            let mut flag = vec![long.clone()];
            if a.get_action().takes_values() {
                // The first value both parsers take: clap's, and for an
                // option `exp new` writes, `arm_edits`' (`parse_change`
                // bounds a value clap accepts — `--compact-at 1` is clap's
                // and not the manifest's). Chosen, not hard-coded, so a
                // new bound cannot turn this guard into a panic (review of
                // #917).
                let value = ["1", "1000", "5000", "low", "research", "x"]
                    .into_iter()
                    .find(|v| {
                        let argv = ["mecha", "exp", "new", "m", "--name", "n", &long, v];
                        cmd.clone().try_get_matches_from(argv).is_ok()
                            && (writes(&long[2..]).is_none() || try_edits(&argv).is_ok())
                    })
                    .unwrap_or_else(|| panic!("no test value parses for {long}"));
                flag.push(value.into());
            }
            let spelled = match a.get_short() {
                Some(s) => format!("{long}/-{s}"),
                None => long.clone(),
            };
            for (before, sub) in [(true, "status"), (false, "run"), (false, "report")] {
                let mut argv: Vec<String> = vec!["mecha".into()];
                if before {
                    argv.extend(flag.iter().cloned());
                }
                argv.extend(["exp".into(), sub.into(), "x".into()]);
                if !before {
                    argv.extend(flag.iter().cloned());
                }
                let argv: Vec<&str> = argv.iter().map(String::as_str).collect();
                let e = refusal(&argv, &[])
                    .expect_err(&format!("{argv:?} must be refused"))
                    .to_string();
                assert!(e.contains(&spelled), "{argv:?}: {e}");
            }
            // `exp new` takes exactly the options it writes, and writes
            // every one it takes — none accepted and dropped.
            let mut argv: Vec<&str> = vec!["mecha", "exp", "new", "m.toml", "--name", "n"];
            argv.extend(flag.iter().map(String::as_str));
            match writes(&long[2..]) {
                Some(_) => {
                    assert!(refusal(&argv, &[]).is_ok(), "{argv:?}");
                    assert!(
                        !edits(&argv).is_empty(),
                        "{argv:?} is taken and not written"
                    );
                }
                None => {
                    let e = refusal(&argv, &[])
                        .expect_err(&format!("{argv:?} must be refused"))
                        .to_string();
                    assert!(e.contains(&spelled), "{argv:?}: {e}");
                    assert!(edits(&argv).is_empty(), "{argv:?}");
                }
            }
        }
    }

    /// Every override a manifest can carry has a flag `exp new` writes it
    /// from, and each flag lands as the manifest's own spelling would.
    #[test]
    fn exp_new_writes_each_flag_as_the_manifest_would_say_it() {
        let e = edits(&[
            "mecha",
            "exp",
            "new",
            "m.toml",
            "--name",
            "n",
            "-p",
            "inkling",
            "-m",
            "fictional-7b",
            "-e",
            "low",
            "--max-turns",
            "40",
            "--max-output-tokens",
            "9000",
            "--compact-at",
            "50000",
            "--no-mcp",
            "--no-learned-rules",
        ]);
        assert_eq!(e.provider.as_deref(), Some("inkling"));
        assert_eq!(e.model.as_deref(), Some("fictional-7b"));
        let specs: Vec<String> = e
            .overrides
            .iter()
            .map(|c| format!("{}={}", c.key.as_str(), c.value))
            .collect();
        for key in OverrideKey::ALL {
            assert!(
                specs
                    .iter()
                    .any(|s| s.starts_with(&format!("{}=", key.as_str()))),
                "override `{}` has no `exp new` flag: {specs:?}",
                key.as_str()
            );
        }
        assert!(specs.contains(&"effort=low".to_string()), "{specs:?}");
        assert_eq!(e.levers_off, [Lever::Mcp, Lever::LearnedRules]);
        // Not a lever: refused, never written.
        assert!(writes("no-mcp-server").is_none());
        assert!(writes("no-thinking").is_none());
        assert!(writes("workspace").is_none());
    }

    /// `exp new` says what the other verbs say about anything else, and
    /// the verbs that run or read say where the model is written.
    #[test]
    fn exp_new_refuses_what_a_manifest_cannot_say_and_run_points_at_new() {
        let e = refusal(
            &[
                "mecha", "exp", "new", "m.toml", "--name", "n", "-p", "a", "-w", "/tmp",
            ],
            &[],
        )
        .unwrap_err()
        .to_string();
        assert!(
            e.contains("--workspace/-w") && !e.contains("--provider"),
            "{e}"
        );
        let e = refusal(&["mecha", "exp", "run", "x", "-p", "a"], &[])
            .unwrap_err()
            .to_string();
        assert!(e.contains("mecha exp new <file>"), "{e}");
    }

    #[test]
    fn a_refusal_names_every_option_given_and_the_manifest_fix() {
        let e = refusal(
            &["mecha", "exp", "run", "x", "-p", "a", "-m", "b", "--no-mcp"],
            &[],
        )
        .unwrap_err()
        .to_string();
        assert!(e.contains("--provider/-p, --model/-m, --no-mcp"), "{e}");
        assert!(
            e.contains("provider = \"<name>\"")
                && e.contains("[arms.<arm>]")
                && e.contains("default_provider"),
            "the error must name the manifest fix: {e}"
        );
        // `exp`'s own options are not global ones: nothing to refuse.
        for argv in [
            &["mecha", "exp", "run", "x", "--dry-run", "--jobs", "2"][..],
            &["mecha", "exp", "status", "x", "--json"],
            &["mecha", "exp", "new", "m.toml"],
        ] {
            assert!(refusal(argv, &[]).is_ok(), "{argv:?}");
        }
    }

    /// `MECHA_EFFORT` would be dropped, so it is refused, alone or beside a
    /// flag; `MECHA_PROVIDER` and `MECHA_MODEL` are honoured and hashed, so
    /// they are not (`DROPPED_ENV`; the premise is
    /// `trial_env`'s `a_trial_home_takes_the_operators_model_and_never_its_effort`).
    #[test]
    fn the_effort_variable_exp_would_drop_is_refused_and_the_model_ones_are_not() {
        let argv = ["mecha", "exp", "status", "x"];
        let e = refusal(&argv, &[("MECHA_EFFORT", "high")])
            .unwrap_err()
            .to_string();
        assert!(
            e.contains("`MECHA_EFFORT` is set") && e.contains("effort=<level>"),
            "{e}"
        );
        assert!(
            !e.contains("takes no global option"),
            "no flag was given: {e}"
        );
        assert!(refusal(&argv, &[("MECHA_PROVIDER", "a"), ("MECHA_MODEL", "b")]).is_ok());
        let e = refusal(
            &["mecha", "exp", "status", "x", "-e", "high"],
            &[("MECHA_EFFORT", "high")],
        )
        .unwrap_err()
        .to_string();
        assert!(
            e.contains("--effort/-e") && e.contains("`MECHA_EFFORT`"),
            "{e}"
        );
    }

    /// A default provider that would ask its server for its model is refused
    /// before any trial runs; one that names its model is not (review of
    /// #637).
    #[test]
    fn an_experiment_refuses_a_default_that_names_no_model() {
        let mut cfg = mecha_core::config::Config {
            default_provider: "local".into(),
            ..Default::default()
        };
        cfg.providers.insert(
            "local".into(),
            mecha_core::config::ProviderConfig {
                kind: "local".into(),
                base_url: Some("http://127.0.0.1:8080".into()),
                ..Default::default()
            },
        );
        use mecha_core::experiment::Arm;
        let arms = |a: Arm| std::collections::BTreeMap::from([("x".to_string(), a)]);
        let plain = arms(Arm::default());
        let e = refuse_an_unnamed_model(&cfg, &plain)
            .unwrap_err()
            .to_string();
        assert!(
            e.contains("names no `model`") && e.contains("arm `x`"),
            "{e}"
        );
        // An arm that names its model passes whatever its provider says.
        let named = arms(Arm {
            model: Some("qwen".into()),
            ..Arm::default()
        });
        assert!(refuse_an_unnamed_model(&cfg, &named).is_ok());
        cfg.providers.get_mut("local").unwrap().model = Some("qwen".into());
        assert!(refuse_an_unnamed_model(&cfg, &plain).is_ok());
        // The built-in default asks too — it is what a machine with no config
        // file runs on (review of #637) — and a hosted default does not.
        let builtin = mecha_core::config::Config::default();
        assert!(refuse_an_unnamed_model(&builtin, &plain).is_err());
        let hosted = mecha_core::config::Config {
            default_provider: "anthropic".into(),
            ..Default::default()
        };
        assert!(refuse_an_unnamed_model(&hosted, &plain).is_ok());
        // ...but an arm that runs on the model-less local entry is refused
        // on a hosted default (review of #637).
        let on_local = arms(Arm {
            provider: Some("local".into()),
            ..Arm::default()
        });
        assert!(refuse_an_unnamed_model(&hosted, &on_local).is_err());
    }

    /// A position whose home could not be rendered leaves the principal's
    /// two points on the ledger as skipped, so a resumed driver — which
    /// starts with no memory of the failure — sees them done and asks
    /// nothing there.
    #[test]
    fn an_unrendered_position_marks_both_principal_points_done_on_the_ledger() {
        let mut ledger = Vec::new();
        assert!(!principal_done(&ledger, 3, PrincipalPoint::AfterTask));
        for point in [PrincipalPoint::BeforeTask, PrincipalPoint::AfterTask] {
            let run = unrendered_line("full__r1", "full", 3, 1, point, "seed missing");
            assert_eq!(run.status, mecha_core::experiment::StageStatus::Skipped);
            assert_eq!(run.point, Some(point));
            assert!(run.error.as_deref().unwrap().contains("was not run"));
            assert!(run.acts.is_empty());
            ledger.push(run);
        }
        assert!(principal_done(&ledger, 3, PrincipalPoint::BeforeTask));
        assert!(principal_done(&ledger, 3, PrincipalPoint::AfterTask));
        assert!(
            !principal_done(&ledger, 4, PrincipalPoint::AfterTask),
            "the next position is its own"
        );
    }

    /// A driven trial's marker and clone are torn down once `run_one` has
    /// returned, however it went, with `--spent`; a clone setup never made
    /// gets no call. The caller runs this before it reads the outcome, so a
    /// child that died before its grade is covered (review of #859, pass 1).
    #[tokio::test]
    async fn a_driven_trial_is_torn_down_spent_whatever_its_run_did() {
        let base = mecha_core::testdir::TestDir::new("exp-teardown");
        let log = base.join("calls");
        let src = base.join("src.sh");
        std::fs::write(
            &src,
            format!("#!/bin/sh\necho \"$@\" >> {}\n", log.display()),
        )
        .unwrap();
        let text = format!(
            "name = \"td\"\nseeds = [1]\nrepetitions = 1\nsplit_seed = 1\n\n[tasks]\nsource = [\"sh\", \"{}\"]\nfixture = \"eval/workspace\"\ndriven = true\nworkspace_root = \"{}\"\n\n[arms.a]\n",
            src.display(),
            base.join("root").display()
        );
        let manifest = Manifest::parse(&text).unwrap();
        let store = ExperimentStore::open(base.join("store"), "td").unwrap();
        let case: mecha_core::eval::EvalCase =
            serde_json::from_value(serde_json::json!({"id": "t1", "prompt": "x"})).unwrap();
        let trial = manifest.trials(&["t1".into()], "p", "m").remove(0);
        let home = base.join("home");
        // No clone: setup never ran, so there is nothing to tear down.
        teardown_driven(
            &store,
            &manifest,
            Path::new("/bin/true"),
            &home,
            &case,
            &trial,
        )
        .await;
        assert!(!log.exists(), "a teardown ran for a clone setup never made");
        // A clone: torn down as spent, whatever the run did.
        std::fs::create_dir_all(store.trial_workspace(&manifest.tasks, &trial.id)).unwrap();
        teardown_driven(
            &store,
            &manifest,
            Path::new("/bin/true"),
            &home,
            &case,
            &trial,
        )
        .await;
        assert_eq!(
            std::fs::read_to_string(&log).unwrap().trim(),
            "teardown t1 --spent"
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    /// A driven trial's child is `driven`, holds `CARGO_HOME` inside its own
    /// clone, and its source marks with this binary; an ordinary trial gets
    /// none of the three. Each half fails if the switch is ignored.
    #[test]
    fn a_driven_trial_is_marked_driven_builds_in_its_clone_and_marks_with_this_binary() {
        let (ws, home, exe) = (
            Path::new("/w/t/workspace"),
            Path::new("/h"),
            Path::new("/bin/mecha-x"),
        );
        assert_eq!(trial_kind(true), "driven");
        assert_eq!(trial_kind(false), "experiment");
        assert_eq!(
            driven_child_env(true, ws),
            vec![(
                "CARGO_HOME".to_string(),
                "/w/t/workspace/.cargo-home".to_string()
            )]
        );
        assert!(driven_child_env(false, ws).is_empty());
        let bin = |env: &[(String, String)]| {
            env.iter()
                .find(|(k, _)| k == "MECHA_BIN")
                .map(|(_, v)| v.clone())
        };
        assert_eq!(
            bin(&source_env_for(true, exe, home, ws, "pr-1")).as_deref(),
            Some("/bin/mecha-x")
        );
        assert_eq!(bin(&source_env_for(false, exe, home, ws, "pr-1")), None);
        // The contract's own pointers are still there, unchanged.
        assert!(source_env_for(true, exe, home, ws, "pr-1")
            .iter()
            .any(|(k, v)| k == mecha_core::experiment::SOURCE_HOME_ENV && v == "/h"));
    }

    /// A task source's three verbs, driven against the contract's reference
    /// stub: `list` becomes cases with their tags and ceilings, `setup` sees
    /// the pointers and leaves its mark under the fixtures root, `grade`
    /// reads the run's result and answers with checks — and every edge is
    /// fail-closed: an unknown verb, a missing task, a verdict that
    /// disagrees with its checks.
    #[tokio::test]
    async fn a_task_source_lists_sets_up_and_grades_through_the_contract() {
        if std::process::Command::new("python3")
            .arg("--version")
            .output()
            .map(|o| !o.status.success())
            .unwrap_or(true)
        {
            // A skip reads like a pass in CI; the repo's answer is the
            // variable that turns it into a failure (found on review).
            assert!(
                std::env::var("MECHA_TEST_REQUIRE_BACKENDS").is_err(),
                "python3 is unavailable, and MECHA_TEST_REQUIRE_BACKENDS is set"
            );
            eprintln!("SKIPPED: python3 is unavailable");
            return;
        }
        let stub = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../eval/fixtures/source_stub.py")
            .canonicalize()
            .unwrap();
        let tasks = mecha_core::experiment::Tasks {
            cases: None,
            source: vec!["python3".into(), stub.display().to_string()],
            source_timeout_secs: 30,
            fixture: "eval/workspace".into(),
            ids: Vec::new(),
            confirmed_goals: Default::default(),
            mismatch_cases: Default::default(),
            tags: Vec::new(),
            driven: false,
            workspace_root: None,
        };
        let cases = source_list(&tasks).await.unwrap();
        assert_eq!(cases.len(), 2);
        assert!(
            cases.iter().all(|c| c.sandbox),
            "a source's case is jailed by construction"
        );
        let bare: mecha_core::experiment::SourceTask =
            serde_json::from_str(r#"{"id":"t","prompt":"p","expect":{"verify":"true"}}"#).unwrap();
        let case = bare
            .into_case()
            .expect("no tags and a verify block both list");
        assert_eq!(
            case.tags,
            vec![mecha_core::experiment::SOURCE_TAG.to_string()]
        );
        assert_eq!(cases[0].id, "say-hello");
        assert_eq!(
            cases[1].tags,
            vec!["stub".to_string(), "farewell".to_string()]
        );
        assert_eq!(cases[1].max_turns, Some(2), "a ceiling rides along");
        assert!(matches!(&cases[0].prompt, Prompt::One(p) if p.contains("hello")));

        let dir = std::env::temp_dir().join(format!(
            "mecha-source-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or_default()
        ));
        let home = dir.join("home");
        let workspace = dir.join("ws");
        let env = mecha_core::experiment::source_env(&home, &workspace, Some("say-hello"));
        source_call(&tasks, &["setup", "say-hello"], &env, &workspace, None)
            .await
            .unwrap();
        let mark: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(home.join("fixtures").join("stub-setup.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(
            mark["task"], "say-hello",
            "setup found the fixtures root through the pointer"
        );
        assert_eq!(mark["workspace"], workspace.display().to_string());

        let result = serde_json::json!({"id": "say-hello", "ok": true, "text": "Hello there", "tool_calls": []});
        let text = source_call(
            &tasks,
            &["grade", "say-hello"],
            &env,
            &workspace,
            Some(result.to_string()),
        )
        .await
        .unwrap();
        let verdict: mecha_core::experiment::SourceGrade =
            serde_json::from_str(source_json(&text, "grade").unwrap()).unwrap();
        assert!(verdict.passed);
        let checks = verdict.into_checks().unwrap();
        assert_eq!(checks.len(), 1);
        assert!(checks[0].passed && checks[0].name == "says hello");
        let result = serde_json::json!({"id": "say-hello", "ok": true, "text": "Good day", "tool_calls": []});
        let text = source_call(
            &tasks,
            &["grade", "say-hello"],
            &env,
            &workspace,
            Some(result.to_string()),
        )
        .await
        .unwrap();
        let verdict: mecha_core::experiment::SourceGrade =
            serde_json::from_str(source_json(&text, "grade").unwrap()).unwrap();
        assert!(!verdict.passed && !verdict.into_checks().unwrap()[0].passed);

        // Fail-closed edges.
        let err = source_call(
            &tasks,
            &["grade", "no-such-task"],
            &env,
            &workspace,
            Some("{}".into()),
        )
        .await
        .unwrap_err()
        .to_string();
        assert!(err.contains("exited") && err.contains("no task"), "{err}");
        let err = source_call(&tasks, &["dance"], &env, &workspace, None)
            .await
            .unwrap_err()
            .to_string();
        assert!(err.contains("unknown verb"), "{err}");
        let disagreeing = mecha_core::experiment::SourceGrade {
            passed: true,
            detail: String::new(),
            changed: None,
            checks: vec![mecha_core::eval::Check {
                name: "x".into(),
                passed: false,
                detail: String::new(),
            }],
        };
        assert!(disagreeing
            .into_checks()
            .unwrap_err()
            .to_string()
            .contains("disagrees"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A release resolves its draft by the CLI's own rule and then requires
    /// it pending: exact or unique prefix, never a namesake, never a draft
    /// already resolved.
    #[test]
    fn a_release_names_one_pending_draft_by_the_clis_own_rule() {
        let item = |id: &str, status: &str| -> mecha_core::outbox::OutboxItem {
            serde_json::from_value(serde_json::json!({
                "id": id, "status": status, "tool": "mail__mail_send",
                "args_before": {}, "args": {}, "summary": "s", "created_at": "2026-09-05T00:00:00Z"
            }))
            .unwrap()
        };
        let items = vec![
            item("20260905T1-aaaa", "pending"),
            item("20260905T2-bbbb", "pending"),
            item("20260905T3-cccc", "sent"),
        ];
        assert_eq!(
            release_target(&items, "20260905T1-aaaa").unwrap().id,
            "20260905T1-aaaa"
        );
        assert_eq!(
            release_target(&items, "20260905T2").unwrap().id,
            "20260905T2-bbbb",
            "a unique prefix"
        );
        let err = release_target(&items, "20260905T").unwrap_err();
        assert!(
            err.contains("matches 3"),
            "ambiguous over the whole store, as the CLI sees it: {err}"
        );
        let err = release_target(&items, "20260905T3").unwrap_err();
        assert!(err.contains("sent rather than pending"), "{err}");
        assert!(release_target(&items, "nope")
            .unwrap_err()
            .contains("no outbox item"));
        assert!(release_target(&[], "x").is_err());
    }

    /// A case's own knob is passed to the child unless the arm moves that
    /// knob — then the arm is the treatment and wins.
    #[test]
    fn an_arm_that_moves_a_knob_wins_over_the_case() {
        let mut arm = mecha_core::experiment::Arm::default();
        assert!(!arm_moves(&arm, "max_turns"));
        arm.overrides = vec!["max_turns=20".into(), " compact_at_tokens = 5000".into()];
        assert!(arm_moves(&arm, "max_turns"));
        assert!(arm_moves(&arm, "compact_at_tokens"));
        assert!(!arm_moves(&arm, "max_output_tokens"));
        assert!(
            !arm_moves(&arm, "max_turns_extra"),
            "the whole key, not a prefix"
        );
    }

    /// A stage runs with the arm's lever flags after its verb, so the
    /// levers a row's hash says are off are off for the stage too.
    #[test]
    fn a_stage_carries_the_arms_lever_flags() {
        use mecha_core::experiment::StageLever;
        let flags = vec!["--no-skills".to_string(), "--no-mcp".to_string()];
        assert_eq!(
            stage_argv(StageLever::Validate, &flags).unwrap(),
            vec!["--no-skills", "--no-mcp", "validate", "--unprocessed-only"]
        );
        assert_eq!(
            stage_argv(StageLever::Reflect, &[]).unwrap(),
            vec!["reflect"]
        );
        assert_eq!(stage_argv(StageLever::SensorsInBrief, &flags), None);
    }

    /// Every option the principal's verbs are refused is a global option
    /// this CLI really defines — a blocklist that named a field rather
    /// than a flag let the flag through (found on review).
    #[test]
    fn the_blocked_options_are_the_clis_global_options() {
        use clap::CommandFactory;
        let cmd = crate::Cli::command();
        let mut longs = std::collections::BTreeSet::new();
        let mut shorts = std::collections::BTreeSet::new();
        for a in cmd.get_arguments().filter(|a| a.is_global_set()) {
            if let Some(l) = a.get_long() {
                longs.insert(format!("--{l}"));
            }
            if let Some(s) = a.get_short() {
                shorts.insert(format!("-{s}"));
            }
        }
        for name in mecha_core::experiment::PRINCIPAL_BLOCKED_OPTIONS {
            assert!(
                longs.contains(name) || shorts.contains(name),
                "`{name}` is on the blocklist but is not a global option the CLI defines"
            );
        }
        assert!(
            longs.iter().any(|l| l.starts_with("--no-")),
            "the prefix rule covers something"
        );
        // The other direction: every global option is accounted for —
        // blocked, a `--no-` lever, or on the short list known harmless.
        use mecha_core::experiment::{PRINCIPAL_BLOCKED_OPTIONS, PRINCIPAL_HARMLESS_OPTIONS};
        for name in longs.iter().chain(shorts.iter()) {
            let accounted = PRINCIPAL_BLOCKED_OPTIONS.contains(&name.as_str())
                || PRINCIPAL_HARMLESS_OPTIONS.contains(&name.as_str())
                || name.starts_with("--no-");
            assert!(
                accounted,
                "global option `{name}` is neither blocked for a principal's verb nor listed as harmless"
            );
        }
    }

    /// A manifest's `ids` narrow the case file to the tasks it names, in the
    /// manifest's order, and a name the file does not carry is a refusal
    /// rather than a silently smaller experiment.
    #[tokio::test]
    async fn the_tasks_are_the_cases_the_manifest_names() {
        let dir = std::env::temp_dir().join(format!("mecha-exp-cli-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let cases = dir.join("cases.jsonl");
        std::fs::write(
            &cases,
            concat!(
                "{\"id\":\"b\",\"prompt\":\"x\",\"expect\":{\"contains\":[\"x\"]},\"tags\":[\"t\"]}\n",
                "{\"id\":\"a\",\"prompt\":\"y\",\"expect\":{\"contains\":[\"y\"]},\"tags\":[\"u\"]}\n",
                "{\"id\":\"c\",\"prompt\":\"z\",\"expect\":{\"contains\":[\"z\"]},\"tags\":[\"pic\"],\"attach\":[\"inbox/p.png\"]}\n",
            ),
        )
        .unwrap();
        let text = format!(
            r#"
name = "cli"
control = "full"
split_seed = 1
[tasks]
cases = "{}"
fixture = "{}"
ids = ["a", "b"]
[arms.full]
[arms.bare]
preset = "bare"
[arms.bare.prediction]
metric = "failure"
rationale = "r"
"#,
            cases.display(),
            dir.display()
        );
        let m = Manifest::parse(&text).unwrap();
        let got: Vec<String> = cases_for(&m)
            .await
            .unwrap()
            .into_iter()
            .map(|c| c.id)
            .collect();
        assert_eq!(
            got,
            vec!["a", "b"],
            "the manifest's order, not the file's: a lifetime's sequence is the design"
        );
        let mut m2 = m.clone();
        m2.tasks.ids = vec!["nope".into()];
        assert!(cases_for(&m2)
            .await
            .unwrap_err()
            .to_string()
            .contains("nope"));
        let mut m3 = m;
        m3.tasks.ids.clear();
        m3.tasks.tags = vec!["t".into()];
        assert_eq!(cases_for(&m3).await.unwrap().len(), 1, "tags narrow too");
        // A task that attaches pictures cannot be a trial: refused by name
        // at design time, never run on a prompt naming an unseen picture.
        let mut m4 = m3.clone();
        m4.tasks.tags = vec!["pic".into()];
        let e = cases_for(&m4).await.unwrap_err().to_string();
        assert!(e.contains("`c` attaches pictures"), "{e}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
