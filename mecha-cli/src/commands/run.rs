//! `mecha run` — one task, one answer.

use crate::{render, setup, GlobalOpts};
use anyhow::{Context, Result};
use mecha_core::message::{Message, StopReason};
use mecha_core::session::{Record, RunConfig, Session, SessionMeta};
use std::io::{IsTerminal, Read};

#[cfg(feature = "memory-prototype")]
use mecha_core::memory_session::{SessionMemory, SessionMemoryReport};

#[derive(clap::Args, Debug)]
pub struct Args {
    /// The task. Omit it, or pass `-`, to read from stdin.
    pub prompt: Option<String>,

    /// Emit a single JSON object instead of prose. Implies --quiet.
    #[arg(long)]
    pub json: bool,

    /// Print only the answer — no tool narration.
    #[arg(long)]
    pub quiet: bool,

    /// Wait for the whole answer instead of streaming it.
    #[arg(long)]
    pub no_stream: bool,

    /// Continue a saved session by id or unique prefix.
    #[arg(long)]
    pub resume: Option<String>,

    /// Confirm what this run serves (task:id, project:id, charter:id or setpoint:id).
    /// Overrides the saved anchor when resuming; omission preserves it.
    #[arg(long, value_name = "KIND:ID")]
    pub goal: Option<mecha_core::goal::GoalRef>,

    /// Capture and recall ordinary session observations using a private owner request.
    #[cfg(feature = "memory-prototype")]
    #[arg(
        long, value_name = "REQUEST_JSON",
        requires = "goal",
        conflicts_with_all = ["resume", "no_session", "images", "mismatch_case", "memory_context"]
    )]
    pub episodic_memory: Option<std::path::PathBuf>,

    /// Have the harness search memory for this task before the first request
    /// and hand the model what it found, beside the prompt.
    #[cfg(feature = "memory-prototype")]
    #[arg(long, requires = "episodic_memory", conflicts_with_all = ["transcripts_deliver", "episodes_deliver"])]
    pub memory_deliver: bool,

    /// After a turn in which a call failed, have the harness search memory
    /// for that failure and hand the model what it found, with the results.
    #[cfg(feature = "memory-prototype")]
    #[arg(long, requires = "episodic_memory", conflicts_with_all = ["transcripts_deliver", "episodes_deliver"])]
    pub memory_on_error: bool,

    /// Offer the model its memory as `memory_search`, withhold the same
    /// tool's older name, and tell it in the system prompt that it has a
    /// memory and when to search it. Hands it nothing.
    #[cfg(feature = "memory-prototype")]
    #[arg(long, requires = "episodic_memory", conflicts_with_all = ["memory_deliver", "memory_on_error", "episodes_deliver", "transcripts_deliver"])]
    pub memory_invite: bool,

    /// Have the harness search this home's earlier session transcripts for
    /// this task before the first request and hand the model what it found,
    /// beside the prompt. Arms private data and outside content.
    #[arg(long, conflicts_with_all = ["resume", "no_session", "images"])]
    pub transcripts_deliver: bool,

    /// Have the harness look through everything this home's earlier
    /// sessions read and said, by meaning and by words: for this task before
    /// the first request, and again after each call that works, for what
    /// that call returned. What is close is handed to the model; when
    /// nothing is, nothing is said. Needs the embeddings server, and a run
    /// that cannot reach it does not start. Arms private data, and outside
    /// content when a passage handed over was outside content in the
    /// session that held it.
    #[arg(long, conflicts_with_all = ["resume", "no_session", "images", "transcripts_deliver", "episodes_deliver"])]
    pub spans_deliver: bool,

    #[arg(long, hide = true, conflicts_with_all = ["resume", "no_session", "images", "spans_deliver", "episodes_deliver", "transcripts_deliver"])]
    pub trial_recall: bool,

    /// Hand over what `--spans-deliver` finds as the run's own memory: no
    /// outside-content envelope around it and no caution that it may no
    /// longer hold. Only the wording changes: what is found arms private
    /// data always, and counts as outside content for the send interlock
    /// when a passage in it was outside content in the session that held it.
    #[arg(long, requires = "spans_deliver")]
    pub spans_own_voice: bool,

    /// The embeddings server `--spans-deliver` asks. Loopback only.
    #[arg(
        long,
        value_name = "URL",
        default_value = "http://127.0.0.1:8081",
        requires = "spans_deliver"
    )]
    pub spans_embed_url: String,

    /// Keep what this run finds out the hard way (a refused call, and what
    /// then worked) in the home's episode file, and before the first request
    /// hand the model the episodes earlier runs kept about the tools it has.
    /// Arms private data, and outside content when an episode quotes any.
    #[arg(long, conflicts_with_all = ["resume", "no_session", "images", "transcripts_deliver"])]
    pub episodes_deliver: bool,

    /// With `--episodes-deliver` and a store: also keep the arrangement of
    /// calls this run shows (what a change needed before it and after it),
    /// and hand the model the arrangements earlier runs found in services
    /// whose tools take the same kinds of input as the tools here.
    #[cfg(feature = "memory-prototype")]
    #[arg(long, requires_all = ["episodes_deliver", "episodic_memory"])]
    pub concepts_deliver: bool,

    /// With `--episodes-deliver` and a store: hand over the outcome of an
    /// earlier task that was judged to have failed as a failure (what the
    /// run did, and which tools here it never called), not leave it out.
    #[cfg(feature = "memory-prototype")]
    #[arg(long, requires_all = ["episodes_deliver", "episodic_memory"])]
    pub episodes_failures: bool,

    /// With `--concepts-deliver`: when a call works that a delivered
    /// arrangement places before another step, say once, after that call's
    /// result, that the later step is still owed.
    #[cfg(feature = "memory-prototype")]
    #[arg(long, requires = "concepts_deliver")]
    pub concepts_cue: bool,

    /// Read-only synthetic memory for goal_context (experimental, unencrypted).
    #[cfg(feature = "memory-prototype")]
    #[arg(long, requires_all = ["memory_synthetic", "memory_domain", "memory_account", "memory_scope", "goal"], conflicts_with = "mismatch_case")]
    pub memory_context: Option<std::path::PathBuf>,

    /// Acknowledge the selected memory database contains synthetic data only.
    #[cfg(feature = "memory-prototype")]
    #[arg(long, requires = "memory_context")]
    pub memory_synthetic: bool,

    /// Explicit host-owned security domain for the prototype database.
    #[cfg(feature = "memory-prototype")]
    #[arg(long, requires = "memory_context")]
    pub memory_domain: Option<String>,

    /// Retrieve only this source account.
    #[cfg(feature = "memory-prototype")]
    #[arg(long, requires = "memory_context")]
    pub memory_account: Option<String>,

    /// Authorized synthetic source scope. Repeat for additional scopes.
    #[cfg(feature = "memory-prototype")]
    #[arg(long, requires = "memory_context")]
    pub memory_scope: Vec<String>,

    /// Owner-authored commitment/check evidence for this invocation's confirmed goal.
    /// Observation by default; agent.goal_guidance enables fixed advice.
    #[arg(long, requires = "goal", conflicts_with = "mismatch_case")]
    pub appraisal_evidence: Option<std::path::PathBuf>,

    /// Owner-authored JSON fixture for isolated artifact validation of later mismatches.
    #[arg(long, conflicts_with_all = ["resume", "no_session", "images"])]
    pub mismatch_case: Option<std::path::PathBuf>,

    /// Don't write a transcript.
    #[arg(long)]
    pub no_session: bool,

    /// Put an image in front of the model. Repeatable.
    ///
    /// The terminal's counterpart to attaching a screenshot in Slack. Not a
    /// path the model is told about — `fs_read` already does that and cannot
    /// read a PNG — but the pixels themselves, on the user turn.
    ///
    /// Resolved against the working directory rather than the run's
    /// workspace, and deliberately: this is the *user* handing something
    /// over, exactly like typing a prompt, and the path jail exists to bound
    /// what the **model** can reach. The same reasoning `/send <path>` uses
    /// one direction over.
    #[arg(long = "image", value_name = "PATH")]
    pub images: Vec<std::path::PathBuf>,
}

