//! Host operations over a memory store: the mecha home's
//! (`mecha_core::memory_home`) unless `--request` names a manifest.
//! Offline recovery takes explicit paths and never opens the home implicitly.

mod local_model;
mod recovery;
use anyhow::{ensure, Result};
use mecha_core::memory_session::{
    learning::LEARNING_PROTOCOL, KeptAppraisals, SessionMemory, SESSION_MEMORY_PROTOCOL,
};
use std::path::PathBuf;

#[derive(clap::Args, Debug)]
pub struct Args {
    /// A request manifest naming another store. Without it, the store under
    /// the mecha home (`~/.mecha/memory`).
    #[arg(long, value_name = "REQUEST_JSON")]
    pub request: Option<PathBuf>,
    #[command(subcommand)]
    pub cmd: Cmd,
}
#[derive(clap::Subcommand, Debug)]
pub enum Cmd {
    #[command(flatten)]
    Recovery(recovery::Command),
    /// Create a new encrypted store, private authority and key. Refuses a
    /// store that already exists, whole or partial.
    Init,
    /// Copy the home store: its database, key and authority, together, into
    /// `~/.mecha/memory-backups/`. The copy is opened before it is kept, and
    /// the newest seven are kept. On the same disk as the store.
    BackupHome,
    /// Put a backup back where the home store was, or list the backups when
    /// none is named. Refuses while `~/.mecha/memory` is there: stop mecha
    /// and move it aside first. A session deleted since the backup comes back
    /// with it.
    RestoreHome { name: Option<String> },
    /// Explicitly upgrade live encrypted ordinary storage to Task/Plan schema v10.
    EnablePlanning,
    /// Complete only this exact reserved task startup; never execute a model or tool.
    RetryTaskStart {
        session_id: String,
        #[arg(long, value_name = "TASK_JSON")]
        task: PathBuf,
    },
    /// Record how the task run in a session was judged, against the outcome
    /// episode that session kept: a failed task's conclusion is not handed
    /// to later runs.
    AppraiseEpisode {
        session_id: String,
        /// The task was judged to have failed. Without it, to have passed.
        #[arg(long)]
        failed: bool,
    },
    /// Retry capture from an existing finalized recording.
    Retry { run_id: String },
    /// Withdraw a capture and its retained dependents.
    Forget { run_id: String },
    /// Forget everything a session left: its records, what was derived
    /// from them, and the sealed copies. `sessions forget` does this with
    /// the rest of the session; this is for a session whose transcript is
    /// already gone.
    ForgetSession { session_id: String },
    /// Show the code library: each function with its name, the programs it
    /// was checked against, how often it was offered and called, where it
    /// stands, and whether the next run is offered it. Reads only.
    Library,
    /// Offer runs what the snapshot before the current one offered. Written
    /// as a new snapshot; run again to undo.
    LibraryRevert,
    /// Write every session appraisal in the appraisal file into the store,
    /// as this build reads it. Safe to run again: a record already there
    /// is left as it is, and so is one that was read again under a
    /// changed charter line. A row that names no session is counted and
    /// passed over, and so is a row of a session that was forgotten, which
    /// is never kept again. A row the store refuses for another reason is
    /// listed and the exit is non-zero.
    AppraisalsBackfill,
    /// Inspect bounded authenticated originals for host source selection.
    Sources {
        #[arg(long)]
        workspace: PathBuf,
        #[arg(long, required_unless_present = "run_id", conflicts_with = "run_id")]
        input: Option<PathBuf>,
        #[arg(long, required_unless_present = "input")]
        run_id: Option<String>,
        /// With --run-id: the original to start from. A run is listed a page
        /// at a time; ask again from the index after the last one returned.
        #[arg(long, default_value_t = 0, conflicts_with = "input")]
        offset: usize,
    },
    /// Perform one explicit native induction or rumination call.
    Learn {
        #[arg(long)]
        workspace: PathBuf,
        #[arg(long)]
        input: PathBuf,
        #[arg(long)]
        endpoint: String,
        #[arg(long)]
        model: String,
        #[arg(long)]
        holds_dir: PathBuf,
        #[arg(long)]
        seed: u64,
    },
}
/// Neither opens the home as a session store: a restore runs where there is
/// none.
fn home_copy(cmd: Cmd) -> Result<()> {
    use mecha_core::{memory_home, memory_session::backup};
    let home = mecha_core::work::mecha_home()?;
    let report = match cmd {
        Cmd::BackupHome => match backup::take(&home, chrono::Utc::now())? {
            Some(made) => serde_json::json!({"status":"backed_up","backup":made}),
            None => serde_json::json!({"status":"no_store"}),
        },
        Cmd::RestoreHome { name: Some(name) } => {
            serde_json::json!({"status":"restored","backup":backup::restore(&home, &name)?})
        }
        _ => serde_json::json!({"backups":memory_home::backups(&home)?}),
    };
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(())
}
pub async fn execute(args: Args) -> Result<()> {
    if let Cmd::Recovery(command) = args.cmd {
        ensure!(
            args.request.is_none(),
            "offline recovery takes explicit paths and no --request"
        );
        return command.execute();
    }
    if let Cmd::BackupHome | Cmd::RestoreHome { .. } = args.cmd {
        ensure!(
            args.request.is_none(),
            "only the home store is backed up here; it takes no --request"
        );
        return home_copy(args.cmd);
    }
    // A manifest is a file a task could have written, so it is held to the
    // workspace rule below; the home store's request is built in code and has
    // no file to check.
    let request_path = args.request.map(std::path::absolute).transpose()?;
    // The home is asked for only when it is the store: a manifest needs none.
    let request = match &request_path {
        Some(path) => SessionMemory::load_request(path)?,
        None => mecha_core::memory_home::request(&mecha_core::work::mecha_home()?)?,
    };
    let manifest_outside = |workspace: &std::path::Path| match &request_path {
        Some(path) => SessionMemory::validate_request_path(path, workspace),
        None => Ok(()),
    };
    let mut failed = false;
    let report = match args.cmd {
        Cmd::Recovery(_) | Cmd::BackupHome | Cmd::RestoreHome { .. } => {
            unreachable!("handled before opening a session store")
        }
        Cmd::Init => {
            // The manifest report is a wire format its callers compare whole;
            // the home store's adds where the store is, since no manifest said.
            match &request_path {
                Some(_) => {
                    SessionMemory::initialize(&request)?;
                    serde_json::json!({"protocol":SESSION_MEMORY_PROTOCOL,"status":"initialized"})
                }
                None => {
                    let made =
                        mecha_core::memory_home::initialize(&mecha_core::work::mecha_home()?)?;
                    serde_json::json!({"protocol":SESSION_MEMORY_PROTOCOL,"status":"initialized","memory":made.authority.parent()})
                }
            }
        }
        Cmd::EnablePlanning => {
            let memory = SessionMemory::open_for_recovery(&request)?;
            let version = memory.enable_planning()?;
            serde_json::json!({"protocol":SESSION_MEMORY_PROTOCOL,"status":"planning_enabled","schema_version":version})
        }
        Cmd::RetryTaskStart { session_id, task } => {
            let memory = SessionMemory::open_for_recovery(&request)?;
            memory.retry_task_start_file(&session_id, &std::path::absolute(task)?)?;
            serde_json::json!({"protocol":mecha_core::memory_session::chat::CHAT_TASK_MEMORY_PROTOCOL,"status":"attached","conversation_id":session_id})
        }
        Cmd::Retry { run_id } => {
            let memory = SessionMemory::open_for_recovery(&request)?;
            if memory.is_chat_capture(&run_id)? {
                serde_json::to_value(memory.retry_chat(&run_id))?
            } else {
                serde_json::to_value(memory.retry(&run_id))?
            }
        }
        Cmd::AppraiseEpisode { session_id, failed } => {
            let memory = SessionMemory::open_for_recovery(&request)?;
            let found = memory.appraise_episode(&session_id, !failed)?;
            serde_json::json!({"protocol":SESSION_MEMORY_PROTOCOL,"session":session_id,"passed":!failed,"outcome_found":found})
        }
        Cmd::Forget { run_id } => {
            let memory = SessionMemory::open_for_recovery(&request)?;
            if memory.is_chat_capture(&run_id)? {
                serde_json::json!({"protocol":mecha_core::memory_session::chat::CHAT_MEMORY_PROTOCOL,"run_id":run_id,"status":"forgotten","report":memory.forget_chat(&run_id)?})
            } else {
                serde_json::to_value(memory.forget(&run_id)?)?
            }
        }
        Cmd::ForgetSession { session_id } => {
            let memory = SessionMemory::open_for_recovery(&request)?;
            let done = memory.forget_session(&session_id)?;
            serde_json::json!({"protocol":SESSION_MEMORY_PROTOCOL,"session":session_id,"status":"forgotten","records":done.records,"files":done.files})
        }
        Cmd::Library => {
            use mecha_core::tool::library::fold;
            let kept = SessionMemory::open_for_recovery(&request)?.library_kept()?;
            let unreadable = kept.unreadable;
            let library = fold(kept);
            let offered: std::collections::BTreeSet<&str> = library
                .on_offer()
                .iter()
                .map(|e| e.function.id.as_str())
                .collect();
            let functions: Vec<serde_json::Value> = library
                .entries
                .iter()
                .map(|e| library_row(e, offered.contains(e.function.id.as_str())))
                .collect();
            serde_json::json!({"protocol":SESSION_MEMORY_PROTOCOL,"snapshot":library.snapshot,"functions":functions,"refused":library.refused,"unreadable":unreadable})
        }
        Cmd::AppraisalsBackfill => {
            // The rows are this home's, so they go to this home's store and
            // to no store a manifest names.
            ensure!(
                request_path.is_none(),
                "appraisals-backfill writes the home's appraisals into the home's store; it takes \
                 no --request"
            );
            let memory = SessionMemory::open_for_recovery(&request)?;
            // A read: a home that never appraised anything gains no directory.
            // Both ledgers: the record made after each session, and the
            // ones made while it ran.
            let (mut rows, mut skipped, mut in_run) = (Vec::new(), 0, Vec::new());
            if let Some(store) =
                mecha_core::appraisal_store::AppraisalStore::open_existing_default()
            {
                (rows, skipped) = store.for_owner()?;
                let unread;
                (in_run, unread) = store.in_run_for_owner()?;
                skipped += unread;
            }
            let (in_file, in_run_in_file) = (rows.len(), in_run.len());
            let kept_before = memory.appraisals_kept()?;
            let before = kept_before.appraisals.len();
            // A kept record that was read again under a changed charter
            // line is not written over with the file's row: the file keeps
            // the record as first made, and the store's copy is the one
            // that moved on (`reappraisal.rs`).
            let reappraised = kept_before.reappraised();
            let mut read_again = 0usize;
            let mut refused = Vec::new();
            // A row that names no session cannot be kept (its source id is
            // what a forget selects on) and never will be: counted, and not
            // a failure, or one such row fails every run for good.
            let (mut no_session, mut no_id, mut forgotten) = (0usize, 0usize, 0usize);
            // Asked once a session: forgotten rows are counted, and not a
            // failure, or one forgotten session fails every run for good.
            let mut gone = std::collections::BTreeMap::<String, (bool, bool)>::new();
            // Which ledger a row came from decides how it is kept.
            for (row, during) in rows
                .iter()
                .map(|r| (r, false))
                .chain(in_run.iter().map(|r| (r, true)))
            {
                // An in-run row is kept under its own id; one without has
                // no key, for good, and is counted the same way.
                if row.session_id.trim().is_empty() {
                    no_session += 1;
                    continue;
                }
                if during
                    && matches!(
                        row.id.trim(),
                        "" | mecha_core::memory_session::IN_RUN_MARKER
                    )
                {
                    no_id += 1;
                    continue;
                }
                let session = row.session_id.trim();
                let (own, in_run_gone) = match gone.get(session) {
                    Some(g) => *g,
                    None => {
                        let g = memory.appraisals_forgotten(session)?;
                        gone.insert(session.to_string(), g);
                        g
                    }
                };
                if own || (during && in_run_gone) {
                    forgotten += 1;
                    continue;
                }
                if reappraised.contains(&KeptAppraisals::key(during, session, &row.id)) {
                    read_again += 1;
                    continue;
                }
                let kept = if during {
                    memory.retain_in_run_appraisal(row)
                } else {
                    memory.retain_appraisal(row)
                };
                if let Err(e) = kept {
                    refused.push(
                        serde_json::json!({"session": row.session_id, "id": row.id, "why": format!("{e:#}")}),
                    );
                }
            }
            let kept = memory.appraisals_kept()?;
            failed = !refused.is_empty();
            serde_json::json!({
                "protocol": SESSION_MEMORY_PROTOCOL,
                "status": "backfilled",
                "in_file": in_file,
                "in_run_in_file": in_run_in_file,
                "unreadable_lines": skipped,
                "no_session": no_session,
                "in_run_no_id": no_id,
                "forgotten": forgotten,
                "reappraised_left_as_kept": read_again,
                "kept_before": before,
                "kept": kept.appraisals.len(),
                "kept_in_run": kept.in_run,
                "unreadable_in_store": kept.unreadable,
                "refused": refused,
            })
        }
        Cmd::LibraryRevert => {
            use mecha_core::tool::library::Snapshot;
            let memory = SessionMemory::open_for_recovery(&request)?;
            let snapshot = Snapshot::reverting(&memory.library_kept()?.snapshots)
                .ok_or_else(|| anyhow::anyhow!("no earlier snapshot to go back to"))?;
            memory.retain_snapshot(&snapshot)?;
            serde_json::json!({"protocol":SESSION_MEMORY_PROTOCOL,"status":"reverted","snapshot":snapshot})
        }
        Cmd::Sources {
            workspace,
            input,
            run_id,
            offset,
        } => {
            let workspace = workspace.canonicalize()?;
            manifest_outside(&workspace)?;
            let memory = SessionMemory::open(&request, &workspace)?;
            let sources = if let Some(input) = input {
                memory.learning_sources(&SessionMemory::load_learning_selections(
                    &std::path::absolute(input)?,
                    &workspace,
                )?)?
            } else {
                memory.learning_run_sources(
                    run_id
                        .as_deref()
                        .ok_or_else(|| anyhow::anyhow!("source run required"))?,
                    offset,
                )?
            };
            serde_json::json!({"protocol":LEARNING_PROTOCOL,"sources":sources})
        }
        Cmd::Learn {
            workspace,
            input,
            endpoint,
            model,
            holds_dir,
            seed,
        } => {
            let workspace = workspace.canonicalize()?;
            manifest_outside(&workspace)?;
            let memory = SessionMemory::open(&request, &workspace)?;
            let input =
                SessionMemory::load_learning_input(&std::path::absolute(input)?, &workspace)?;
            // Constructing the shared transport does not discover/load a model.
            let client = local_model::LocalMemoryModel::new(&endpoint, &model, holds_dir, seed)?;
            let report = memory
                .learn(input, |generation, guard| {
                    client.complete_learning(generation, guard)
                })
                .await;
            failed = report.status == "failed";
            let mut report = serde_json::to_value(report)?;
            report["endpoint"] = serde_json::json!(endpoint);
            report["model"] = serde_json::json!(model);
            report["seed"] = serde_json::json!(seed);
            report["usage_policy"] = serde_json::json!("positive_decoded_counts_only; zero_or_absent_is_unknown; use_recorded_wire_for_exact_presence");
            report["model_controls"] = serde_json::json!({"temperature":0.6,"max_tokens":8192,"thinking":false,"max_retries":0,"local_only":true,"structured_output":"llama_json","timeout_seconds":180});
            report
        }
    };
    println!("{}", serde_json::to_string_pretty(&report)?);
    ensure!(
        !failed,
        "the command reported a failure; the JSON report above says what"
    );
    Ok(())
}

