//! `mecha` — an agent harness for local models.

mod appraisal_probe;
mod approve;
mod closure_guard;
mod commands;
mod editor;
mod exe;
mod follow;
mod interrupt;
mod logs;
mod probe;
mod render;
mod review_policy;
mod setup;
mod slack;
mod success_readout;
#[cfg(test)]
mod testenv;
mod tui;
mod voice;

use anyhow::Result;
use clap::{CommandFactory, FromArgMatches, Parser, Subcommand};
use mecha_core::message::Effort;
use std::path::PathBuf;

#[derive(Parser)]
#[command(
    name = "mecha",
    // The source beside the number: a git build and the release share one
    // (the owner's fresh Mac, 2026-10-15: two builds both read 0.1.24).
    version = mecha_core::own_build::version_line(env!("CARGO_PKG_VERSION")),
    about = "An agent harness for local models: one loop, any model, native and MCP tools.",
    disable_help_subcommand = true
)]
pub struct Cli {
    #[command(flatten)]
    pub global: GlobalOpts,

    #[command(subcommand)]
    pub command: Command,
}

/// Options that apply to any command that actually runs an agent.
#[derive(clap::Args, Clone, Debug, Default)]
pub struct GlobalOpts {
    /// Provider to use, by config key (default: the config's default_provider).
    #[arg(long, short = 'p', global = true)]
    pub provider: Option<String>,

    /// Model id, overriding the provider's default.
    #[arg(long, short = 'm', global = true)]
    pub model: Option<String>,

    /// Reasoning depth: low, medium, high, xhigh, max.
    #[arg(long, short = 'e', global = true)]
    pub effort: Option<Effort>,

    /// System prompt. Use @path to read it from a file.
    #[arg(long, short = 's', global = true)]
    pub system: Option<String>,

    /// Directory the agent may read and write. Defaults to the working directory.
    #[arg(long, short = 'w', global = true)]
    pub workspace: Option<PathBuf>,

    /// Approve every tool call without asking. Required for unattended runs
    /// that need to write or execute anything. On `features enable` it
    /// answers only whether to build the browser's image on a Mac.
    #[arg(long, short = 'y', global = true)]
    pub yes: bool,

    /// Refuse anything that isn't read-only.
    #[arg(long, global = true, conflicts_with = "yes")]
    pub read_only: bool,

    /// Stop after this many model turns.
    #[arg(long, global = true)]
    pub max_turns: Option<u32>,

    /// Stop once the run has generated this many output tokens.
    #[arg(long, global = true)]
    pub max_output_tokens: Option<u64>,

    /// Stop once the run has cost this much, in USD. Needs prices configured
    /// on the provider.
    #[arg(long, global = true, value_name = "USD")]
    pub max_cost: Option<f64>,

    /// Only expose these tools (repeatable). Names are matched exactly.
    #[arg(long = "tool", global = true)]
    pub tools: Vec<String>,

    /// Stable tool subset: research, assistant, or coding. Narrows any --tool selection.
    #[arg(long, global = true)]
    pub tool_profile: Option<mecha_core::tool::profile::ToolProfile>,

    /// Set by the trigger runner, never by a flag: the allowlist above came
    /// from a trigger file's `tools` line — durable, deliberate config. The
    /// subagent-skip notice stays quiet then, on the outbox warning's own
    /// reasoning: a warning that fires every scheduled morning on a
    /// deliberately narrowed run is how a real typo later gets ignored.
    #[arg(skip)]
    pub tools_from_trigger: bool,
    /// Set by the front-end that owns the run, never by a flag: the surface
    /// the session will be recorded as, so `setup::build` can match the
    /// learned-rules block against it and record what it matched
    /// (`RunConfig::rules_surface`). A front-end that sets none matches no
    /// surface-scoped rule, which is the fail-closed reading of unknown.
    /// The test override (`MECHA_SESSION_KIND`) marks the session record
    /// and never this: a smoke test or an `exp` trial matches the block the
    /// shipped binary renders, and records that it did.
    #[arg(skip)]
    pub surface: Option<mecha_core::session::SessionKind>,
    /// Set by the front-end that owns the run, never by a flag of its own:
    /// the goal the run was handed from a store the owner wrote — `tasks
    /// work` its task, a trigger run its trigger, `run --goal` the owner's
    /// pointer, a question continuation the asking run's recorded one — so
    /// `setup::build` can match the learned-rules block toward it and record
    /// what it matched (`RunConfig::rules_goal`). A front-end whose one
    /// block serves many runs (`serve`, the front door), or whose runs have
    /// no structural goal, sets none, which matches no goal-scoped rule.
    /// Never the conversation's anchor, which can name another goal once the
    /// block is rendered — a resumed hand-over's older task, a goal the owner
    /// confirms mid-run.
    #[arg(skip)]
    pub goal: Option<mecha_core::goal::GoalRef>,
    /// The run's posture, when the front-end knows better than
    /// `setup::posture_for` would guess from the surface — `tasks work` and
    /// a question resume are `delegated` whatever their approver.
    #[arg(skip)]
    pub run_posture: Option<mecha_core::closure::RunPosture>,
    /// This run's workspace is a folder the harness made for it and nobody
    /// is at it: what stays inside the folder runs without asking
    /// (`setup::works_unasked`). Set by `tasks work --unattended` on a task's
    /// own work directory, and by nothing a person types.
    #[arg(skip)]
    pub own_work_folder: bool,

    /// Only carry these skills (repeatable). Names are matched exactly.
    ///
    /// Narrows what `[skills]` already selected; it cannot enable a skill the
    /// config withheld.
    #[arg(long = "skill", global = true)]
    pub skills: Vec<String>,

    /// Skip MCP servers entirely.
    #[arg(long, global = true)]
    pub no_mcp: bool,

    /// Skip these MCP servers by name (repeatable). `--no-mcp` skips all of
    /// them; this is for turning one off while the rest stay.
    #[arg(long = "no-mcp-server", global = true)]
    pub no_mcp_servers: Vec<String>,

    /// Turn off reasoning. Cheaper and faster, but noticeably worse on
    /// multi-step work.
    #[arg(long, global = true)]
    pub no_thinking: bool,

    /// Don't inject learned rules from ~/.mecha/learning into the system
    /// prompt.
    #[arg(long, global = true)]
    pub no_learned_rules: bool,

    /// Don't load skills from ~/.mecha/skills — no `skill` tool, and nothing
    /// about them in the system prompt.
    #[arg(long, global = true)]
    pub no_skills: bool,

    /// Don't load ~/.mecha/charter.toml into the system prompt.
    #[arg(long, global = true)]
    pub no_charter: bool,

    /// Version owner chat instructions and charter revisions in chat, TUI, and assistant web chat.
    #[arg(long, global = true)]
    pub dynamic_goals: bool,

    /// Don't offer the `compact` tool — the run still compacts at its
    /// threshold, the model just cannot ask for it early.
    ///
    /// Exists for `mecha eval`, which forces it: the tool is registered from
    /// whether *this machine's* config gives the run a compaction threshold,
    /// so leaving it on would make the tool list — the front of the cached
    /// prefix — depend on local settings, and two scorecards stop being
    /// comparable for a reason neither of them records.
    #[arg(long, global = true)]
    pub no_compact_tool: bool,

    /// Don't register `system_read`, the machine's state for the model.
    /// `mecha eval` forces it: its readings are this machine's.
    #[arg(long, global = true)]
    pub no_system_read: bool,

    /// Don't register `browse`, the web browser for the model. `mecha eval`
    /// forces it: what it reads is the live web, on the day it ran.
    #[arg(long, global = true)]
    pub no_browse: bool,

    /// Don't apply `[[grant]]` or register `request_access`: jail the run
    /// to its workspace alone. `mecha eval` forces it.
    #[arg(long, global = true)]
    pub no_grants: bool,

    /// Don't register `code`, code mode's program tool, even with
    /// `[features] code` on. `mecha eval` forces it: a scorecard does not
    /// grade a model with programs on unless it says so.
    #[arg(long, global = true)]
    pub no_code_tool: bool,