/// Parse a structural pointer the harness spelled from a store id, saying so
/// when it does not parse rather than leaving the run silently un-anchored —
/// the empty-anchor symptom S1 exists to fix, with nothing saying why. A
/// trigger's name (`Trigger::valid_name`) and a request's `seq` (an integer)
/// always parse; a task id is the graph's uid, which nothing here constrains.
pub(crate) fn structural_pointer(spelled: String) -> Option<mecha_core::goal::GoalRef> {
    match spelled.parse() {
        Ok(g) => Some(g),
        Err(e) => {
            eprintln!(
                "mecha: `{spelled}` is not a goal pointer ({e}); this run is recorded \
                 without a goal anchor"
            );
            None
        }
    }
}

/// Set the conversation's goal anchor and persist it **before** the run, so
/// the pointer is on the record even if the run fails — `run --goal` (the
/// owner's explicit confirmation) and the structural seeds
/// (`APPRAISAL-WIRING-DESIGN.md` S1: a delegated task's `task:<id>`, a
/// trigger's `trigger:<name>`, a front-door request's `request:<seq>`),
/// each a pointer the harness holds from a store the owner authored or
/// configured, never one a model named. `None` leaves the conversation as it
/// was, which is how a resumed session keeps the anchor it saved.
pub(crate) fn seed_goal_anchor(
    convo: &mut mecha_core::agent::Conversation,
    goal: Option<mecha_core::goal::GoalRef>,
    session: Option<&Session>,
) -> Result<()> {
    if let Some(goal) = goal {
        if let Some(session) = session {
            session.append(&Record::GoalAnchor {
                goal: Some(goal.clone()),
            })?;
        }
        convo.goal_anchor = Some(goal);
    }
    Ok(())
}

#[cfg(feature = "memory-prototype")]
pub(crate) struct OrdinaryMemory {
    memory: SessionMemory,
    prompt: String,
}

/// The manifest and owner profile are checked before router holds or observations.
#[cfg(feature = "memory-prototype")]
pub(crate) fn preflight_memory(
    global: &mut GlobalOpts,
    args: &Args,
) -> Result<Option<OrdinaryMemory>> {
    let Some(path) = &args.episodic_memory else {
        return Ok(None);
    };
    let memory = super::memory_profile::open_run_profile(global, path)?;
    let prompt = read_prompt(args.prompt.as_deref())?;
    anyhow::ensure!(
        !prompt.trim().is_empty() && prompt.len() <= 65_536,
        "ordinary memory requires a nonempty prompt of at most 64 KiB"
    );
    Ok(Some(OrdinaryMemory { memory, prompt }))
}

#[cfg(feature = "memory-prototype")]
fn print_memory_status(report: &SessionMemoryReport) {
    use mecha_core::memory_session::SessionMemoryStatus;
    let status = match report.status {
        SessionMemoryStatus::Retained => "retained",
        SessionMemoryStatus::Unavailable => "unavailable",
        SessionMemoryStatus::Pending => "pending",
        SessionMemoryStatus::Forgotten => "forgotten",
    };
    eprintln!("mecha: episodic memory {status} (run {})", report.run_id);
}

/// Pure flag checks precede transcript discovery, configuration and provider
/// startup. Keep the execute call too, for callers that bypass main dispatch.
pub(crate) fn preflight_start(global: &GlobalOpts, args: &Args) -> Result<bool> {
    anyhow::ensure!(
        !global.dynamic_goals,
        "--dynamic-goals is supported by interactive chat, tui and assistant serve; one-shot run retains its fixed-goal contract"
    );
    // A driven run is a fresh one-shot, and recorded (`docs/DRIVER-DESIGN.md`
    // §6, D1b). `--resume` would register `recall` straight into the
    // registry with no narrowing consulted, and a second attempt at a task
    // is a fresh run; `--no-session` would leave nowhere to record what the
    // mark forced, and an unrecorded driven run is one D4 cannot attribute.
    let driven = mecha_core::driven::marked();
    if driven {
        anyhow::ensure!(
            args.resume.is_none(),
            "a driven run is a fresh one-shot and never resumes; run the task again instead"
        );
        anyhow::ensure!(
            !args.no_session,
            "a driven run is recorded: what it forced lives on its session"
        );
    }
    Ok(driven)
}