/// One kept function as `memory-session library` shows it. The tier is
/// here because it is what the owner forgets by: a clean function is named
/// in the cached description, and an outside one arms the conversation
/// when it is used.
#[cfg(feature = "memory-prototype")]
fn library_row(e: &mecha_core::tool::library::Entry, on_offer: bool) -> serde_json::Value {
    use mecha_core::tool::library::Standing;
    let standing = match e.standing() {
        Standing::Probation => "probation".to_string(),
        Standing::Established => "established".to_string(),
        Standing::Retired(why) => format!("retired: {why:?}"),
    };
    serde_json::json!({
        "id": e.function.id,
        "name": e.name.as_ref().map(|n| &n.name),
        "gloss": e.name.as_ref().map(|n| &n.gloss),
        "source": e.function.source,
        "calls": e.function.calls,
        "from_session": e.function.session,
        "proposer": e.function.proposer,
        "support": e.support.len(),
        "sessions": e.sessions(),
        "offered": e.offered,
        "called": e.called,
        "held": e.held,
        "failed": e.failed,
        "standing": standing,
        "tier": e.tier.word(),
        "on_offer": on_offer,
    })
}

#[cfg(all(test, feature = "memory-prototype"))]
mod library_row_tests {
    use super::library_row;
    use mecha_core::learning::Origin;
    use mecha_core::tool::library::{fold, Function, Kept, Support};

    /// The readout says which tier a kept function is in, read off the
    /// same fold a run reads: a function whose supplying program was
    /// written after outside content is `outside`.
    #[test]
    fn the_library_readout_names_each_functions_tier() {
        let mut kept = Kept::default();
        for (source, origin) in [
            ("def near(x):\n    y = x + 1\n    return y", Origin::Clean),
            (
                "def far(x):\n    y = x - 1\n    return y",
                Origin::Untrusted,
            ),
        ] {
            let mut support = Support {
                session: "s1".into(),
                call: format!("c{}", kept.functions.len()),
                function: String::new(),
                origin,
            };
            let function = Function::new(source, Default::default(), &support, "scripted");
            support.function = function.id.clone();
            kept.functions.push(function);
            kept.supports.push(support);
        }
        let library = fold(kept);
        let rows: Vec<_> = library
            .entries
            .iter()
            .map(|e| library_row(e, true))
            .collect();
        assert_eq!(rows[0]["tier"], "clean");
        assert_eq!(rows[1]["tier"], "outside");
    }
}