    /// Don't offer `code` the library's functions: the ones earlier
    /// sessions' programs left in the memory store. `mecha eval` forces it:
    /// a scorecard does not grade a model with this machine's library unless
    /// it says so.
    #[arg(long, global = true)]
    pub no_code_library: bool,

    /// Don't run configured [[hook]] commands.
    #[arg(long, global = true)]
    pub no_hooks: bool,

    /// Don't escalate an ambiguous completed step to a quarantined model
    /// call, even if `[agent] step_escalation` is set — an opt-out, since the
    /// config field is already off by default. Forced by `mecha eval` for the
    /// same reason `--no-compact-tool` is: a machine's local config must not
    /// change what a scorecard measures.
    #[arg(long, global = true)]
    pub no_step_escalation: bool,

    /// Do not execute declared plan checks.
    #[arg(long, global = true)]
    pub no_step_checks: bool,
    /// Disable goal and charter planning guidance.
    #[arg(long, global = true)]
    pub no_goal_guidance: bool,

    /// Load no `[[rule]]` approval rules. **Not a flag**: a `forbid` is the
    /// operator's standing word, and a switch that lifts it for one run is
    /// the silently-degrading-guard shape. Set only by `mecha eval`'s
    /// `force_reproducible`, because a scorecard must not vary with this
    /// machine's rules file — a `forbid` in `config.toml` would turn a case's
    /// `shell` call into `Blocked by policy:` here and not elsewhere. Two
    /// doors reach it: that function, and `setup::switch_off` for
    /// `Lever::ApprovalRules` — which `Lever::bare` deliberately never
    /// throws, so a preset cannot lift the rules; only eval's own explicit
    /// line does.
    #[arg(skip)]
    pub no_rules: bool,

    /// Disable detection of repeated outcomes and failures, even if
    /// `[agent] boredom` is set. Forced by `mecha eval`.
    #[arg(long, global = true)]
    pub no_boredom: bool,

    /// Don't check a compaction summary for omissions, even if
    /// `[agent] compact_validate` is set. Forced by `mecha eval` because
    /// the check is a second model call that this machine's config turns on.
    #[arg(long, global = true)]
    pub no_compact_validate: bool,

    /// Compact on the reported size only, never on the forecast of the next
    /// request, even if `[agent] predictive_compaction` is set. The
    /// threshold stays. An experiment's lever; forced off by `mecha eval`
    /// with the rest of the set.
    #[arg(long, global = true)]
    pub no_predictive_compaction: bool,

    /// Don't carry a tool's state (the plan) across a compaction, even if
    /// `[agent] carried_state` is set. An experiment's lever; forced off by
    /// `mecha eval` with the rest of the set.
    #[arg(long, global = true)]
    pub no_carried_state: bool,

    /// Don't deliver the situation brief into the run's first user turn,
    /// even if `[agent] situation_brief` is set. The brief is still
    /// assembled and recorded. An experiment's lever (it ships off);
    /// forced off by `mecha eval` with the rest of the set.
    #[arg(long, global = true)]
    pub no_situation_brief: bool,

    /// Make no in-run appraiser for the run, whatever `[agent]
    /// in_run_appraisal` says (`Lever::InRunAppraisal`).
    #[arg(long, global = true)]
    pub no_in_run_appraisal: bool,

    /// Skip control calls even when [agent] control_call is enabled.
    #[arg(long, global = true)]
    pub no_control_call: bool,

    /// Don't route any tools through the outbox — configured [outbox] tools
    /// execute directly under the usual gates instead of being staged.
    #[arg(long, global = true)]
    pub no_outbox: bool,

    /// No inter-agent messaging: no `message_send` tool, and nothing from
    /// the mailbox is delivered into this run.
    #[arg(long, global = true)]
    pub no_messages: bool,

    /// Never fall back to another provider — a configured `fallbacks` list is
    /// ignored, and a transient failure that survives its retries fails the
    /// run instead of being answered by a different model.
    #[arg(long, global = true)]
    pub no_fallback: bool,

    /// Summarise older turns once the prompt passes this many tokens. Roughly
    /// two thirds of the model's context window is a reasonable setting.
    #[arg(long, global = true)]
    pub compact_at: Option<u64>,

    /// Print tool calls, results, and token usage as they happen.
    #[arg(long, short = 'v', global = true)]
    pub verbose: bool,

    /// Not a flag: read `~/.mecha/config.toml` only, ignoring any `mecha.toml`
    /// in the working directory.
    ///
    /// Set by the trigger runner, which builds this struct itself rather than
    /// parsing it. A scheduled unattended run must not take its MCP servers,
    /// hooks or tool surface from whatever repository the daemon happens to
    /// have been started in — see [`mecha_core::trigger`].
    #[arg(skip)]
    pub global_config_only: bool,

    /// Not a flag: this is a driven run (`docs/DRIVER-DESIGN.md` D1b), set
    /// only by `mecha run` on a fresh one-shot under
    /// `MECHA_SESSION_KIND=driven`, after [`crate::setup::force_driven`] has
    /// thrown its switches. `setup` refuses the mark on any start that did
    /// not come through that door.
    #[arg(skip)]
    pub driven_run: bool,

    /// Not a flag: appended to the system prompt after the user's own
    /// (never replacing it), ahead of the date stamp. Set by front-ends
    /// that need a standing block inside the cached prefix — voice-serve's
    /// speakable-output block is the first (docs/VOICE-RESEARCH.md, D10).
    #[arg(skip)]
    pub system_extra: Option<String>,
}

/// Same shape as `chat`, so switching between them is muscle memory.
#[derive(clap::Args, Debug)]
pub struct TuiArgs {
    /// Continue a saved session by id or unique prefix.
    #[arg(long)]
    pub resume: Option<String>,

    /// Don't write a transcript.
    #[arg(long)]
    pub no_session: bool,
}

#[derive(Subcommand)]
pub enum Command {
    /// Run one task and print the answer.
    Run(commands::run::Args),

    /// Interactive session in the terminal.
    Chat(commands::chat::Args),

    /// Full-screen session. The input line stays live while the agent works,
    /// so a message typed mid-run steers it instead of waiting for it.
    Tui(TuiArgs),

    /// Serve the agent to the local voice worker: an OpenAI-compatible
    /// chat endpoint on 127.0.0.1, one conversation per voice session.
    VoiceServe(commands::voice_serve::Args),

    /// Run the same agent over a JSONL file of prompts.
    Batch(commands::batch::Args),

    /// Score a model on a case set. The model bake-off rig.
    Eval(commands::eval::Args),

    /// Mine recorded sessions for user interventions and turn each into a
    /// learned reflection.
    Reflect(commands::reflect::Args),

    /// Read, edit and refuse the lessons `reflect` mined, before `learn`
    /// consolidates them into rules.
    Reflections(commands::reflections::Args),

    /// Absorb unprocessed reflections into the learned rule set.
    Learn(commands::learn::Args),

    /// Is the learning loop improving anything? Correction rate over time,
    /// rule-set health, and every consolidation pass. No model, no network.
    LearningReport(commands::learning_report::Args),

    /// What your acts have taught: the turns kept as attempts, the ones you
    /// judged (a draft edited or rejected, a steer, a denial) and what was
    /// handed to later runs. No model, no network.
    Corrections(commands::corrections::Args),

    /// Summarise closed sessions into episodes staged to the knowledge graph.
    Distill(commands::distill::Args),

    /// Write or inspect work notes in shadow.
    #[command(subcommand)]
    Notes(commands::notes::Args),

    /// Probe whether the learned rules change the answers at the recorded
    /// moments the user stepped in.
    Validate(commands::validate::Args),

    /// Review, edit, release, or reject staged outbound actions.
    Outbox(commands::outbox::Args),

    /// Messages between this machine's agents: send one, read the backlog,
    /// see who is running. Delivery happens at the recipient's next turn.
    Msg(commands::msg::Args),