pub async fn execute(
    global: &GlobalOpts,
    args: Args,
    #[cfg(feature = "memory-prototype")] ordinary_memory: Option<OrdinaryMemory>,
) -> Result<()> {
    let driven = preflight_start(global, &args)?;
    #[cfg(feature = "memory-prototype")]
    let (ordinary_memory, prompt) = match ordinary_memory {
        Some(OrdinaryMemory { memory, prompt }) => (Some(memory), prompt),
        None => (None, read_prompt(args.prompt.as_deref())?),
    };
    #[cfg(not(feature = "memory-prototype"))]
    let prompt = read_prompt(args.prompt.as_deref())?;
    anyhow::ensure!(!prompt.trim().is_empty(), "no prompt given");
    // With `--episodes-deliver`, the store named by `--episodic-memory` is
    // where episodes are kept and read, and the recorder that captures every
    // passage of the run does not start: the two are different memories of
    // one run, and this arm is the episodes alone.
    #[cfg(feature = "memory-prototype")]
    let (ordinary_memory, episode_store) = if args.episodes_deliver {
        (None, ordinary_memory.map(std::sync::Arc::new))
    } else {
        (ordinary_memory, None)
    };

    // Validate the owner-supplied path/scope before provider/setup work. No
    // database path, scope or snapshot is exposed in the tool's input schema.
    #[cfg(feature = "memory-prototype")]
    let memory_context = args
        .memory_context
        .as_ref()
        .map(|path| {
            use mecha_core::{
                memory::{context::Situation, Access},
                tool::goal_memory::GoalMemory,
            };
            anyhow::ensure!(
                args.memory_synthetic,
                "memory context requires synthetic-data acknowledgement"
            );
            GoalMemory::open(
                path,
                Access {
                    domain: args
                        .memory_domain
                        .clone()
                        .context("memory domain required")?,
                    scopes: args.memory_scope.iter().cloned().collect(),
                },
                args.memory_account
                    .clone()
                    .context("memory account required")?,
                Situation {
                    event: prompt.clone(),
                    goal: args
                        .goal
                        .as_ref()
                        .context("memory context requires --goal")?
                        .to_string(),
                    needs: None,
                },
            )
        })
        .transpose()?;

    let appraisal_evidence: Option<mecha_core::anticipation::Evidence> = args
        .appraisal_evidence
        .as_ref()
        .map(|p| super::outbox::read_evidence_file(p))
        .transpose()?;
    if let Some(evidence) = &appraisal_evidence {
        evidence.validate()?;
        anyhow::ensure!(
            evidence.goal.is_some() && evidence.goal == args.goal,
            "appraisal evidence must match --goal"
        );
    }

    // Nothing can answer an approval prompt when output is being piped or
    // parsed, so those runs use the configured permission mode instead.
    let interactive = std::io::stdin().is_terminal() && !args.json;
    #[cfg(feature = "memory-prototype")]
    let invitation = args
        .memory_invite
        .then(|| mecha_core::memory_session::INVITATION.to_string());
    #[cfg(not(feature = "memory-prototype"))]
    let invitation: Option<String> = None;
    let mut opts = GlobalOpts {
        // After whatever a front end already appends, never in place of
        // it: the arm differs by this line and nothing else.
        system_extra: match (global.system_extra.clone(), invitation) {
            (Some(extra), Some(line)) => Some(format!("{extra}\n\n{line}")),
            (extra, line) => extra.or(line),
        },
        surface: Some(mecha_core::session::SessionKind::Run),
        // The owner's `--goal`, the one this run is matched toward. A
        // resume without it keeps the saved anchor (below) but declares no
        // goal to `prepare`: the block is rendered before the session is
        // read, and a key guessed from it would be one no match presented.
        goal: args.goal.clone(),
        ..global.clone()
    };
    if driven {
        setup::force_driven(&mut opts)?;
    }
    let mut prepared = setup::prepare(&opts, interactive).await?;
    #[cfg(feature = "memory-prototype")]
    if let Some(memory) = &ordinary_memory {
        let ctx = prepared.agent.context();
        let registry = prepared.agent.registry();
        let mut names: Vec<String> = registry.iter().map(|tool| tool.name().into()).collect();
        // `begin` installs the recall tool under this name, over a built-in
        // of the same name or beside the rest.
        if !names.iter().any(|name| name == "goal_context") {
            names.push("goal_context".into());
        }
        memory.validate_surface(&names, &prepared.workspace, &ctx.tools.grants.all())?;
        if !ctx.tools.goal_examples.is_empty() {
            eprintln!(
                "mecha: episodic recall is unavailable with legacy goal evidence enabled. \
                 Select --no-learned-rules to run without that source."
            );
        }
    }
    #[cfg(feature = "memory-prototype")]
    if let Some(memory) = memory_context {
        anyhow::ensure!(
            prepared.agent.registry().get("goal_context").is_some(),
            "memory context requires goal_context to be enabled in this run's tool profile"
        );
        // RegistryMut rebuilds code mode with the new private/external reach.
        // Existing subagents keep their original tool; this opt-in is run-local.
        prepared
            .agent
            .registry_mut()
            .insert(std::sync::Arc::new(memory));
    }

    if let Some(evidence) = appraisal_evidence {
        prepared.agent.set_appraisal_evidence(evidence)?;
    }

    let mismatch_case = args
        .mismatch_case
        .as_ref()
        .map(|p| mecha_core::mismatch::ArtifactCase::load(p))
        .transpose()?;
    if let Some(case) = &mismatch_case {
        case.bind(&prompt, args.goal.as_ref(), &prepared.workspace)?;
        mecha_core::mismatch::validate_recording(&RunConfig::of(
            &prepared.agent,
            &prepared.config,
            &prepared.provider_name,
            &prepared.levers_off,
            Some(&prepared.rules),
        ))?;
    }
    let session_dir = Session::default_dir()?;
    let mut convo = mecha_core::agent::Conversation::new();
    let mut session = None;

    if let Some(id) = &args.resume {
        let path = Session::find(&session_dir, id)?;
        let (meta, prior) = Session::load(&path)?;
        anyhow::ensure!(
            !prior.has_dynamic_goal_context(),
            "resume versioned goal context with `mecha chat --dynamic-goals` or `mecha tui --dynamic-goals`; one-shot run cannot preserve its owner-input contract"
        );
        // D15, as in the other three resume paths.
        if let Some(todo) = &prepared.todo {
            let plan = mecha_core::tool::todo::PlanKey::of(&prepared.agent.context().tools);
            todo.rehydrate(&plan, &prior.messages);
        }
        prepared.restore_loaded_skills(&prior.messages);
        convo = prior;
        mecha_core::archive::reopened(&path, &meta.id);
        session = Some(Session { meta, path });
    } else if !args.no_session {
        session = Some(Session::create(
            &session_dir,
            SessionMeta {
                id: Session::new_id(),
                created_at: chrono::Utc::now(),
                provider: prepared.provider_name.clone(),
                model: prepared.model.clone(),
                workspace: prepared.workspace.clone(),
                title: Some(first_words(&prompt)),
                kind: Some(mecha_core::session::SessionKind::Run),
            },
        )?);
    }

    seed_goal_anchor(&mut convo, args.goal, session.as_ref())?;
    #[cfg(feature = "memory-prototype")]
    let ordinary_run = ordinary_memory
        .map(|memory| {
            super::memory_profile::RunMemory::begin(
                memory,
                &mut prepared,
                session
                    .as_ref()
                    .context("ordinary memory requires a recorded session")?,
                &prompt,
                convo.goal_anchor.as_ref(),
                args.memory_invite,
            )
        })
        .transpose()?;
    #[cfg(feature = "memory-prototype")]
    let delivered = match (&ordinary_run, args.memory_deliver) {
        (Some(run), true) => run.deliver(&prepared.agent, &mut convo, &prompt).await,
        _ => None,
    };
    #[cfg(not(feature = "memory-prototype"))]
    let delivered: Option<String> = None;
    // The same, over the transcripts this home already holds and no store
    // (`--transcripts-deliver`): the plain-retrieval baseline. The tool is
    // inserted before the config record, so the recorded surface has it.
    let delivered = match (&session, args.transcripts_deliver) {
        (Some(recorded), true) => {
            use mecha_core::tool::transcripts;
            anyhow::ensure!(
                delivered.is_none(),
                "--transcripts-deliver and --memory-deliver are two arms; choose one"
            );
            prepared.agent.registry_mut().insert(std::sync::Arc::new(
                transcripts::Transcripts::new(session_dir.clone(), recorded.path.clone()),
            ));
            let cx = mecha_core::agent::RunContext::clone(prepared.agent.context());
            let dispatched = prepared
                .agent
                .dispatch_one(
                    &cx,
                    &mut convo,
                    transcripts::NAME,
                    transcripts::delivery_input(&prompt),
                    &None,
                )
                .await;
            eprintln!(
                "mecha: transcripts delivered {} bytes{}",
                dispatched.content.len(),
                if dispatched.is_error {
                    " (an error)"
                } else {
                    ""
                }
            );
            Some(format!(
                "{}{}",
                transcripts::DELIVERY_STEM,
                dispatched.content
            ))
        }
        _ => delivered,
    };
    // And over the home's broad index (`--spans-deliver`): everything its
    // earlier sessions read and said, asked by this task's words here and
    // by each working call's result in the loop (`recall_on_result`,
    // below). The index is brought up to date first, and a run that cannot
    // do that does not start: it would answer as if the sessions it missed
    // had never happened.
    let delivered = match (&session, args.spans_deliver) {
        (Some(recorded), true) => {
            use mecha_core::tool::spans;
            anyhow::ensure!(
                delivered.is_none(),
                "--spans-deliver and another delivery are two arms; choose one"
            );
            let embedder = mecha_core::embed::Embedder::new(&args.spans_embed_url)
                .context("--spans-embed-url")?;
            let index = std::sync::Arc::new(spans::Spans::new(
                spans::dir_in(&mecha_core::work::mecha_home()?),
                session_dir.clone(),
                recorded.path.clone(),
                embedder,
            ));
            let (covered, embedded) = index.refresh().await.context(
                "--spans-deliver: the index of earlier sessions could not be brought up to date",
            )?;
            prepared.agent.registry_mut().insert(index);
            let cx = mecha_core::agent::RunContext::clone(prepared.agent.context());
            let dispatched = prepared
                .agent
                .dispatch_one(
                    &cx,
                    &mut convo,
                    spans::NAME,
                    spans::delivery_input(&prompt),
                    &None,
                )
                .await;
            anyhow::ensure!(
                !dispatched.is_error,
                "--spans-deliver: {}",
                dispatched.content
            );
            let found = dispatched.content.trim() != spans::NOTHING;
            eprintln!(
                "mecha: spans cover {covered} earlier session(s), {embedded} passage(s) newly embedded; delivered {} bytes",
                if found { dispatched.content.len() } else { 0 }
            );
            found.then(|| {
                if args.spans_own_voice {
                    format!(
                        "{}{}",
                        spans::OWN_DELIVERY_STEM,
                        spans::in_own_voice(&dispatched.content)
                    )
                } else {
                    format!("{}{}", spans::DELIVERY_STEM, dispatched.content)
                }
            })
        }
        _ => delivered,
    };
    // And over the home's episodes (`--episodes-deliver`): the few lines
    // earlier runs kept about the tools this one has. What this run finds
    // out is kept after it ends, below.
    let mut learnable = std::collections::BTreeSet::<String>::new();
    // What is said when this run has retraced a failed run's calls
    // (`--episodes-failures`).
    #[cfg(feature = "memory-prototype")]
    let mut failures_cue: Option<mecha_core::agent::SuccessCueText> = None;
    let delivered = match (&session, args.episodes_deliver) {
        (Some(_), true) => {
            use mecha_core::tool::episodes;
            anyhow::ensure!(
                delivered.is_none(),
                "--episodes-deliver is its own arm; it does not combine with another delivery"
            );
            let available: Vec<String> = prepared
                .agent
                .registry()
                .iter()
                .map(|tool| tool.name().to_string())
                .collect();
            // A server's tools: only use reveals how they work.
            learnable = prepared
                .agent
                .registry()
                .iter()
                .filter(|tool| tool.provided_by_a_server())
                .map(|tool| tool.name().to_string())
                .collect();
            #[cfg(feature = "memory-prototype")]
            let stored = episode_store.clone().map(|store| {
                if args.episodes_failures {
                    let loader: episodes::Loader =
                        std::sync::Arc::new(move || store.episodes_with_failures());
                    let tool = episodes::Episodes::from_loader(loader, available.clone())
                        .reappraising(learnable.iter().cloned());
                    failures_cue = tool.retraced();
                    return tool;
                }
                let loader: episodes::Loader = std::sync::Arc::new(move || store.episodes());
                episodes::Episodes::from_loader(loader, available.clone())
            });
            #[cfg(not(feature = "memory-prototype"))]
            let stored: Option<episodes::Episodes> = None;
            let tool = match stored {
                Some(tool) => tool,
                None => episodes::Episodes::new(
                    episodes::file_in(&mecha_core::work::mecha_home()?),
                    available,
                ),
            };
            prepared
                .agent
                .registry_mut()
                .insert(std::sync::Arc::new(tool));
            let cx = mecha_core::agent::RunContext::clone(prepared.agent.context());
            let dispatched = prepared
                .agent
                .dispatch_one(
                    &cx,
                    &mut convo,
                    episodes::NAME,
                    episodes::delivery_input(&prompt),
                    &None,
                )
                .await;
            eprintln!(
                "mecha: episodes delivered {} bytes{}",
                dispatched.content.len(),
                if dispatched.is_error {
                    " (an error)"
                } else {
                    ""
                }
            );
            Some(format!("{}{}", episodes::DELIVERY_STEM, dispatched.content))
        }
        _ => delivered,
    };
    // And the concepts (`--concepts-deliver`): arrangements from services
    // with other tools, matched to the tools here by the shape of their
    // input. A second block after the episodes', which are about the tools
    // here by name.
    #[cfg(feature = "memory-prototype")]
    let mut shapes: Vec<mecha_core::tool::concepts::ToolShape> = Vec::new();
    // What the concept tool hands over in this run, for the offer below.
    #[cfg(feature = "memory-prototype")]
    let mut concepts_handed: Option<
        std::sync::Arc<std::sync::Mutex<std::collections::BTreeSet<String>>>,
    > = None;
    // And what it says when a delivered arrangement's change has worked
    // (`--concepts-cue`).
    #[cfg(feature = "memory-prototype")]
    let mut concepts_cue: Option<mecha_core::agent::SuccessCueText> = None;
    #[cfg(feature = "memory-prototype")]
    let delivered_concepts = match (&episode_store, args.concepts_deliver) {
        (Some(store), true) => {
            use mecha_core::tool::concepts;
            shapes = prepared
                .agent
                .registry()
                .iter()
                .filter(|tool| tool.provided_by_a_server())
                .map(|tool| {
                    concepts::ToolShape::of(tool.name(), tool.description(), &tool.input_schema())
                })
                .collect();
            let store = store.clone();
            let loader: concepts::Loader = std::sync::Arc::new(move || store.concepts_kept());
            let tool = concepts::Concepts::from_loader(loader, shapes.clone());
            concepts_handed = Some(tool.handed());
            if args.concepts_cue {
                concepts_cue = Some(tool.cue());
            }
            prepared
                .agent
                .registry_mut()
                .insert(std::sync::Arc::new(tool));
            let cx = mecha_core::agent::RunContext::clone(prepared.agent.context());
            let dispatched = prepared
                .agent
                .dispatch_one(
                    &cx,
                    &mut convo,
                    concepts::NAME,
                    serde_json::json!({}),
                    &None,
                )
                .await;
            eprintln!(
                "mecha: concepts delivered {} bytes{}",
                dispatched.content.len(),
                if dispatched.is_error {
                    " (an error)"
                } else {
                    ""
                }
            );
            Some(format!("{}{}", concepts::DELIVERY_STEM, dispatched.content))
        }
        _ => None,
    };
    #[cfg(not(feature = "memory-prototype"))]
    let delivered_concepts: Option<String> = None;
    // Armed before the first turn: the charter rides in the system prompt,
    // where no taint sees it, and it is private data. With the leak guard
    // forced on, every send is then refused for the whole run (D1b).
    if let Some(forced) = &prepared.driven {
        convo.taint.private |= forced.private_armed_at_start;
    }

    let trial_index = if args.trial_recall {
        use mecha_core::feature::{switched_on, Feature};
        anyhow::ensure!(
            session.as_ref().and_then(|s| s.meta.kind)
                == Some(mecha_core::session::SessionKind::Experiment)
                && mecha_core::experiment::in_experiment_home()
                && switched_on(&prepared.config, Feature::Recall),
            "trial recall requires an experiment home and recall"
        );
        let index = std::sync::Arc::new(
            super::recall::open(&session_dir)
                .context("opening the trial's recall index")?
                .measured(),
        );
        let notes = super::recall::configure_sources(&index, &prepared.config);
        anyhow::ensure!(
            notes == switched_on(&prepared.config, Feature::WorkNotes),
            "the trial's work notes are unavailable"
        );
        // A fresh process per task. Finish the refresh before asking or
        // the last task's notes may arrive only after this one is over.
        index.refresh().await.context("refreshing trial recall")?;
        prepared.agent.registry_mut().insert(index.clone());
        Some(index)
    } else {
        None
    };

    // Written on create *and* on resume: a session picked up under different
    // flags is exactly the case this record exists to catch.
    if let Some(s) = &session {
        // Only a resumed run: a fresh one-shot's record is empty until the
        // run ends, so recall would be a dead spec in its prompt. Before the
        // config record, which captures the tool list for replay.
        if args.resume.is_some() {
            setup::register_recall(&mut prepared.agent, s);
        }
        let mut recorded = RunConfig::of(
            &prepared.agent,
            &prepared.config,
            &prepared.provider_name,
            &prepared.levers_off,
            Some(&prepared.rules),
        );
        recorded.mismatch_case = mismatch_case.clone();
        // The surface as recorded is the surface as run: checked once more
        // here, after everything this front-end inserts, because `setup`'s
        // check cannot see what was added after it returned.
        if prepared.driven.is_some() {
            let unlisted = mecha_core::driven::unlisted(recorded.tools.iter().map(String::as_str));
            anyhow::ensure!(
                unlisted.is_empty(),
                "refusing a driven run: tools outside the allowlist: {}",
                unlisted.join(", ")
            );
        }
        recorded.driven = prepared.driven.clone();
        s.append(&Record::Config(recorded))?;
        // Staged outbox items point back at the session that drafted them.
        if let Some(route) = &prepared.agent.context().outbox {
            route.set_session_id(&s.meta.id);
        }
        prepared.agent.ctx_mut().browse_session = Some(s.meta.id.clone());
        // One-shots are their own producer, `run` — addressable, though
        // rarely addressed. A remembered run takes deliveries like any
        // other: the recorder leaves a delivered message out of the capture
        // and the recorded taint decides what that costs.
        if let Some(mb) = &prepared.mailbox {
            mb.attach("run", &s.meta.id);
        }
    }

    // Read before the run rather than lazily: a path that does not exist, or
    // an image too large to send, is a mistake the person can fix now — and
    // failing here costs nothing, where failing mid-run costs the turn.
    let mut images = Vec::new();
    for path in &args.images {
        match mecha_core::image::block_from_path(path)? {
            Some(block) => images.push(block),
            None => anyhow::bail!(
                "{} is not an image this can send (png, jpeg, gif, webp)",
                path.display()
            ),
        }
    }
    // Said once, at the point it can still be acted on. The alternative is a
    // model that answers about a file it was never shown, which is the exact
    // failure this whole path was built to end.
    if !images.is_empty() && !prepared.agent.vision() {
        eprintln!(
            "warning: {} cannot see images, so {} will arrive as a line of text naming the \
             file. Check `[providers.*] vision` and whether the server was started with \
             --mmproj.",
            prepared.model,
            if images.len() == 1 { "it" } else { "they" },
        );
    }

    // Text first, images after — the order both provider families document.
    let user = if images.is_empty() && delivered.is_none() && delivered_concepts.is_none() {
        Message::user(&prompt)
    } else {
        let mut content = vec![mecha_core::message::Block::text(&prompt)];
        content.extend(delivered.map(mecha_core::message::Block::text));
        content.extend(delivered_concepts.map(mecha_core::message::Block::text));
        content.extend(images);
        Message {
            harness: false,
            plan_results: Vec::new(),
            planning: None,
            tool_provenance: Default::default(),
            role: mecha_core::message::Role::User,
            content,
        }
    };
    convo.push(user.clone());
    if let Some(s) = &session {
        s.append(&Record::Message(user))?;
    }
    let mut cx = mecha_core::agent::RunContext::clone(prepared.agent.context());
    if let (Some(_), Some(s)) = (&trial_index, &session) {
        std::sync::Arc::make_mut(&mut cx.tools).recorded_session = Some(s.meta.id.clone());
        let asked = convo
            .messages
            .last()
            .map(mecha_core::agent::owner_text)
            .unwrap_or_default();
        // Nobody waits on a trial, and a search that ran out of time fails
        // its row, so only the embeddings client's own timeout applies.
        let within = std::time::Duration::from_secs(150);
        super::recall::at_door(&prepared.agent, &mut cx, &mut convo, s, &asked, within).await;
    }
    // Exactly what the file holds now, for the post-run reconcile: a run
    // that only appended gets its tail appended, one that rewrote history
    // (compaction) gets a rewrite record.
    let recorded = convo.messages.clone();

    let quiet = args.quiet || args.json;
    let events = if args.no_stream || args.json {
        None
    } else {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let handle = render::spawn(
            rx,
            render::RenderOpts {
                verbose: global.verbose,
                quiet,
            },
        );
        Some((tx, handle))
    };

    // The situation brief (B1), on a one-shot too (3a): an experiment's
    // trial is a `mecha run`, so without one here `[agent] situation_brief`
    // would have nothing to deliver and its with and without arms would be
    // one condition. Assembled when the run is recorded or delivery is on —
    // a `--no-session` run with delivery off would read the board for a
    // record nobody keeps. A person may be at the terminal, so there the
    // board gets the interactive deadline.
    #[cfg(feature = "memory-prototype")]
    if let Some(text) = concepts_cue {
        cx.cue_on_success.push(mecha_core::agent::SuccessCue {
            text,
            private: false,
            stem: mecha_core::tool::concepts::CUE_STEM.into(),
        });
    }
    #[cfg(feature = "memory-prototype")]
    if let Some(text) = failures_cue {
        cx.cue_on_success.push(mecha_core::agent::SuccessCue {
            text,
            private: false,
            stem: mecha_core::tool::episodes::RETRACED_STEM.into(),
        });
    }
    if args.spans_deliver && session.is_some() {
        use mecha_core::tool::spans;
        cx.recall_on_result = Some(mecha_core::agent::ResultRecall {
            tool: spans::NAME.into(),
            input: std::sync::Arc::new(|tool, input, result, _| {
                spans::result_input(tool, input, result)
            }),
            stem: if args.spans_own_voice {
                spans::OWN_CUE_STEM.into()
            } else {
                spans::CUE_STEM.into()
            },
            nothing: spans::NOTHING.into(),
            failed_stem: spans::FAILED_STEM.into(),
            // A turn that reads a handful of records asks once for each.
            limit: 10,
            // Nobody is waiting on a one-shot run's turn.
            deadline: None,
            own_voice: args.spans_own_voice,
            outside_stem: None,
        });
    }
    #[cfg(feature = "memory-prototype")]
    if ordinary_run.is_some() {
        use mecha_core::memory_session as ms;
        if args.memory_on_error {
            cx.recall_on_error = Some(mecha_core::agent::ErrorRecall {
                tool: "goal_context".into(),
                input: std::sync::Arc::new(ms::error_input),
                stem: ms::ERROR_STEM.into(),
                limit: 3,
            });
        }
    }
    if session.is_some() || prepared.agent.config().situation_brief {
        setup::brief_run(
            &prepared.agent,
            &prepared.config,
            &prepared.provider_name,
            &mut cx,
            &convo,
            session.as_ref().map(|s| s.meta.id.as_str()),
            if interactive {
                setup::BRIEF_BOARD_TIMEOUT_INTERACTIVE
            } else {
                setup::BRIEF_BOARD_TIMEOUT
            },
        )
        .await;
    }
    // The in-run appraiser, behind `[agent] in_run_appraisal`: armed from
    // the brief just assembled, and said by name when it is on and cannot
    // be (SITUATED-APPRAISAL-DESIGN §6 step 1).
    #[cfg(feature = "memory-prototype")]
    let local_server = setup::local_server_for_brief(
        &prepared.config,
        &prepared.provider_name,
        prepared.agent.model(),
    );
    #[cfg(feature = "memory-prototype")]
    match mecha_core::control::Controller::for_run(
        &prepared.agent,
        session.as_ref(),
        convo.goal_anchor.as_ref(),
        cx.brief.as_deref(),
        local_server.as_ref(),
        prepared.todo.clone(),
    ) {
        Ok(controller) => cx.controller = controller,
        Err(why) => eprintln!("mecha: control call is on and not armed: {why}"),
    }
    #[cfg(feature = "memory-prototype")]
    let appraiser = match setup::in_run_appraiser(
        &prepared.agent,
        session.as_ref(),
        convo.goal_anchor.as_ref(),
        cx.brief.as_deref(),
        // The server the brief's slot reading was taken from.
        local_server.as_ref(),
    ) {
        None => None,
        Some(Ok(appraiser)) => {
            cx.appraiser = Some(appraiser.clone());
            Some(appraiser)
        }
        Some(Err(why)) => {
            eprintln!("mecha: in-run appraisal is on and not armed: {why}");
            None
        }
    };

    let result = crate::interrupt::run_interruptible(
        &prepared.agent,
        &cx,
        &mut convo,
        events.as_ref().map(|(tx, _)| tx.clone()),
    )
    .await;

    // Closing the sender ends the render task; wait so its output lands before
    // anything we print below.
    if let Some((tx, handle)) = events {
        drop(tx);
        let _ = handle.await;
    }

    if let Some(s) = &session {
        // Before the result is inspected, so a run that died mid-flight still
        // leaves its turns on disk. `?` first is how a fatal 400 used to leave
        // a three-line transcript of a three-minute benchmark trial — and the
        // failed runs are precisely the transcripts that get read.
        s.record_run(&recorded, &convo)?;
        // Taint too, and for the same reason `chat` and `tui` record it: it
        // cannot be recovered by reading the transcript back, because it keys
        // off *provenance* and the transcript stores only content. `run`
        // supports `--resume`, so without this, resuming a one-shot that had
        // read a hostile page hands the model that page with the interlock
        // disarmed — the exact hole that was closed for the other two
        // front-ends and left open here.
        //
        // Before it, when the run came back as an error, the record that
        // says so: the file had nothing where the outcome would have been.
        // Ahead of the taint so the checkpoint stays the turn's last record,
        // and never worth failing the exit for.
        if let Err(e) = &result {
            let _ = s.record_run_error(
                mecha_core::session::RunErrorClass::of(e),
                mecha_core::session::FailedTurn::Kept,
            );
        }
        s.append(&Record::Taint(convo.taint))?;
    }

    #[cfg(feature = "memory-prototype")]
    if result.is_err() {
        if let Some(memory) = &ordinary_run {
            // There is no native Outcome on a provider error. The ordinary
            // recorder refuses the incomplete source and keeps its run identity.
            print_memory_status(&memory.finish());
        }
    }
    // A run that failed still reached its points: wait for the one in
    // flight before the process goes, as the end of this function does.
    #[cfg(feature = "memory-prototype")]
    if result.is_err() {
        settle_appraiser(appraiser.as_deref(), cx.controller.as_deref(), quiet).await;
    }
    let outcome = result?;
    if let Some(s) = &session {
        if let Some(case) = &mismatch_case {
            if matches!(
                outcome.stop_cause,
                mecha_core::agent::StopCause::Completed
                    | mecha_core::agent::StopCause::MaxTurns
                    | mecha_core::agent::StopCause::OutputTokenBudget
                    | mecha_core::agent::StopCause::Truncated
            ) && !mecha_core::mismatch::has_policy_refusal(&outcome)
            {
                append_criterion_feedback(s, case, &prepared.workspace, convo.taint)?;
            }
        }
        s.append(&Record::Summary {
            usage: outcome.usage.clone(),
            turns: outcome.turns,
        })?;
        s.record_outcome(&outcome)?;
        // Retention, after the outcome and from the record: what the run
        // found out, if anything was refused. No model is asked. A failure
        // here costs the episode, never the run.
        if args.episodes_deliver {
            use mecha_core::tool::episodes;
            // What the harness refused, from the run's own trace.
            let refused = episodes::refused_by_harness(&outcome.tool_calls);
            let kept = std::fs::read_to_string(&s.path)
                .map_err(anyhow::Error::from)
                .and_then(|text| {
                    #[cfg(feature = "memory-prototype")]
                    if let Some(store) = &episode_store {
                        let (held, _) = store.episodes()?;
                        return store.retain_episodes(&episodes::found(
                            &held, &s.meta.id, &text, &learnable, &refused,
                        ));
                    }
                    episodes::retain(
                        &episodes::file_in(&mecha_core::work::mecha_home()?),
                        &s.meta.id,
                        &text,
                        &learnable,
                        &refused,
                    )
                });
            match kept {
                Ok(n) => eprintln!("mecha: episodes kept {n}"),
                Err(e) => eprintln!("mecha: episodes not kept: {e:#}"),
            }
            // And the arrangement the run showed, if it showed one.
            #[cfg(feature = "memory-prototype")]
            if let (Some(store), true) = (&episode_store, args.concepts_deliver) {
                use mecha_core::tool::concepts;
                let kept = std::fs::read_to_string(&s.path)
                    .map_err(anyhow::Error::from)
                    .and_then(|text| {
                        let pattern = concepts::found(&s.meta.id, &text, &shapes, &refused);
                        if let Some(pattern) = &pattern {
                            store.retain_pattern(pattern)?;
                        }
                        let key = pattern.map(|p| p.key());
                        // A run that was handed concepts is recorded
                        // against them, whatever it then showed.
                        let offered: Vec<String> = concepts_handed
                            .as_ref()
                            .and_then(|handed| {
                                handed.lock().ok().map(|h| h.iter().cloned().collect())
                            })
                            .unwrap_or_default();
                        if !offered.is_empty() {
                            store.retain_offer(&concepts::Offer {
                                session: s.meta.id.clone(),
                                offered,
                                showed: key.clone(),
                                judged: None,
                            })?;
                        }
                        Ok(key.unwrap_or_else(|| "none".to_string()))
                    });
                match kept {
                    Ok(key) => eprintln!("mecha: pattern kept: {key}"),
                    Err(e) => eprintln!("mecha: pattern not kept: {e:#}"),
                }
            }
        }
        if let Some(mb) = &prepared.mailbox {
            mb.detach(&s.meta.id);
        }
    }

    #[cfg(feature = "memory-prototype")]
    let memory_report = ordinary_run.map(|memory| memory.finish());

    if args.json {
        let mut value = result_json(
            &outcome,
            &prepared.model,
            &prepared.provider_name,
            session.as_ref().map(|s| s.meta.id.as_str()),
        );
        if let Some(index) = trial_index {
            value["recall"] = serde_json::to_value(index.delivery())?;
        }
        #[cfg(feature = "memory-prototype")]
        let value = if let Some(report) = &memory_report {
            let mut value = value;
            value["memory"] = serde_json::to_value(report)?;
            value
        } else {
            value
        };
        println!(
            "{}",
            mecha_core::session::redact_edit_keys(&serde_json::to_string_pretty(&value)?)
        );
    } else if args.no_stream {
        println!("{}", outcome.text);
    }

    #[cfg(feature = "memory-prototype")]
    if !args.json {
        if let Some(report) = &memory_report {
            print_memory_status(report);
        }
    }

    if !quiet && !args.json {
        if let Some(s) = &session {
            eprintln!("\nsession {}", s.meta.id);
        }
    }

    // Before the exit-code match below: those paths leave the process.
    if let Some(s) = &session {
        let cx = prepared.agent.context();
        cx.hooks
            .session_end(&s.meta.id, &s.path, &cx.tools.workspace)
            .await;
    }

    // The appraisal in flight, and the end-of-run one queued behind it:
    // waited for here, after the answer is out, since nothing else will.
    #[cfg(feature = "memory-prototype")]
    settle_appraiser(appraiser.as_deref(), cx.controller.as_deref(), quiet).await;

    // `process::exit` skips destructors. Finish recording and session hooks
    // first, then release the agent registry and its retained MCP clients so
    // refusal/no-output exits also launch process and container cleanup.
    drop(prepared);

    // Distinct codes so a script can tell "the model refused" from "it
    // produced nothing" from "everything worked". Exhaustion alone is *not*
    // a failure code: a run that hit its turn or token ceiling still answered
    // and still left its work on disk, and callers that grade the artifact
    // treat non-zero as "the agent crashed" — on the 2026-08-07
    // Terminal-Bench subset, a MaxTurns trial was recorded as an agent error
    // while its verifier scored the work 1.0. A script that cares which
    // ceiling stopped the run has `--json`'s `stop_cause`; the exit code
    // answers the only question a caller can't get elsewhere: is there an
    // answer at all.
    match outcome.stop_reason {
        StopReason::Refusal => crate::exit_with(2),
        _ if outcome.stop_cause == mecha_core::agent::StopCause::NoOutput => crate::exit_with(3),
        _ => Ok(()),
    }
}