    /// What runs have generated, and removing what is past. Every producer —
    /// a trigger, a chat — writes into its own directory, which is also the
    /// path jail its runs get.
    Work(commands::work::Args),

    /// The markers a driven task's setup writes under the home: one per
    /// task clone, refusing an unmarked run inside it
    /// (`docs/DRIVER-DESIGN.md` §2, D1b).
    Driven(commands::driven::Args),

    /// Which optional parts of mecha are on, and how to turn on the rest.
    ///
    /// Read from the config and the disk only — no network, so a server that
    /// starts on demand is never woken to be asked. Exit 0 whatever it finds:
    /// an install with features off is not a broken one. A config file that
    /// does not parse is an error, not a list.
    Features(commands::features::Args),

    /// Read every store — no network, no model, no tokens — and report what
    /// is silently wrong: dead mail logins, stuck outbox drafts, stalled
    /// frontdoor requests, failing triggers, failed units. On a terminal it
    /// offers each remedy; piped, it only reports. Exit 1 when it found
    /// anything.
    Doctor(commands::doctor::Args),

    /// Serve the tailnet web surface: dashboard, chat, review, voice.
    ///
    /// Binds 127.0.0.1 only; `tailscale serve` is the door, and the injected
    /// Tailscale-User-Login header must match `[web] owner_login` on every
    /// request. Refuses to start with no owner configured.
    Serve(commands::serve::Args),

    /// Read the run corpus and propose one change to try.
    ///
    /// The stage between `doctor` saying something is wrong and
    /// `eval --ab-config` saying whether a fix helped. It proposes; it does
    /// not measure and does not apply, because a diagnosis is right about
    /// which step failed roughly one time in seven and the whole design is
    /// arranged so that being wrong costs one measurement.
    Diagnose(commands::diagnose::Args),

    /// A designed comparison over a chosen set of runs: arms that vary the
    /// closed lever set, a control, a prediction per treatment arm, and one
    /// isolated home per arm. A peer of `eval`, never a flag on it. Takes no
    /// global option: the manifest names each arm's model and harness.
    Exp(commands::exp::Args),

    /// Requests that arrived through the public surface, and the quarantine
    /// they pass through before any run with tools is told about them.
    /// `factory-publish drain` fetches them; this is what happens next.
    Frontdoor(commands::frontdoor::Args),

    /// Triage the inbox: classify, read, dismiss.
    Mail(commands::mail::Args),

    /// The GTD board in the knowledge graph: what is on it, capture, and
    /// moving a task through its lifecycle.
    ///
    /// The same board `/tasks` shows and the model reads through `kg_task_*`
    /// — one store, reached through the tool surface from every side.
    Tasks(commands::tasks::Args),
    /// Durable follow-through, commitments, completion checks and today’s priorities.
    Workflow(commands::workflow::Args),

    /// Open decisions, answers and approvals, grouped by task.
    Asks(commands::asks::Args),
    /// What a delegated run got stuck on, and answering it — which resumes
    /// the run that asked, with your answer as its next turn.
    Questions(commands::questions::Args),
    /// Follow-ups a conversation proposed: list, read, accept (schedules the
    /// reminder) or reject.
    Followups(commands::followups::Args),
    /// Scheduled jobs a conversation proposed: list, read, accept (makes the
    /// job) or reject.
    ProposedJobs(commands::proposed_jobs::Args),
    /// Web browses a conversation holding private data proposed: list, read
    /// the whole task, accept (runs it) or reject.
    Browses(commands::browses::Args),
    /// Sites set up on the vault's page: have the vault sign in to one.
    Sites(commands::sites::Args),
    /// Meeting polls: where each stands, the pick card, and the timer's sweep.
    Polls(commands::polls::Args),

    /// The knowledge graph from the terminal: search it, read an entity,
    /// capture a note — through the same `kg_*` tool surface the model uses.
    Kg(commands::kg::Args),

    /// Initialize or recover a memory store: the mecha home's, or a manifest's.
    #[cfg(feature = "memory-prototype")]
    MemorySession(commands::memory_session::Args),
    /// Two readers with different sources ask each other about one entity.
    Gossip(commands::gossip::GossipArgs),
    /// Judge whether queued generalisations hold beyond their one source.
    Corroborate(commands::corroborate::CorroborateArgs),
    /// Judge queued claims against the evidence they were extracted from.
    Vet(commands::vet::VetArgs),

    /// Prompts that run on a schedule: a morning briefing, overnight inbox
    /// triage, calendar prep. `tick` fires what is due; `daemon` loops it.
    Trigger(commands::trigger::Args),

    /// Driving mecha from Slack: the tokens, and who is allowed to drive.
    /// `auth` stores the credential, `link` binds an owner by a one-time code
    /// printed here — which proves shell access to this machine, where an
    /// email address proves only what the workspace claims about it.
    Slack(commands::slack::Args),

    /// Review, accept, or reject rule changes staged by `mecha learn --propose`.
    Proposals(commands::proposals::Args),

    /// Everything waiting on you, across every store — and the graph's
    /// merge queue, which nothing in mecha could reach before.
    Review(commands::review::Args),

    /// Rule tenure: ledger tallies per rule, retire/restore, and staging
    /// retirements for rules the validation ledger keeps convicting.
    Rules(commands::rules::Args),

    /// Re-run a recorded session against recorded tool results and report
    /// where the model diverged.
    Replay(commands::replay::Args),

    /// List the tools an agent would see.
    Tools(commands::tools::Args),

    /// List the skills an agent would carry — the procedures you have written
    /// for it in ~/.mecha/skills, and which of them this run would load.
    Skills(commands::skills::Args),

    /// Extract a PDF — its text layer, and a local OCR model's transcript for
    /// scans — and manage the extraction cache.
    Document(commands::document::Args),

    /// The image library — recurring characters and styles that
    /// image_generate's `cast` and `style` compile against. List, add,
    /// approve a model's proposal, lock for browsing.
    Imagelib(commands::imagelib::Args),

    /// What learns from your thumbs on pictures. `calibrate` asks the
    /// automatic judges about every picture you rated and shows how often
    /// each agrees with you.
    Imagelearn(commands::imagelearn::Args),

    /// Personas — characters you write and talk to, kept apart from the
    /// assistant. Make one, edit who they are, lock, group; relationship
    /// templates.
    Persona(commands::persona::Args),

    /// Show the standing priorities in ~/.mecha/charter.toml, ranked highest
    /// first. Only a person edits a charter — `mecha charter edit` hands the
    /// file to $EDITOR — and never a model.
    Charter(commands::charter::Args),

    /// Dashboards over your own data: install a drafted board, refresh its
    /// datasets on schedule (`--due`, what the timer runs), list how each
    /// loader's last refresh went. No model runs here.
    Hud(commands::hud::Args),

    /// The state of the machine mecha runs on: `mecha system sample` records
    /// one minute of the host's load by kind of work (what the timer runs).
    /// No model runs here.
    System(commands::system::Args),

    /// The GitHub board's collector: `mecha github collect` asks GitHub,
    /// through `gh`'s own login, about the repositories you selected (what
    /// the timer runs). No model runs here.
    Github(commands::github::Args),

    /// Inspect saved transcripts.
    #[command(subcommand)]
    Sessions(commands::sessions::Args),

    /// What this install still needs, and the way to each.
    ///
    /// Reads the local server's own `/props` rather than trusting config, so
    /// `context_window`, `vision` and `model` come off the wire instead of
    /// being typed — which is the class of mistake nothing can detect later.
    Setup(commands::setup::Args),

    /// Show or create configuration.
    #[command(subcommand)]
    Config(commands::config::Args),

    /// The local model router: what it can serve, and which model it holds.
    /// Loading one is the pick — every default run follows it, with no
    /// restart and no setting to edit.
    Model(commands::model::Args),

    /// The embedding models mecha can serve on :8081 — EmbeddingGemma 2,
    /// WeMM-Embedding-Omni-5B and harrier — and switching between them,
    /// which re-embeds every store.
    Embedder(commands::embedder::Args),
}

impl Command {
    /// Whether a default provider in this command may follow the router's
    /// loaded model. Not `mecha eval`: a scorecard grades the model it names,
    /// and two taken a week apart must not be different models under one
    /// condition. It is still observed, for its permit seats (found on review).
    /// A model-less entry is still asked what its server serves, so an eval
    /// on one grades what is loaded when it starts — and says which: its arm
    /// records the asked name (`eval::measurement_arm`), and the condition
    /// hash includes the model, so two loaded models are two conditions,
    /// never one (review of #637).
    fn may_follow(&self) -> bool {
        !matches!(self, Command::Eval(_))
    }

    /// Whether this command is **one run** for its whole life, and so holds
    /// the router until it returns (D13): a switch waits for it, and it waits
    /// for a switch before it starts. The long-lived ones — which serve many
    /// runs, and hold per turn or per fire themselves — are `false`, or a
    /// switch would wait for a daemon forever; so are the readers that build
    /// a registry without running a model.
    ///
    /// **Exhaustive, no wildcard**, like [`runs_a_model`](Self::runs_a_model):
    /// a new subcommand decides. Consulted only where that one is `true`.
    ///
    /// **A command listed here must not wait on a `mecha` child that is also
    /// listed here** (against the same `MECHA_HOME`): with a switch pending,
    /// the child yields to the switch, the switch waits for the parent, and
    /// the parent waits for the child — deadlocked until "switch now". That is
    /// why `workflow` is `false` (its `resume` waits on `tasks work`), and why
    /// `exp`'s trials are safe (their own `MECHA_HOME`). A child holding on
    /// its own is otherwise right: an inherited "covered by the parent" mark
    /// reached detached `session_end` hooks too, which outlive the parent
    /// and would have run unheld (review of #350).
    ///
    /// **The rule is every holder's, not only these commands'.** A trigger
    /// fire and a web, voice or Slack turn hold for their whole run, and their
    /// agent can call `shell: mecha run …` (or `tasks work`, `distill`, …): with
    /// a switch pending, the child waits for the switch, the switch for the
    /// turn, the turn for its shell call. Nothing breaks the cycle but `mecha
    /// model use --now` or `mecha model cancel-switch`, and `model use` names
    /// the holder it waits on (`trigger <name>`, `web chat`) — the place to
    /// look (review of #350).
    fn is_one_run(&self) -> bool {
        use commands::{exp, frontdoor, mail, questions, sessions, tasks};
        match self {
            #[cfg(feature = "memory-prototype")]
            // Memory commands with explicit local endpoint/model arguments manage
            // resident-only inference themselves, outside generic provider setup.
            Command::MemorySession(_) => false,
            Command::Notes(args) => matches!(args, commands::notes::Args::Write { dry_run: false, .. }),
            Command::Run(_)
            | Command::Batch(_)
            | Command::Eval(_)
            | Command::Reflect(_)
            | Command::Learn(_)
            | Command::Distill(_)
            | Command::Validate(_)
            | Command::Diagnose(_)
            | Command::Gossip(_)
            | Command::Corroborate(_)
            | Command::Vet(_) => true,
            // A persona replay holds per sample (`Follower::enter`), and
            // before each it waits out every other process's hold: held for
            // its whole life, two of them would each wait on the other's
            // hold forever. Its judges hold per picture, the same way.
            Command::Replay(a) => a.persona.is_none() && a.judge.is_empty(),
            // The same judges over the pictures the owner rated: a hold per
            // picture, never one for the run's whole life.
            Command::Imagelearn(_) => false,
            // **Per subcommand where only some run a model** (review of D13):
            // held per command, `tasks stop` — the documented way to stop a
            // detached `tasks work` — waited behind a switch that was waiting
            // for that same `tasks work`, and serve's board and mail pages
            // (`tasks list --json`, `mail recent --json`) timed out for as
            // long as a switch was pending.
            Command::Tasks(a) => matches!(a.cmd, Some(tasks::Cmd::Work { .. } | tasks::Cmd::Read { .. } | tasks::Cmd::Sweep { dry_run: false })),
            Command::Mail(a) => matches!(
                a.cmd,
                Some(
                    mail::Cmd::Classify { .. }
                        | mail::Cmd::Eval { .. }
                        | mail::Cmd::Reflect { .. }
                        | mail::Cmd::Reply { .. }
                        | mail::Cmd::Forward { .. }
                        | mail::Cmd::Schedule { .. }
                )
            ),
            Command::Frontdoor(a) => matches!(
                a.cmd,
                Some(frontdoor::Cmd::Extract { .. } | frontdoor::Cmd::Triage { .. })
            ),
            Command::Questions(a) => matches!(a.cmd, Some(questions::Cmd::Answer { .. })),
            Command::Exp(a) => matches!(a.cmd, exp::Cmd::Run { .. } | exp::Cmd::Judge { .. }),
            // The collector's summary pass holds the router for itself, after
            // the collection, and refuses rather than waits on a switch: held
            // for the command's life, a switch would wait behind eight minutes
            // of `gh` calls for a pass that has not started.
            Command::Github(_) => false,
            // `appraise --probe` replays sessions against a model.
            Command::Sessions(a) => matches!(a, sessions::Args::Appraise { probe: true, .. }),
            // `persona memory write` runs the memory writer on the local
            // model, so it holds and follows like `distill`; every other
            // `persona` verb reads or edits the store and runs no model.
            Command::Persona(a) => matches!(
                a.cmd,
                commands::persona::Cmd::Memory {
                    cmd: commands::persona::MemoryCmd::Write { .. }
                }
            ),
            // `workflow resume` starts `mecha tasks work` as a child, which
            // holds for itself; held here too, `--now` signalled the parent
            // and left the child running unheld (review of D13).
            Command::Workflow(_) => false,
            // A store of proposals: list, read, accept, reject. No model.
            Command::Followups(_) | Command::ProposedJobs(_) => false,
            // A released browse drives the model; `--background` only starts
            // the child that does, which holds for itself.
            Command::Browses(a) => a.runs_a_model(),
            // A pass reads the sign-in page's labels.
            Command::Sites(_) => true,
            // Long-lived: hold per turn (`follow::Follower::enter`) or per
            // fire (`trigger::run_agent`), or do not follow yet (`chat`,
            // `tui` — REMOTE-SURFACE-DESIGN §14 step 4).
            Command::Chat(_)
            | Command::Tui(_)
            | Command::VoiceServe(_)
            | Command::Serve(_)
            | Command::Slack(_)
            | Command::Trigger(_)
            // Run no model: configuration, rules, or a registry built to list.
            | Command::Setup(_)
            | Command::Rules(_)
            | Command::Outbox(_)
            | Command::Kg(_)
            | Command::Tools(_)
            | Command::Reflections(_)
            | Command::LearningReport(_)
            | Command::Corrections(_)
            | Command::Msg(_)
            | Command::Work(_)
            | Command::Driven(_)
            | Command::Doctor(_)
            | Command::Features(_)
            | Command::Polls(_)
            | Command::Proposals(_)
            | Command::Asks(_)
            | Command::Review(_)
            | Command::Skills(_)
            | Command::Imagelib(_)
            | Command::Document(_)
            | Command::Charter(_)
            | Command::Hud(_)
            | Command::System(_)
            | Command::Config(_)
            | Command::Model(_)
            | Command::Embedder(_) => false,
        }
    }

    /// Whether this command prints the features upgrade notice
    /// (`commands::features::print_notices`): the starts of a session or a
    /// long-running service, where the owner or a unit's journal reads it
    /// once. Not the one-shot verbs `mecha serve` runs as children per
    /// request, whose stderr would repeat it into every log line. `batch`
    /// is a run started by the owner, many times over, on the same gated
    /// registry `run` builds — nothing spawns it per request — so a batch over
    /// an install from before `[features]` is told why its tools are missing
    /// (the #445 leftover).
    fn announces_features(&self) -> bool {
        matches!(
            self,
            Command::Run(_) | Command::Chat(_) | Command::Tui(_) | Command::Serve(_)
        ) || matches!(self, Command::VoiceServe(_) | Command::Batch(_))
            || matches!(self, Command::Slack(a) if matches!(a.cmd, Some(commands::slack::Cmd::Connect)))
            || matches!(self, Command::Trigger(a) if matches!(a.cmd, Some(commands::trigger::Cmd::Daemon { .. })))
    }