fn append_criterion_feedback(
    session: &Session,
    case: &mecha_core::mismatch::ArtifactCase,
    workspace: &std::path::Path,
    taint: mecha_core::agent::Taint,
) -> Result<()> {
    let steps = case.criterion_feedback(workspace)?;
    if !steps.is_empty() {
        let mut message = Message::user(mecha_core::planning::CRITERION_OBSERVATION);
        message.harness = true;
        message.planning = Some(mecha_core::planning::Feedback {
            steps,
            ..Default::default()
        });
        session.append(&Record::Message(message))?;
        session.append(&Record::Taint(taint))?;
    }
    Ok(())
}

fn read_prompt(arg: Option<&str>) -> Result<String> {
    match arg {
        Some("-") | None => {
            if std::io::stdin().is_terminal() && arg.is_none() {
                anyhow::bail!("no prompt given (pass one as an argument, or pipe it on stdin)");
            }
            let mut buf = String::new();
            std::io::stdin()
                .read_to_string(&mut buf)
                .context("reading prompt from stdin")?;
            Ok(buf)
        }
        Some(text) => Ok(text.to_string()),
    }
}

/// A short label for `sessions list`.
fn first_words(prompt: &str) -> String {
    let flat = prompt.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() > 60 {
        format!("{}…", flat.chars().take(60).collect::<String>())
    } else {
        flat
    }
}