    /// Whether this command may resolve a default provider — run a model, or
    /// build an agent — and so needs [`follow_the_loaded_model`]'s snapshot.
    ///
    /// **Exhaustive, no wildcard, on purpose:** a new subcommand has to
    /// decide. The two mistakes cost differently. A model-running command
    /// wrongly listed `false` names the default model and silently swaps the
    /// owner's pick back out; an observer wrongly listed `true` pays a
    /// loopback round trip. So unsure is `true` — except where the command
    /// promises no network, which `mecha doctor`'s module doc does (found on
    /// review).
    fn runs_a_model(&self) -> bool {
        match self {
            // A schedule observes its provider inside run_agent, after
            // its check has decided that this slot needs a model.
            Command::Trigger(commands::trigger::Args { cmd: Some(commands::trigger::Cmd::Add(_) | commands::trigger::Cmd::Check | commands::trigger::Cmd::Tick { .. } | commands::trigger::Cmd::Daemon { .. }) }) => false,
            Command::Tasks(commands::tasks::Args { cmd: Some(commands::tasks::Cmd::CheckWait { .. } | commands::tasks::Cmd::Week) }) => false,
            // The census and the call report read only local records. Even
            // observing the router would ask a server before the reader starts.
            Command::Sessions(
                commands::sessions::Args::Census { .. } | commands::sessions::Args::Calls(_),
            ) => false,
            #[cfg(feature = "memory-prototype")]
            // Memory commands with explicit local endpoint/model arguments manage
            // resident-only inference themselves, outside generic provider setup.
            Command::MemorySession(_) => false,
            Command::Notes(args) => matches!(args, commands::notes::Args::Write { dry_run: false, .. }),
            Command::Run(_)
            | Command::Chat(_)
            | Command::Tui(_)
            | Command::VoiceServe(_)
            | Command::Batch(_)
            | Command::Eval(_)
            | Command::Reflect(_)
            | Command::Learn(_)
            | Command::Distill(_)
            | Command::Validate(_)
            | Command::Setup(_)
            | Command::Serve(_)
            | Command::Diagnose(_)
            | Command::Exp(_)
            | Command::Frontdoor(_)
            | Command::Tasks(_)
            | Command::Workflow(_)
            | Command::Questions(_)
            | Command::Gossip(_)
            | Command::Corroborate(_)
            | Command::Vet(_)
            | Command::Slack(_)
            | Command::Trigger(_)
            | Command::Replay(_)
            // These build the tool registry (`prepare_tools`), whose output
            // budget is the default provider's window; `sessions` also has a
            // subcommand that builds an agent.
            | Command::Outbox(_)
            | Command::Kg(_)
            | Command::Tools(_)
            | Command::Sessions(_)
            // `rules propose-retirements` counts the ledger rows of the model
            // in use, so it resolves the default provider as `validate` does.
            | Command::Rules(_) => true,
            // Rule management and provider children do not use the model router.
            Command::Mail(a) => !matches!(a.cmd, Some(commands::mail::Cmd::Rule { .. })),
            // `persona memory write` runs the memory writer on the local
            // model, so it holds and follows like `distill`; every other
            // `persona` verb reads or edits the store and runs no model.
            Command::Persona(a) => matches!(
                a.cmd,
                commands::persona::Cmd::Memory {
                    cmd: commands::persona::MemoryCmd::Write { .. }
                }
            ),
            // `collect` asks a model for its summaries unless told not to;
            // the pass observes again after its own hold (`commands::github`).
            Command::Github(a) => a.cmd.runs_a_model(),
            // `calibrate` asks the judge's model about each picture, unless
            // it only reports what is already judged.
            Command::Imagelearn(a) => a.runs_a_model(),
            Command::Browses(a) => a.runs_a_model(),
            // A pass reads the sign-in page's labels.
            Command::Sites(_) => true,
            // Readers of stores, and `mecha model`, which asks the router
            // directly rather than through a snapshot.
            Command::Reflections(_)
            | Command::LearningReport(_)
            | Command::Corrections(_)
            | Command::Msg(_)
            | Command::Work(_)
            | Command::Driven(_)
            | Command::Doctor(_)
            | Command::Features(_)
            | Command::Polls(_)
            | Command::Proposals(_)
            | Command::Followups(_)
            | Command::ProposedJobs(_)
            | Command::Asks(_)
            | Command::Review(_)
            | Command::Skills(_)
            | Command::Imagelib(_)
            | Command::Document(_)
            | Command::Charter(_)
            | Command::Hud(_)
            | Command::System(_)
            | Command::Config(_)
            | Command::Model(_)
            | Command::Embedder(_) => false,
        }
    }
}

/// This process's hold on the router (D13), kept where an early exit reaches
/// it. It lived in `dispatch`'s frame, and `std::process::exit` skips
/// destructors: every command that ends non-zero — a failed eval case, a
/// failed batch item, a refused `mecha run` — left its hold file behind. A
/// dead pid's hold is swept, never waited on, so nothing blocked; the files
/// just accumulated (five `mecha eval` holds on 2026-09-30).
static RUN_HOLD: std::sync::Mutex<Option<mecha_core::hold::Held>> = std::sync::Mutex::new(None);

/// Release this process's router hold, if it has one.
fn release_run_hold() {
    let held = RUN_HOLD.lock().unwrap_or_else(|e| e.into_inner()).take();
    drop(held);
}

/// End the process with `code`, releasing its router hold first. Every
/// command's non-zero exit goes through here rather than
/// `std::process::exit`, which would skip the hold's drop
/// (`no_command_exits_around_the_hold` keeps it so).
pub(crate) fn exit_with(code: i32) -> ! {
    release_run_hold();
    std::process::exit(code)
}

/// Releases the run hold when `dispatch` returns, as the local it replaced
/// did when it went out of scope.
struct ReleaseRunHold;

impl Drop for ReleaseRunHold {
    fn drop(&mut self) {
        release_run_hold();
    }
}

/// This process's hold on the router (D13), for a command that is one run.
///
/// "Switch now" stops it, and the children it covers (`follow::cover_child`),
/// as Ctrl-C would stop a foreground job: the signal a run started through
/// `interrupt::run_interruptible` turns into a cancel at its next safe point,
/// keeping the partial answer. A command that does not catch it ends — which
/// is what the owner asked for by not waiting.
async fn hold_for_this_run(global: &GlobalOpts) -> Result<Option<mecha_core::hold::Held>> {
    let Ok(cfg) = load_config(global) else {
        // The command reports its own config error.
        return Ok(None);
    };
    // The subcommand's name and nothing after it: `mecha run "<prompt>"`
    // must not leave the prompt in a file under ~/.mecha/holds. Only a word
    // clap itself knows as a subcommand is taken, so neither a flag's value
    // (`--provider local`) nor a word of the prompt can be the label.
    let sub = subcommand_label(std::env::args().skip(1));
    let held =
        crate::follow::hold_router(&cfg, global.provider.as_deref(), &format!("mecha {sub}"))
            .await?;
    if let Some(h) = &held {
        h.on_cancel(|| {
            // First, no further model request leaves this process: the
            // interrupt stops the run in flight, but a loop that runs one
            // agent per item (`frontdoor triage`, mail drafting) would start
            // the next on its startup binding and load the old model back
            // (review of D13).
            mecha_core::provider::halt("the model was switched with `mecha model use --now`");
            // Then the children this hold covers (`exp run`'s trials), which
            // the signal below would not reach.
            crate::follow::interrupt_covered_children();
            // SAFETY: signalling this process; no memory is touched.
            unsafe {
                libc::kill(libc::getpid(), libc::SIGINT);
            }
        });
    }
    Ok(held)
}