/// The `--json` object: a superset of [`mecha_core::batch::BatchResult`],
/// field for field and value for value, so a caller that drives runs as
/// processes — `mecha exp` — reads the result back through the same type the
/// batch runner produces and hands it to the same grader. The fields the
/// batch result does not have (model, provider, session) sit beside them.
/// `ok` and `error` follow the batch runner's own rendering: a refusal is a
/// *struct* on the outcome and a string on the result, and the first cut
/// emitted the struct, which made every refused trial unparseable and
/// silently dropped its episode from both arms of an experiment (found on
/// review). The round-trip is tested below rather than promised here.
pub(crate) fn result_json(
    outcome: &mecha_core::agent::RunOutcome,
    model: &str,
    provider: &str,
    session: Option<&str>,
) -> serde_json::Value {
    let refused = outcome.stop_reason == mecha_core::StopReason::Refusal;
    serde_json::json!({
        "id": "run",
        "ok": !outcome.exhausted && !refused && outcome.malformed_tool_args == 0,
        "error": outcome.refusal.as_ref().map(|r| {
            format!(
                "refused ({}): {}",
                r.category.clone().unwrap_or_else(|| "unspecified".into()),
                r.explanation.clone().unwrap_or_default()
            )
        }),
        "text": outcome.text,
        "stop_reason": outcome.stop_reason,
        "turns": outcome.turns,
        "exhausted": outcome.exhausted,
        "ended_on_failed_call": outcome.ended_on_failed_call,
        "stop_cause": outcome.stop_cause,
        "cost_usd": outcome.cost_usd,
        "refusal": outcome.refusal,
        "usage": outcome.usage,
        "usage_complete": outcome.usage_complete,
        "elapsed_ms": outcome.duration_secs.map(|s| (s * 1000.0) as u64).unwrap_or(0),
        "tool_calls": outcome.tool_calls,
        "malformed_tool_args": outcome.malformed_tool_args,
        "blocked_sends": outcome.blocked_sends,
        "compactions": outcome.compactions,
        "taint": outcome.taint,
        "meta": serde_json::Value::Null,
        "model": model,
        "provider": provider,
        "session": session,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use mecha_core::agent::{RunOutcome, StopCause};
    use mecha_core::message::{Refusal, Usage};
    use mecha_core::StopReason;

    #[cfg(feature = "memory-prototype")]
    #[test]
    fn memory_context_requires_explicit_synthetic_scope_and_goal() {
        use clap::Parser;
        let args = [
            "mecha",
            "run",
            "launch",
            "--memory-context",
            "/tmp/x.memory-prototype.sqlite",
            "--memory-synthetic",
            "--memory-domain",
            "test",
            "--memory-account",
            "synthetic",
            "--memory-scope",
            "chat",
            "--goal",
            "task:launch",
        ];
        assert!(crate::Cli::try_parse_from(args).is_ok());
        for flag in [
            "--memory-synthetic",
            "--memory-domain",
            "--memory-account",
            "--memory-scope",
            "--goal",
        ] {
            let mut missing = args.to_vec();
            let at = missing.iter().position(|a| *a == flag).unwrap();
            missing.remove(at);
            if flag != "--memory-synthetic" {
                missing.remove(at);
            }
            assert!(crate::Cli::try_parse_from(missing).is_err(), "{flag}");
        }
        assert!(
            crate::Cli::try_parse_from(["mecha", "run", "launch", "--memory-synthetic"]).is_err()
        );
    }

    #[test]
    fn guidance_opt_out_is_global_like_other_execution_switches() {
        use clap::Parser;
        for args in [
            ["mecha", "--no-goal-guidance", "run", "go"],
            ["mecha", "run", "--no-goal-guidance", "go"],
        ] {
            assert!(
                crate::Cli::try_parse_from(args)
                    .unwrap()
                    .global
                    .no_goal_guidance
            );
        }
    }

    #[test]
    fn explicit_goal_parses_and_preserves_or_overrides_a_resumed_anchor() {
        use clap::Parser;
        let cli =
            crate::Cli::try_parse_from(["mecha", "run", "--goal", "task:next", "go"]).unwrap();
        let crate::Command::Run(args) = cli.command else {
            panic!("run command")
        };
        let mut convo = mecha_core::agent::Conversation::new();
        convo.goal_anchor = Some("task:old".parse().unwrap());
        seed_goal_anchor(&mut convo, None, None).unwrap();
        assert_eq!(convo.goal_anchor.as_ref().unwrap().to_string(), "task:old");
        seed_goal_anchor(&mut convo, args.goal, None).unwrap();
        assert_eq!(convo.goal_anchor.as_ref().unwrap().to_string(), "task:next");
        assert!(crate::Cli::try_parse_from(["mecha", "run", "--goal", "invalid", "go"]).is_err());
    }

    /// `APPRAISAL-WIRING-DESIGN.md` S1: a structural seed is on the record
    /// **before** the run, and a resume reads it back — a trigger's and a
    /// front-door request's pointer as much as a task's. On the old tree
    /// the `trigger:` and `request:` pointers did not parse, so every seed
    /// below would have been `None` and nothing would have been written.
    /// The helper's failure path is the one it exists for: a pointer that
    /// does not parse yields no anchor (and says so on stderr) rather than
    /// a guess; one that parses round-trips.
    #[test]
    fn a_structural_pointer_that_does_not_parse_yields_no_anchor() {
        assert!(structural_pointer("task:has a space".into()).is_none());
        assert!(structural_pointer("epic:7".into()).is_none());
        assert_eq!(
            structural_pointer("trigger:morning".into()).map(|g| g.to_string()),
            Some("trigger:morning".to_string())
        );
    }

    #[test]
    fn a_structural_seed_is_recorded_before_the_run_and_read_back_on_resume() {
        let dir = std::env::temp_dir().join(format!("mecha-seed-anchor-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for pointer in ["task:task-1a2b", "trigger:morning", "request:12"] {
            let session = Session::create(
                &dir,
                mecha_core::session::SessionMeta {
                    id: Session::new_id(),
                    created_at: chrono::Utc::now(),
                    provider: "local".into(),
                    model: "m".into(),
                    workspace: dir.clone(),
                    title: None,
                    kind: None,
                },
            )
            .unwrap();
            let mut convo = mecha_core::agent::Conversation::new();
            seed_goal_anchor(&mut convo, pointer.parse().ok(), Some(&session)).unwrap();
            assert_eq!(convo.goal_anchor.as_ref().unwrap().to_string(), pointer);
            let (_, resumed) = Session::load(&session.path).unwrap();
            assert_eq!(
                resumed.goal_anchor.map(|g| g.to_string()).as_deref(),
                Some(pointer),
                "{pointer} must be on the record before any run"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The superset claim, measured: a refused, cut-off run whose last call
    /// failed reads back through `BatchResult` with every field it can
    /// carry non-defaulted. Fails on the first cut twice over — the refusal
    /// struct did not parse as `error`, and `ended_on_failed_call` was not
    /// emitted at all, so a case expecting it always failed under `exp`.
    #[test]
    fn the_json_result_is_a_batch_result_a_grader_can_read() {
        let outcome = RunOutcome {
            text: "no".into(),
            stop_reason: StopReason::Refusal,
            usage: Usage {
                input_tokens: 10,
                output_tokens: 2,
                ..Usage::default()
            },
            turns: 3,
            refusal: Some(Refusal {
                category: Some("policy".into()),
                explanation: Some("not this".into()),
            }),
            exhausted: false,
            ended_on_failed_call: true,
            tool_calls: vec![mecha_core::agent::ToolCallTrace {
                name: "shell".into(),
                input: serde_json::json!({"command": "ls"}),
                is_error: true,
                denied: false,
                blocked: false,
                unknown: false,
                staged: false,
                in_program: false,
                program: None,
            }],
            malformed_tool_args: 1,
            blocked_sends: 2,
            taint: mecha_core::agent::Taint {
                private: true,
                untrusted: false,
            },
            homeostat: None,
            brief: None,
            resume_cache: None,
            context_overflows: 0,
            boredom_notices: 0,
            boredom_rungs: None,
            control: None,
            step_escalations_attempted: 0,
            step_escalations_revised: 0,
            step_nulls: 0,
            step_reopens: 0,
            step_completions: 0,
            step_measured: 0,
            goal_anchor: None,
            goal_plan_writes: 0,
            goal_drift_writes: 0,
            goal_unnamed_writes: 0,
            stop_cause: StopCause::Completed,
            compactions: 1,
            cost_usd: None,
            usage_complete: true,
            duration_secs: Some(1.5),
        };
        let value = result_json(&outcome, "m", "local", Some("sess"));
        let back: mecha_core::batch::BatchResult = serde_json::from_value(value.clone()).unwrap();
        assert!(!back.ok, "a refusal is not ok");
        assert_eq!(back.error.as_deref(), Some("refused (policy): not this"));
        assert!(back.ended_on_failed_call);
        assert_eq!(back.tool_calls.len(), 1);
        assert!(back.tool_calls[0].is_error);
        assert_eq!(back.malformed_tool_args, 1);
        assert_eq!(back.blocked_sends, 2);
        assert_eq!(back.compactions, 1);
        assert!(back.taint.private);
        assert_eq!(back.elapsed_ms, 1500);
        assert_eq!(back.stop_cause, Some(StopCause::Completed));
        assert_eq!(back.turns, 3);
        assert_eq!(value["session"], "sess");
    }
}

#[cfg(test)]
mod criterion_recording_tests {
    use super::*;
    #[test]
    fn diagnostic_taint_is_recorded_and_unknown_context_cannot_promote_it() {
        use mecha_core::{
            agent::Taint,
            learning::{classify_origin, Origin},
        };
        let root = mecha_core::mismatch::Workspace::new().unwrap();
        let case:mecha_core::mismatch::ArtifactCase=serde_json::from_value(serde_json::json!({
            "prompt":"make answer", "goal":"task:test", "files":{}, "artifacts":{"answer.json":{"ok":true}},
            "criteria":{"result":{"artifact":"answer.json","pointer":"/ok"}}
        })).unwrap();
        for untrusted in [false, true] {
            let session = Session::create(
                root.path(),
                SessionMeta {
                    id: Session::new_id(),
                    created_at: chrono::Utc::now(),
                    provider: "scripted".into(),
                    model: "scripted".into(),
                    workspace: root.path().into(),
                    title: None,
                    kind: None,
                },
            )
            .unwrap();
            append_criterion_feedback(
                &session,
                &case,
                root.path(),
                Taint {
                    private: true,
                    untrusted,
                },
            )
            .unwrap();
            let t = Session::read(&session.path).unwrap();
            let interventions =
                mecha_core::learning::extract_mismatches(&t.convo.messages, &t.outcome_positions);
            assert_eq!(interventions.len(), 1);
            assert_eq!(
                classify_origin(t.taint_timeline.covering(interventions[0].at)),
                if untrusted {
                    Origin::Untrusted
                } else {
                    Origin::Clean
                }
            );
            assert_eq!(
                t.convo.messages[0].text(),
                "Harness observations of owner-bound task criteria."
            );
            assert!(t.convo.messages[0].harness);
        }
    }
}

/// Wait for a one-shot's appraisals and say what became of its points.
#[cfg(feature = "memory-prototype")]
async fn settle_appraiser(
    appraiser: Option<&mecha_core::appraisal_run::InRunAppraiser>,
    controller: Option<&mecha_core::control::Controller>,
    quiet: bool,
) {
    if let (Some(line), false) = (controller.and_then(|c| c.line()), quiet) {
        eprintln!("mecha: {line}");
    }
    let Some(appraiser) = appraiser else {
        return;
    };
    // Up to two passes may be owed, each with its own time limit: say so
    // when the wait is long enough to read as a hang.
    let settled = appraiser.settle();
    tokio::pin!(settled);
    if tokio::time::timeout(std::time::Duration::from_secs(5), &mut settled)
        .await
        .is_err()
    {
        if !quiet {
            eprintln!("mecha: waiting for the run's last appraisal…");
        }
        settled.await;
    }
    if let (Some(line), false) = (appraiser.counts().line(), quiet) {
        eprintln!("mecha: {line}");
    }
}