/// The first argument clap itself knows as a subcommand — never a flag's value
/// or a word of the prompt, so it is safe to leave in `~/.mecha/holds`.
fn subcommand_label(args: impl Iterator<Item = String>) -> String {
    use clap::CommandFactory;
    let cmd = Cli::command();
    let names: Vec<&str> = cmd.get_subcommands().map(|c| c.get_name()).collect();
    args.into_iter()
        .find(|a| names.contains(&a.as_str()))
        .unwrap_or_default()
}

fn load_config(global: &GlobalOpts) -> Result<mecha_core::config::Config> {
    if global.global_config_only {
        mecha_core::config::Config::load_global()
    } else {
        std::env::current_dir()
            .map_err(anyhow::Error::from)
            .and_then(|cwd| mecha_core::config::Config::load(&cwd))
    }
}

/// Which model the llama-server router has loaded, snapshotted once for this
/// process so every default provider in it follows the owner's pick
/// (`provider::router`, REMOTE-SURFACE-DESIGN §14). Best-effort by design: a
/// config that does not load is the command's own error to report, and a
/// router that is down leaves the default standing — one loopback round trip
/// when it is up, nothing when nothing listens.
async fn follow_the_loaded_model(global: &GlobalOpts, may_follow: bool) {
    let Ok(cfg) = load_config(global) else { return };
    // A process given `--model` or `--provider` has named what it runs, so it
    // does not follow — the passes that resolve `cfg.provider(global.provider)`
    // themselves (gossip, …) never reach `setup`'s pin. It
    // is still observed: its permit pool is sized to what is loaded.
    let follows = may_follow && global.model.is_none() && global.provider.is_none();
    let line = mecha_core::provider::router::CommandLine {
        provider: global.provider.as_deref(),
        model: global.model.is_some(),
    };
    for warning in mecha_core::provider::router::observe_for(&cfg, follows, line).await {
        tracing::warn!("{warning}");
    }
}

#[tokio::main]
async fn main() {
    // The relay inside the browser's jail (`browser::chrome`): no home, no
    // config and no arguments there, so it is answered before anything is
    // read. Outside the jail it refuses, because nothing told it what to do.
    #[cfg(target_os = "linux")]
    if std::env::args().nth(1).as_deref() == Some(mecha_core::browser::chrome::INSIDE_COMMAND) {
        match mecha_core::browser::chrome::run_inside().await {
            Ok(code) => std::process::exit(code),
            Err(e) => {
                eprintln!("mecha: {e:#}");
                std::process::exit(2);
            }
        }
    }
    // Quiet by default; `MECHA_LOG=debug` turns on the internals.
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_env("MECHA_LOG")
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn")),
        )
        // Not `std::io::stderr` directly: under `mecha tui` stderr *is* the
        // alternate screen, and a warning written to it scribbles through the
        // frame and stays there — ratatui repaints by diffing its own buffer,
        // so it never repaints cells it did not write. `logs` holds the lines
        // instead, but only once a front-end says it has taken the screen.
        .with_writer(logs::Make)
        .without_time()
        .init();

    if let Err(e) = dispatch().await {
        eprintln!("mecha: {e:#}");
        std::process::exit(1);
    }
}

async fn dispatch() -> Result<()> {
    // `Cli::parse` spelled out, keeping the matches: `exp` asks them where
    // each global option's value came from.
    let matches = Cli::command().get_matches();
    let mut cli =
        Cli::from_arg_matches(&matches).unwrap_or_else(|e| e.format(&mut Cli::command()).exit());
    // A driven one-shot cannot resume at all; reject that boundary before
    // memory resume preflight tries to find or read the selected transcript.
    if let Command::Run(args) = &cli.command {
        commands::run::preflight_start(&cli.global, args)?;
    }
    // `exp` runs what its manifest names; a global option it would ignore is
    // refused before the router is held or observed on its account.
    if let Command::Exp(a) = &cli.command {
        let writes_manifest = matches!(a.cmd, commands::exp::Cmd::New { .. });
        commands::exp::refuse_global_options(
            &Cli::command(),
            &matches,
            |k| std::env::var_os(k),
            writes_manifest,
        )?;
    }
    #[cfg(feature = "memory-prototype")]
    let ordinary_memory = match &cli.command {
        Command::Run(args) => commands::run::preflight_memory(&mut cli.global, args)?,
        _ => None,
    };
    #[cfg(feature = "memory-prototype")]
    let chat_memory = match &cli.command {
        Command::Chat(args) => commands::chat::preflight_memory(&mut cli.global, args).await?,
        _ => None,
    };
    // Refuse unsupported memory resumes before router/provider observations.
    let resume = match &cli.command {
        Command::Run(args) => args.resume.as_ref(),
        Command::Tui(args) => args.resume.as_ref(),
        Command::Chat(args) => {
            #[cfg(feature = "memory-prototype")]
            if args.episodic_memory.is_some() {
                None
            } else {
                args.resume.as_ref()
            }
            #[cfg(not(feature = "memory-prototype"))]
            {
                args.resume.as_ref()
            }
        }
        _ => None,
    };
    if let Some(id) = resume {
        let path =
            mecha_core::session::Session::find(&mecha_core::session::Session::default_dir()?, id)?;
        mecha_core::session::Session::load(&path)?;
    }
    if let Command::Replay(args) = &cli.command {
        commands::replay::preflight_memory(args)?;
    }
    // A sweep and the child it launches must see the same owner board,
    // even when someone runs the sweep from inside a cloned project.
    if matches!(
        &cli.command,
        Command::Tasks(commands::tasks::Args {
            cmd: Some(
                commands::tasks::Cmd::Sweep { .. }
                    | commands::tasks::Cmd::Work {
                        manager: Some(_),
                        ..
                    }
            )
        })
    ) {
        cli.global.global_config_only = true;
    }
    // A driven run reads no project layer (D1b): a pinned historical tree's
    // `mecha.toml` is neither the owner's nor the run's to choose, and it
    // could attach a server or a hook, or undo the sandbox. Forced here, for
    // every command under the mark, before anything loads a config — the
    // router snapshot below included. Narrowing only, so a sticky export
    // costs a read-only command nothing it should have had.
    if mecha_core::driven::marked() {
        cli.global.global_config_only = true;
    }
    if matches!(
        cli.command,
        Command::Notes(commands::notes::Args::Write { .. })
    ) {
        if !commands::notes::preflight()? {
            return Ok(());
        }
        cli.global.global_config_only = true;
    }
    // D13: a command that is one run holds the router for its whole life,
    // taken before the snapshot below so it can never resolve the model a
    // pending switch is replacing. Released when the command returns, or by
    // `exit_with` when it ends early.
    let _release = ReleaseRunHold;
    if cli.command.runs_a_model() && cli.command.is_one_run() {
        let held = hold_for_this_run(&cli.global).await?;
        *RUN_HOLD.lock().unwrap_or_else(|e| e.into_inner()) = held;
    }
    if cli.command.runs_a_model() {
        follow_the_loaded_model(&cli.global, cli.command.may_follow()).await;
    }
    if cli.command.announces_features() {
        commands::features::print_notices();
    }
    match cli.command {
        Command::Run(args) => {
            commands::run::execute(
                &cli.global,
                args,
                #[cfg(feature = "memory-prototype")]
                ordinary_memory,
            )
            .await
        }
        Command::Chat(args) => {
            commands::chat::execute(
                &cli.global,
                args,
                #[cfg(feature = "memory-prototype")]
                chat_memory,
            )
            .await
        }
        Command::Tui(args) => tui::execute(&cli.global, args.resume, args.no_session).await,
        Command::VoiceServe(args) => commands::voice_serve::execute(&cli.global, args).await,
        Command::Batch(args) => commands::batch::execute(&cli.global, args).await,
        Command::Eval(args) => commands::eval::execute(&cli.global, args).await,
        Command::Reflect(args) => commands::reflect::execute(&cli.global, args).await,
        Command::Reflections(args) => commands::reflections::execute(args).await,
        Command::Learn(args) => commands::learn::execute(&cli.global, args).await,
        Command::Notes(args) => commands::notes::execute(&cli.global, args).await,
        Command::Distill(args) => commands::distill::execute(&cli.global, args).await,
        Command::LearningReport(args) => commands::learning_report::execute(args).await,
        Command::Corrections(args) => commands::corrections::execute(args).await,
        Command::Validate(args) => commands::validate::execute(&cli.global, args).await,
        Command::Outbox(args) => commands::outbox::execute(&cli.global, args).await,
        Command::Msg(args) => commands::msg::execute(args).await,
        Command::Work(args) => commands::work::execute(args).await,
        Command::Driven(args) => commands::driven::execute(args).await,
        Command::Setup(args) => commands::setup::execute(&cli.global, args).await,
        Command::Doctor(args) => commands::doctor::execute(args).await,
        Command::Features(args) => commands::features::execute(args, cli.global.yes).await,
        Command::Serve(args) => commands::serve::execute(args, cli.global.dynamic_goals).await,
        Command::Diagnose(args) => commands::diagnose::execute(&cli.global, args).await,
        Command::Exp(args) => {
            let edits = commands::exp::arm_edits(&Cli::command(), &matches)?;
            commands::exp::execute(args, edits).await
        }
        Command::Frontdoor(args) => commands::frontdoor::run(&cli.global, args).await,
        Command::Mail(args) => commands::mail::run(&cli.global, args).await,
        Command::Tasks(args) => commands::tasks::run(&cli.global, args).await,
        Command::Workflow(args) => commands::workflow::run(&cli.global, args).await,
        Command::Asks(args) => commands::asks::run(args).await,
        Command::Questions(args) => commands::questions::run(&cli.global, args).await,
        Command::Followups(args) => commands::followups::run(args),
        Command::ProposedJobs(args) => commands::proposed_jobs::run(args).await,
        Command::Browses(args) => commands::browses::run(&cli.global, args).await,
        Command::Sites(args) => commands::sites::run(&cli.global, args).await,
        Command::Polls(args) => commands::polls::run(&cli.global, args).await,
        Command::Kg(args) => commands::kg::run(&cli.global, args).await,
        #[cfg(feature = "memory-prototype")]
        Command::MemorySession(args) => commands::memory_session::execute(args).await,
        Command::Gossip(args) => commands::gossip::run(&cli.global, &args).await,
        Command::Corroborate(args) => commands::corroborate::run(&cli.global, &args).await,
        Command::Vet(args) => commands::vet::run(&cli.global, &args).await,
        Command::Slack(args) => commands::slack::run(&cli.global, args).await,
        Command::Trigger(args) => commands::trigger::execute(&cli.global, args).await,
        Command::Proposals(args) => commands::proposals::execute(args).await,
        Command::Review(args) => commands::review::execute(args).await,
        Command::Rules(args) => commands::rules::execute(&cli.global, args).await,
        Command::Replay(args) => commands::replay::execute(&cli.global, args).await,
        Command::Tools(args) => commands::tools::execute(&cli.global, args).await,
        Command::Skills(args) => commands::skills::execute(&cli.global, args).await,
        Command::Imagelib(args) => commands::imagelib::execute(&cli.global, args).await,
        Command::Imagelearn(args) => commands::imagelearn::execute(&cli.global, args).await,
        Command::Document(args) => commands::document::execute(args).await,
        Command::Persona(args) => commands::persona::execute(&cli.global, args).await,
        Command::Charter(args) => commands::charter::execute(&cli.global, args).await,
        Command::Hud(args) => commands::hud::run(&cli.global, args).await,
        Command::System(args) => commands::system::run(&cli.global, args).await,
        Command::Github(args) => commands::github::run(&cli.global, args).await,
        Command::Sessions(args) => commands::sessions::execute(&cli.global, args).await,
        Command::Config(args) => commands::config::execute(&cli.global, args).await,
        Command::Model(args) => commands::model::execute(&cli.global, args).await,
        Command::Embedder(args) => commands::embedder::execute(args).await,
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn schedule_checks_never_observe_or_hold_the_router() {
        use clap::Parser;
        for verb in ["check", "tick", "daemon"] {
            let cli = super::Cli::try_parse_from(["mecha", "trigger", verb]).unwrap();
            assert!(!cli.command.runs_a_model() && !cli.command.is_one_run());
        }
    }

    #[test]
    fn wait_check_never_observes_or_holds_the_router() {
        use clap::Parser;
        let cli =
            super::Cli::try_parse_from(["mecha", "tasks", "check-wait", "task-lamp", "token"])
                .unwrap();
        assert!(!cli.command.runs_a_model() && !cli.command.is_one_run());
    }

    #[test]
    fn week_never_observes_or_holds_the_router() {
        use clap::Parser;
        let cli = super::Cli::try_parse_from(["mecha", "tasks", "week"]).unwrap();
        assert!(!cli.command.runs_a_model());
        assert!(!cli.command.is_one_run());
    }

    #[test]
    fn census_never_observes_or_holds_the_router() {
        use clap::Parser;
        for flags in [vec![], vec!["--json"]] {
            let cli = super::Cli::try_parse_from(
                ["mecha", "sessions", "census"].into_iter().chain(flags),
            )
            .unwrap();
            assert!(!cli.command.runs_a_model());
            assert!(!cli.command.is_one_run());
        }
    }

    #[test]
    fn the_call_report_never_observes_or_holds_the_router() {
        use clap::Parser;
        for flags in [vec![], vec!["--json"], vec!["--days", "7", "-n", "5"]] {
            let cli =
                super::Cli::try_parse_from(["mecha", "sessions", "calls"].into_iter().chain(flags))
                    .unwrap();
            assert!(!cli.command.runs_a_model());
            assert!(!cli.command.is_one_run());
        }
    }

    #[test]
    fn mail_rule_commands_do_not_probe_or_hold_a_model() {
        use clap::Parser;
        for args in [
            vec!["mecha", "mail", "rule", "list"],
            vec!["mecha", "mail", "rule", "show", "notice"],
            vec!["mecha", "mail", "rule", "pause-all"],
            vec!["mecha", "mail", "rule", "test", "notice"],
            vec!["mecha", "mail", "rule", "undo", "ledger-row"],
        ] {
            let cli = super::Cli::try_parse_from(args).unwrap();
            assert!(!cli.command.runs_a_model());
            assert!(!cli.command.is_one_run());
        }
    }

    /// An early exit releases this process's router hold: the file a real
    /// hold wrote is gone once `release_run_hold` — what `exit_with` calls
    /// before `std::process::exit` — has run. Before, the hold lived in
    /// `dispatch`'s frame and a non-zero exit left the file behind.
    #[test]
    fn an_early_exit_releases_the_run_hold() {
        let dir = std::env::temp_dir().join(format!("mecha-run-hold-{}", std::process::id()));
        let holds = mecha_core::hold::Holds::new(&dir);
        let held = holds
            .try_hold("http://127.0.0.1:9", "mecha eval")
            .unwrap()
            .expect("no switch is pending in a fresh directory");
        assert_eq!(holds.live("http://127.0.0.1:9").len(), 1);
        *super::RUN_HOLD.lock().unwrap() = Some(held);
        super::release_run_hold();
        assert!(
            holds.live("http://127.0.0.1:9").is_empty(),
            "the hold outlived the exit"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// No command ends the process around the hold: every non-zero exit in
    /// the commands goes through `exit_with`, which releases it first. A bare
    /// `std::process::exit` added later is how the leak comes back.
    #[test]
    fn no_command_exits_around_the_hold() {
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut stack = vec![src.clone()];
        let mut found = Vec::new();
        while let Some(dir) = stack.pop() {
            for entry in std::fs::read_dir(&dir).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    stack.push(path);
                } else if path.extension().is_some_and(|e| e == "rs") && path != src.join("main.rs")
                {
                    let text = std::fs::read_to_string(&path).unwrap();
                    for (i, line) in text.lines().enumerate() {
                        let code = line.trim_start();
                        if !code.starts_with("//") && code.contains("std::process::exit(") {
                            found.push(format!("{}:{}", path.display(), i + 1));
                        }
                    }
                }
            }
        }
        assert!(
            found.is_empty(),
            "exit through `crate::exit_with`: {found:?}"
        );
    }

    /// D13: a command holds the router for its life only where it runs a
    /// model. Held per command, `tasks stop` — the way to stop a detached
    /// `tasks work` — waited behind a switch waiting for that same run, and
    /// serve's board page (`tasks list`) timed out while a switch was pending.
    #[test]
    fn only_a_subcommand_that_runs_a_model_holds_the_router_for_its_life() {
        use clap::Parser;
        let one_run = |argv: &[&str]| {
            let cli = super::Cli::try_parse_from(argv).expect("parses");
            cli.command.runs_a_model() && cli.command.is_one_run()
        };
        for held in [
            &["mecha", "run", "hello"][..],
            &["mecha", "tasks", "work", "task-1a2b3c4d"],
            &["mecha", "tasks", "read", "--recent"],
            &["mecha", "tasks", "sweep"],
            &["mecha", "mail", "classify"],
            &["mecha", "frontdoor", "triage"],
            &["mecha", "sessions", "appraise", "--probe"],
        ] {
            assert!(one_run(held), "{held:?} runs a model and must hold");
        }
        for free in [
            &["mecha", "tasks", "list"][..],
            &["mecha", "tasks", "sweep", "--dry-run"],
            &["mecha", "tasks", "stop", "task-1a2b3c4d"],
            &["mecha", "tasks", "shape", "task-1", "decide"],
            &["mecha", "tasks", "lane", "task-1", "shared"],
            &["mecha", "mail", "recent"],
            &["mecha", "frontdoor", "list"],
            &["mecha", "workflow", "list"],
            &["mecha", "serve"],
            &["mecha", "sessions", "list"],
            &["mecha", "model", "list"],
        ] {
            assert!(
                !one_run(free),
                "{free:?} runs no model here and must not hold"
            );
        }
    }

    /// The hold's label is a subcommand name and nothing else: not a flag's
    /// value, not a word of the prompt.
    #[test]
    fn a_holds_label_is_never_user_content() {
        let label = |args: &[&str]| super::subcommand_label(args.iter().map(|a| a.to_string()));
        assert_eq!(
            label(&["--provider", "local", "run", "my secret plan"]),
            "run"
        );
        assert_eq!(label(&["tasks", "work", "task-1"]), "tasks");
        assert_eq!(label(&["--system", "classified", "run", "x"]), "run");
        assert_eq!(label(&["nothing-known"]), "");
    }

    use super::*;

    #[cfg(feature = "memory-prototype")]
    #[test]
    fn memory_never_loads_a_model_holds_the_router_or_announces_features() {
        for mut tail in [
            vec!["key-generate"],
            vec![
                "backup",
                "--destination",
                "copy",
                "--destination-key",
                "key",
            ],
            vec![
                "restore",
                "--current",
                "current",
                "--current-key",
                "key",
                "--destination",
                "copy",
                "--destination-key",
                "key",
            ],
        ] {
            let mut argv = vec!["mecha", "memory-session"];
            argv.append(&mut tail);
            argv.extend([
                "--experimental",
                "--db",
                "test.memory-prototype.sqlite",
                "--key-file",
                "source.key",
            ]);
            let command = Cli::try_parse_from(argv).unwrap().command;
            assert!(!command.runs_a_model());
            assert!(!command.is_one_run());
            assert!(!command.announces_features());
        }
    }

    /// `mecha features enable browser --yes`, the update skill's line, is
    /// the global `--yes` on an `enable`: what `features::execute` is
    /// handed as its answer to whether to build the browser's image (and
    /// to no other install's question), before or after the subcommand.
    #[test]
    fn the_update_skills_enable_carries_the_global_yes() {
        for argv in [
            ["mecha", "features", "enable", "browser", "--yes"],
            ["mecha", "--yes", "features", "enable", "browser"],
        ] {
            let cli = Cli::try_parse_from(argv).unwrap();
            assert!(cli.global.yes, "{argv:?}");
            let Command::Features(args) = cli.command else {
                panic!("not features: {argv:?}");
            };
            assert!(matches!(
                args.cmd,
                Some(commands::features::Cmd::Enable { .. })
            ));
        }
        let asked = Cli::try_parse_from(["mecha", "features", "enable", "browser"]).unwrap();
        assert!(!asked.global.yes);
    }

    /// The router snapshot is taken where a default provider can be resolved,
    /// and never by `mecha doctor`, whose module doc promises no network.
    #[test]
    fn doctor_does_not_probe_the_router_and_a_run_does() {
        let cmd = |argv: &[&str]| Cli::try_parse_from(argv).unwrap().command;
        assert!(!cmd(&["mecha", "doctor"]).runs_a_model());
        assert!(!cmd(&["mecha", "model", "list"]).runs_a_model());
        assert!(cmd(&["mecha", "run", "hello"]).runs_a_model());
        assert!(cmd(&["mecha", "mail", "classify"]).runs_a_model());
        // Reading the judges' table asks nothing; asking takes the hold a
        // picture at a time, never for the whole run.
        let judged = cmd(&["mecha", "imagelearn", "calibrate"]);
        assert!(judged.runs_a_model() && !judged.is_one_run());
        assert!(!cmd(&["mecha", "imagelearn", "calibrate", "--report"]).runs_a_model());
        // The collector's summary pass asks a model, and holds for itself.
        assert!(cmd(&["mecha", "github", "collect"]).runs_a_model());
        assert!(!cmd(&["mecha", "github", "collect"]).is_one_run());
        assert!(!cmd(&["mecha", "github", "collect", "--no-summaries"]).runs_a_model());
        // A scorecard names its model: eval observes, and never follows.
        assert!(cmd(&["mecha", "eval", "cases.toml"]).runs_a_model());
        // Retirement counts the rows of the model in use, so it must see the
        // router's resident model (#346).
        assert!(cmd(&["mecha", "rules", "propose-retirements"]).runs_a_model());
        assert!(!cmd(&["mecha", "eval", "cases.toml"]).may_follow());
        assert!(cmd(&["mecha", "run", "hello"]).may_follow());
    }

    /// A recorded-session replay holds the router for its life; a persona
    /// replay holds per sample and waits out other holds before each, so a
    /// process-wide hold would make two of them wait on each other forever.
    #[test]
    fn a_persona_replay_holds_per_sample_not_for_its_life() {
        let cmd = |argv: &[&str]| Cli::try_parse_from(argv).unwrap().command;
        assert!(cmd(&["mecha", "replay", "some-session"]).is_one_run());
        let persona = cmd(&["mecha", "replay", "--persona", "a-chat", "--at", "4"]);
        assert!(persona.runs_a_model());
        assert!(!persona.is_one_run());
        // Its judges hold per picture the same way, and take no session.
        let judge = cmd(&["mecha", "replay", "--judge", "a.jsonl", "b.jsonl"]);
        assert!(judge.runs_a_model());
        assert!(!judge.is_one_run());
        assert!(Cli::try_parse_from(["mecha", "replay", "s", "--judge", "a.jsonl"]).is_err());
        assert!(Cli::try_parse_from(["mecha", "replay", "--sheet", "x.html"]).is_err());
    }

    /// `--force` overrides a measurement, and a rollback measures nothing:
    /// the parser refuses the pair, not a check in the body (#564).
    #[test]
    fn force_with_rollback_is_refused_at_the_parser() {
        assert!(
            Cli::try_parse_from(["mecha", "setup", "engine", "--rollback", "--force"]).is_err()
        );
        assert!(Cli::try_parse_from(["mecha", "setup", "engine", "--upgrade", "--force"]).is_ok());
        assert!(Cli::try_parse_from(["mecha", "setup", "engine", "--adopt", "--force"]).is_ok());
    }
}
