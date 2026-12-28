//! Turning CLI flags plus config into a ready-to-run [`Agent`].
//!
//! Every command that runs an agent goes through here, so precedence is
//! defined once: config file, then environment, then flags.

use crate::approve::TerminalApprover;
use crate::GlobalOpts;
use anyhow::{Context, Result};
use mecha_core::agent::Agent;
use mecha_core::config::SearchBackendConfig;
use mecha_core::config::{Config, PermissionMode};
use mecha_core::harness::Lever;
use mecha_core::mcp::{self, McpClient};
use mecha_core::search::{
    Exa, ResultLedger, SearchBackend, SearchChain, Searxng, Tavily, WebOpen, WebSearch,
};
use mecha_core::subagent::{Subagent, SubagentProfile};
use mecha_core::tool::{Approver, ModeApprover, Registry, ToolCtx};
use std::path::PathBuf;
use std::sync::Arc;

pub struct Prepared {
    pub agent: Agent,
    pub provider_name: String,
    pub model: String,
    pub workspace: PathBuf,
    /// The resolved config, for commands that need to build a *second*
    /// connection — `eval` and its judge model. **`config.agent` does not
    /// carry the learned-rules block; `agent` does.** `build` appends the
    /// block to a private clone of the agent config (the registry it is
    /// matched against exists only there), so a caller that builds another
    /// agent from this field starts without rules — every current one
    /// (`probe`, `replay`) overwrites `system_prompt` from
    /// a recorded config anyway.
    pub config: Config,
    /// The active sandbox, for surfaces that describe what `shell` actually
    /// is — the TUI's /tools modal. The tools themselves already hold it.
    pub sandbox: Arc<mecha_core::sandbox::Sandbox>,
    /// The todo tool the agent is actually using, for the TUI's live pane.
    pub todo: Option<Arc<mecha_core::tool::todo::TodoTool>>,
    /// The skill tool the agent is actually using, for the TUI's /skills
    /// modal. `None` when the run carries no skills — which is also the
    /// answer to "why is /skills empty", so the modal says so rather than
    /// showing a blank list.
    pub skill: Option<Arc<mecha_core::tool::skill::SkillTool>>,
    /// The messaging route, when `[messages]` is enabled — the front-end
    /// sets this run's identity on it once the session exists, and reads
    /// the store for waiting-mail notices.
    pub mailbox: Option<Arc<mecha_core::mailbox::MailboxRoute>>,
    /// Held for the lifetime of the run: dropping a client kills its server.
    pub _mcp: Vec<Arc<McpClient>>,
    /// Which levers this run carries off, for `RunConfig::levers_off` —
    /// computed here, once, from the switches the agent was built with, so
    /// every front-end records the same answer for the same flags.
    pub levers_off: Vec<Lever>,
    /// The learned-rules block this run carries and the ids in it, as
    /// rendered against the run's registry in `build` — what
    /// `RunConfig::rules_hash` and `rule_ids` record. `RulesCarried::none()`
    /// when the lever is off or there is no store: recorded and empty, not
    /// unknown.
    pub rules: mecha_core::learning::RulesCarried,
    /// What a driven run forced and found (D1b), for the run record;
    /// `None` on every run that is not driven.
    pub driven: Option<mecha_core::driven::Forced>,
}

/// Everything except the model connection. Split out so `mecha tools` can list
/// what an agent *would* have without needing provider credentials.
pub struct PreparedTools {
    pub registry: Registry,
    /// The scripted refusals this run was started with, for `build` to
    /// check against the final registry — the one the subagent profiles
    /// have joined, which `prepare_tools` has not yet seen.
    pub denials: Vec<mecha_core::tool::DenialRule>,
    pub sandbox: Arc<mecha_core::sandbox::Sandbox>,
    pub workspace: PathBuf,
    pub config: Config,
    pub(crate) goal_charter: Option<(PathBuf, Option<std::ops::Range<usize>>)>,
    pub approver: Arc<dyn Approver>,
    /// A concrete handle onto the registered todo tool, so a UI can poll
    /// `items()` live. `None` when the tool is disabled or an MCP server
    /// shadowed it.
    pub todo: Option<Arc<mecha_core::tool::todo::TodoTool>>,
    /// A concrete handle onto the registered skill tool, so a UI can read the
    /// carried set and what has been loaded so far. `None` when the run
    /// carries no skills or an MCP server shadowed the tool.
    pub skill: Option<Arc<mecha_core::tool::skill::SkillTool>>,
    /// The messaging route, when `[messages]` is enabled — `message_send`
    /// holds a clone, the agent's context gets it attached in `build`, and
    /// the front-end sets the run's identity on it once a session exists.
    pub mailbox: Option<Arc<mecha_core::mailbox::MailboxRoute>>,
    /// The `compact` tool's channel to the loop, resolved once here because
    /// two callers must answer the same question and one of them cannot see
    /// the other's answer: the registry is assembled in `prepare_tools` (the
    /// tool has to exist before subagents are built, so a child that
    /// allowlists it shares the parent's), while `ToolCtx` is built in
    /// `build`. Computing "does this run compact at all" in both places is
    /// two spellings of one rule, which is how a run gets the tool and no
    /// channel — or a channel and no tool.
    ///
    /// `Some` only when the run has a compaction threshold at all:
    /// `[agent] compact_at_tokens` is off by default and derives from the
    /// window, so a provider that declares no window has compaction disabled
    /// — and paraphrasing somebody's conversation because it got long is
    /// their decision, not one a tool may take on their behalf.
    pub compact_requested: Option<Arc<std::sync::atomic::AtomicBool>>,
    /// Whether a person is in this run's conversation — stamped on every
    /// command its `shell` runs (`closure::POSTURE_ENV`), so `mecha tasks
    /// set` run from inside a run can tell the owner's approval from a lane
    /// closing its own task. See [`posture_for`].
    pub posture: mecha_core::closure::RunPosture,
    pub _mcp: Vec<Arc<McpClient>>,
    /// What a driven run forced (D1b); `build` completes it.
    pub driven: Option<mecha_core::driven::Forced>,
}

/// The posture a front-end's run gets, unless it names one
/// (`GlobalOpts::run_posture`). A delegated task is always `delegated`,
/// whatever its approver: a closure is the owner's verdict on it. A chat,
/// the TUI or `mecha run` with a person at the approver is `interactive` —
/// and only while the approver actually **asks** them: `mode` is the
/// resolved permission mode, so `-y`, `permission_mode = "allow"` or a TUI
/// switched out of `ask` is `unattended`, as `serve::chat::web_posture`
/// already treats a web chat with approvals off (found on review of #293:
/// `interactive` alone said a prompt *could* reach a person, not that it
/// would). Everything else — triggers, the front door, mail, Slack, voice,
/// and the web before a session says otherwise (`serve::chat` stamps its
/// own) — is `unattended`, the direction that refuses.
pub fn posture_for(
    surface: Option<mecha_core::session::SessionKind>,
    interactive: bool,
    mode: PermissionMode,
) -> mecha_core::closure::RunPosture {
    use mecha_core::closure::RunPosture;
    use mecha_core::session::SessionKind as K;
    match surface {
        Some(K::Task) => RunPosture::Delegated,
        Some(K::Chat | K::Tui | K::Run | K::Test) if interactive && mode == PermissionMode::Ask => {
            RunPosture::Interactive
        }
        // A surface nobody named is unknown, and unknown is never clean: a
        // new front end that forgets to name itself refuses rather than
        // closing (review of #293).
        _ => RunPosture::Unattended,
    }
}

/// Whether this run works in its own folder without asking
/// (`mecha_core::tool::WorkFolderApprover`, the owner's ruling of
/// 2026-12-12): a front end said the workspace is one the harness made for
/// it ([`GlobalOpts::own_work_folder`]), nobody is at it, and the mode is
/// `ask` — the one mode whose answer with nobody there was "refuse every
/// write". `read-only` still refuses them and `allow` still passes all, as
/// the owner set them. One function, so the approver, the grants and what
/// the run is told cannot disagree.
pub fn works_unasked(opts: &GlobalOpts, interactive: bool, mode: PermissionMode) -> bool {
    opts.own_work_folder && !interactive && mode == PermissionMode::Ask
}

/// The approver of a run [`works_unasked`] is true of, from the config it
/// runs under. A function, so the front end that tells the run what goes
/// ahead (`tasks::Reach`) asks the same value that decides it.
pub fn work_folder_approver(cfg: &Config) -> mecha_core::tool::WorkFolderApprover {
    // The sandbox as configured: such a run's grants read only, so no call
    // mounts a writable place this does not already count.
    let sandbox = mecha_core::sandbox::Sandbox::new(cfg.sandbox.clone());
    mecha_core::tool::WorkFolderApprover {
        routed: cfg.outbox.tools.clone(),
        commands_confined: sandbox.writes_stay_in_workspace() && !sandbox.can_reach_network(),
    }
}

/// Whether `request_access` belongs on this registry: a person can answer it
/// here ([`jail_requests_answered`]), no allowlist or `[tools]` list left it
/// out, and grants are on. The whole gate, in one place, so it is tested
/// against the options each surface really builds.
///
/// **Not `global_config_only`.** That flag means "no project layer", and the
/// web and Slack doors set it as a trigger does, so a gate that also refused
/// it took the tool away from exactly the two surfaces whose cards answer it
/// (2026-10-18, found by the owner asking the web chat for a folder: the
/// model had no `request_access` to call). Triggers are excluded by surface.
pub fn offers_request_access(opts: &GlobalOpts, cfg: &Config, interactive: bool) -> bool {
    let name = mecha_core::tool::request_access::NAME;
    let allowed = opts.tools.is_empty() || opts.tools.iter().any(|t| t == name);
    let disabled = cfg.tools.disabled.iter().any(|t| t == name)
        || (!cfg.tools.enabled.is_empty() && !cfg.tools.enabled.iter().any(|t| t == name));
    jail_requests_answered(opts.surface, interactive, cfg.tools.permission_mode)
        && allowed
        && !disabled
        && !opts.no_grants
}

/// Whether a `request_access` call on this surface can reach a person — the
/// registration gate in `prepare_tools`, whose comment has the reasons.
pub fn jail_requests_answered(
    surface: Option<mecha_core::session::SessionKind>,
    interactive: bool,
    mode: PermissionMode,
) -> bool {
    use mecha_core::session::SessionKind as K;
    match surface {
        Some(K::Web | K::Slack) => true,
        Some(K::Chat | K::Tui | K::Run) => interactive && mode == PermissionMode::Ask,
        _ => false,
    }
}

/// Whether a front end has a person at it, for its posture: its stdin is a
/// terminal **and** no run's `shell` started it. A `mecha chat` piped from a
/// delegated run's shell would otherwise read its approvals from the pipe
/// and stamp `interactive` on its own shell's children — a nested front end
/// forging the owner's approval (review of #294). A registration found
/// anywhere on the chain, or one that cannot be read, is not a person.
/// The shell registry's reading of this process, taken once and latched for
/// its life — the one reading every front end's posture uses (`prepare_tools`,
/// the TUI's re-stamp on `/mode` and `/model`, and `serve`). Read at the first
/// front end's start, so a front end a run's shell started, then detached and
/// reparented, is still not a person when it re-stamps later (review of #294:
/// the TUI re-read it live and could stamp `interactive` after the run's
/// shell was gone). Off Linux the registry answers `Unreadable` while any
/// run's shell is live, so a front end started then stays unattended until
/// restarted.
pub fn startup_shell_reading() -> &'static mecha_core::closure::ShellReading {
    static READING: std::sync::OnceLock<mecha_core::closure::ShellReading> =
        std::sync::OnceLock::new();
    READING.get_or_init(mecha_core::closure::ShellReading::from_registry)
}

pub fn front_end_interactive(
    stdin_is_terminal: bool,
    shell: &mecha_core::closure::ShellReading,
) -> bool {
    stdin_is_terminal && *shell == mecha_core::closure::ShellReading::NotRegistered
}

/// Build an agent. `interactive` decides whether an un-approved tool call can
/// prompt a human or must fall back to the configured [`PermissionMode`].
pub async fn prepare(opts: &GlobalOpts, interactive: bool) -> Result<Prepared> {
    prepare_carrying(opts, interactive, Carried::default()).await
}

/// What a rebuild keeps of the build before it: the tools whose state
/// belongs to the open conversations, not to the agent.
#[derive(Default, Clone)]
pub struct Carried {
    /// The old `todo` handle, registered where a fresh one would go.
    pub todo: Option<Arc<mecha_core::tool::todo::TodoTool>>,
    /// The old `skill` tool. Not registered again — the new build has its
    /// own enabled set and prompt block — but the new tool shares what each
    /// conversation loaded (`SkillTool::carrying`), or a model switch would
    /// unload every open chat's skills and lift their `tools:` narrowing.
    pub skill: Option<Arc<mecha_core::tool::skill::SkillTool>>,
}

impl Prepared {
    /// Put back the skills a resumed conversation had loaded, read from its
    /// transcript (`SkillTool::rehydrate`), under the key this agent's own
    /// runs load by. How many came back; 0 when the run carries no skills.
    pub fn restore_loaded_skills(&self, messages: &[mecha_core::message::Message]) -> usize {
        self.skill.as_ref().map_or(0, |skill| {
            skill.rehydrate(
                &mecha_core::tool::ConversationKey::of(&self.agent.context().tools),
                messages,
            )
        })
    }
}

/// [`prepare`], keeping what `carried` holds of a previous build: its `todo`
/// handle is registered where a fresh one would go, and its `skill` tool's
/// loaded skills are shared with the new one ([`Carried`]). A long-lived surface rebuilding for a model switch
/// (`crate::follow`) passes its old one, so the plan every open conversation
/// holds survives the switch — and it has to be passed *in*, not swapped in
/// afterwards: subagents are built from the registry as it stands at that
/// point, and a handle swapped in later leaves every child writing to a list
/// the parent and the page never read (review of #347).
pub async fn prepare_carrying(
    opts: &GlobalOpts,
    interactive: bool,
    carried: Carried,
) -> Result<Prepared> {
    let tools = prepare_tools_carrying(opts, interactive, carried).await?;
    finish_prepared_tools(tools, opts).await
}

/// Take `code` off `registry` where `profile` would not keep it, judging
/// `code` alone: narrowing the registry again would judge the subagents,
/// inserted since `prepare_tools` narrowed it, for the first time, and drop
/// them silently with code mode on and keep them with it off (review of
/// #774).
pub(crate) fn narrow_code(
    registry: &mut Registry,
    profile: mecha_core::tool::profile::ToolProfile,
    routed: &[String],
) {
    let kept = registry
        .get(mecha_core::tool::code::NAME)
        .is_some_and(|code| profile.keeps(code.as_ref(), routed));
    if !kept {
        registry.remove(mecha_core::tool::code::NAME);
    }
}

/// Code mode's interpreter for an agent built from `tools`, or `None` when
/// the run serves no `code` (`CODE-MODE-DESIGN.md` §7): the switch, then
/// `--no-code-tool` (`Lever::CodeTool`, which `mecha eval` throws), `--tool`
/// and `[tools]`, the same order every registration in `prepare_tools`
/// asks. Nothing is probed unless all of those say yes.
///
/// **A worker or sandbox that cannot start stops the start**: with the
/// switch on, an `Err` from [`mecha_core::interpreter::for_runs`] is
/// returned, never turned into a run without `code` — the preflight rule
/// `shell`'s sandbox follows, because a tool list that moves with a broken
/// install is how a guard degrades silently. The one exception is a binary
/// built without the interpreter (the cargo feature `monty`): one
/// `config.toml` is read by every build on the machine, and a switch a newer
/// build wrote must not take an older one down — the reasoning behind
/// `[features]` ignoring unknown keys. There `code` is not registered, the
/// row reads unready with why, and a run that named `code` says so.
///
/// Only the agent-building paths ask this — `prepare_tools` alone, which
/// `mecha mail` and `mecha tasks` build from, starts no worker.
pub async fn code_interpreter(
    tools: &PreparedTools,
    opts: &GlobalOpts,
) -> Result<Option<Arc<dyn mecha_core::interpreter::Interpreter>>> {
    use mecha_core::feature::{self, Feature};
    use mecha_core::tool::code::NAME;
    let cfg = &tools.config;
    let named = opts.tools.iter().any(|t| t == NAME);
    if let Some(why) = feature::unbuilt(Feature::Code) {
        if named {
            eprintln!(
                "mecha: {NAME} not registered — {why} ({})",
                feature::BUILD_WITH_MONTY
            );
        }
        return Ok(None);
    }
    if !feature::switched_on(cfg, Feature::Code) {
        if named {
            eprintln!(
                "mecha: {NAME} not registered — `code` is not switched on in [features] (`{}`)",
                feature::enable_command(cfg, Feature::Code)
            );
        }
        return Ok(None);
    }
    if named && !cfg.tools.registers(NAME) {
        eprintln!("mecha: {NAME} not registered — it is turned off in [tools]");
    }
    if opts.no_code_tool || !(opts.tools.is_empty() || named) || !cfg.tools.registers(NAME) {
        return Ok(None);
    }
    let home = mecha_core::work::mecha_home()?;
    mecha_core::interpreter::for_runs(&cfg.sandbox, &home)
        .await
        .map(Some)
        .context(
            "`[features] code` is on and code mode's interpreter cannot start, so nothing \
             starts without it (`mecha features disable code` runs without programs)",
        )
}

/// Ask a local server whether it is serving what config says it is.
///
/// One `GET /props`, on the `Sandbox::preflight` argument: config makes
/// claims a run then narrows around, and reading them back is cheaper and
/// more correct than reimplementing llama-server's slot arithmetic or
/// remembering that a vision model is two files.
///
/// Warns and never refuses — a mismatch makes a run compact at the wrong
/// moment or quietly not send a picture, and a preflight that can stop a
/// working machine from starting is one people turn off. Scoped to
/// `kind = "local"`: llama-server is the only server here known to answer
/// this endpoint, and a 404 from somebody else's would be noise on every
/// start.
async fn preflight_provider(cfg: &mecha_core::config::Config, opts: &GlobalOpts) {
    let Ok((name, pcfg)) = cfg.provider(opts.provider.as_deref()) else {
        return;
    };
    if pcfg.kind != "local" {
        return;
    }
    let Some(base_url) = pcfg.base_url.as_deref() else {
        return;
    };
    // Silent when the server is simply not up: that is a failure the next
    // request reports far better than a startup line can, and printing it
    // here would put a warning in front of every command on a machine whose
    // model is not running yet.
    // The run's model: under `--model` it is the one that answers, and a
    // router is asked about the model named (found on review).
    let model = opts.model.as_deref().or(pcfg.model.as_deref());
    let Some(props) = mecha_core::provider::preflight::fetch(base_url, model).await else {
        return;
    };
    // Compared as the run's model, not the entry's: behind a router the
    // props asked for are that model's, and comparing them with the entry's
    // printed "llama-server ignores the `model` field" — the one thing a
    // router does not do (found on review).
    let mut checked = pcfg.clone();
    checked.model = model.map(str::to_string);
    for line in mecha_core::provider::preflight::disagreements(&name, &checked, &props) {
        eprintln!("warning: {line}");
    }
}

/// A scripted refusal ahead of whatever answers otherwise: the principal's
/// denial channel, in an experiment's run and no other — a `Deny` is mined
/// as the owner's correction, and a file exported against the real home
/// would author corrections nobody made. Loud on any other run, strict on
/// an unreadable file. **Every approver `prepare` builds goes through
/// here** — the parent loop's, each subagent's, the one a caller hands
/// `prepare_with_approver` — or a call the principal refused runs
/// unrefused wherever the wrapper was skipped (found on review). The
/// serve and voice surfaces install their own approver after `prepare`
/// and are not wrapped; both refuse to start under the variable at all,
/// since neither run is an experiment's.
fn scripted_refusals(
    approver: Arc<dyn Approver>,
) -> Result<(Arc<dyn Approver>, Vec<mecha_core::tool::DenialRule>)> {
    scripted_refusals_from(
        approver,
        std::env::var(mecha_core::tool::DENIALS_FILE_ENV).ok(),
        std::env::var(mecha_core::session::SESSION_KIND_ENV).ok(),
    )
}

/// The testable half: the gate and the wrap over explicit values, so the
/// three guarantees — any other kind stops the start, the experiment's
/// kind wraps, no file passes through — are measured without touching the
/// process's environment (found on review).
fn scripted_refusals_from(
    approver: Arc<dyn Approver>,
    file: Option<String>,
    kind: Option<String>,
) -> Result<(Arc<dyn Approver>, Vec<mecha_core::tool::DenialRule>)> {
    match file {
        Some(path) if !path.is_empty() => {
            anyhow::ensure!(
                mecha_core::tool::denials_file_applies(kind.as_deref()),
                "{} is an experiment's channel — a scripted refusal is mined as the owner's correction — and this run is not an experiment's; unset it",
                mecha_core::tool::DENIALS_FILE_ENV
            );
            let wrapped =
                mecha_core::tool::FileDenyApprover::load(std::path::Path::new(&path), approver)
                    .context("the denials file this run was started with")?;
            let rules = wrapped.rules().to_vec();
            Ok((Arc::new(wrapped), rules))
        }
        _ => Ok((approver, Vec::new())),
    }
}

/// Build an agent that asks a caller-supplied approver.
///
/// The TUI needs this: its approver talks to the event loop over a channel, and
/// `prepare` would otherwise install one that writes prompts straight to a
/// terminal the interface has taken over. The approver is still only consulted
/// in `Ask` mode — a run configured read-only stays read-only.
pub async fn prepare_with_approver(
    opts: &GlobalOpts,
    approver: Arc<dyn Approver>,
) -> Result<Prepared> {
    let mut tools = prepare_tools(opts, true).await?;
    if tools.config.tools.permission_mode == PermissionMode::Ask {
        tools.approver = scripted_refusals(approver)?.0;
    }
    preflight_provider(&tools.config, opts).await;
    let code = code_interpreter(&tools, opts).await?;
    let sites = sites_to_read(&tools.config, opts).await?;
    build(tools, code, sites, opts)
}

/// The clock every agent this process builds runs against.
///
/// One definition, called at both `Agent::new` sites. A subagent reading a
/// different clock than its parent would date its own work differently inside
/// one run, and an experiment's fixture instant has to reach the child or the
/// arm is not the comparison its manifest describes — `[fixtures]` replaces
/// the operator's world, and what day it is belongs to that world.
fn run_clock() -> Result<Arc<dyn mecha_core::clock::Clock>> {
    let fixture = mecha_core::experiment::fixture_now(
        &mecha_core::work::mecha_home()?,
        mecha_core::experiment::ExperimentRef::from_env().is_some(),
    )?;
    Ok(match fixture {
        Some(at) => Arc::new(mecha_core::clock::FixedClock(at)),
        None => Arc::new(mecha_core::clock::SystemClock),
    })
}

/// Whether a routed tool name belongs to a configured, prefixed MCP server
/// none of whose tools registered: nothing of that server can run, so nothing
/// it would route can run unstaged — the warning's whole concern — and a
/// server that failed has said so already.
fn routed_server_is_down(
    name: &str,
    servers: &[mecha_core::config::McpServerConfig],
    registered: &[&str],
) -> bool {
    servers
        .iter()
        // Only a prefixed server: one with `prefix_tools = false` registers
        // its tools bare, so a route spelled `<name>__…` never matches them
        // and the real tool runs unstaged — exactly what the warning is for
        // (review of #698).
        .filter(|m| m.prefix_tools != Some(false))
        .map(|m| m.name.as_str())
        .find(|s| {
            name.strip_prefix(*s)
                .is_some_and(|rest| rest.starts_with("__"))
        })
        .is_some_and(|s| {
            let prefix = format!("{s}__");
            !registered.iter().any(|t| t.starts_with(&prefix))
        })
}

fn build(
    tools: PreparedTools,
    code: Option<Arc<dyn mecha_core::interpreter::Interpreter>>,
    // The owner's sites this run may read, from `sites_to_read`.
    sites: Option<Vec<String>>,
    opts: &GlobalOpts,
) -> Result<Prepared> {
    let denials = tools.denials.clone();
    let cfg = tools.config;
    let goal_charter = tools.goal_charter;
    let mut driven = tools.driven;

    let (provider_name, provider_cfg) = cfg.provider(opts.provider.as_deref())?;
    let mut provider = mecha_core::provider::build(provider_cfg)?;

    let model = model_for(opts, provider_cfg, provider.as_ref());

    // Fallbacks, resolved at startup so a typo'd name fails on every start
    // rather than only on the outage that needed it. `--no-fallback` is the
    // strictness switch; eval forces it, because a scorecard produced by a
    // different model than the one it names measures nothing.
    if !provider_cfg.fallbacks.is_empty() && !opts.no_fallback {
        let mut fallbacks = Vec::new();
        for name in &provider_cfg.fallbacks {
            anyhow::ensure!(
                name != &provider_name,
                "provider {provider_name:?} lists itself as a fallback"
            );
            let (fb_name, fb_cfg) = cfg.provider(Some(name)).with_context(|| {
                format!("fallback {name:?} of provider {provider_name:?} is not configured")
            })?;
            fallbacks.push((fb_name, mecha_core::provider::build(fb_cfg)?));
        }
        provider = Box::new(mecha_core::provider::Failover::new(provider, fallbacks));
    }

    // The standing grants, each through `grant::admit`. A refused line is
    // skipped — a narrowing, so failing closed — and said aloud on every
    // start, so it never looks applied.
    let (grants, refused) = standing_grants(&cfg, opts);
    for line in refused {
        eprintln!("mecha: {line} — not granted");
    }
    let grants_off = grants.is_off();
    let mut ctx = ToolCtx {
        workspace: tools.workspace.clone(),
        grants,
        shell_timeout: std::time::Duration::from_secs(cfg.tools.shell_timeout_secs),
        security: cfg.security.clone(),
        // Resolved against the *primary* provider's window; a turn served by
        // a narrower fallback inherits a budget sized for the primary. Known
        // and accepted — fallbacks are turn-local and empty by default, and a
        // budget that flapped per-turn would make transcripts incomparable.
        output_budget_bytes: cfg
            .tools
            .resolved_output_budget(provider_cfg.context_window),
        // Resolved in `prepare_tools` beside the tool's registration; see
        // `PreparedTools::compact_requested` for why it is not decided twice.
        compact_requested: tools.compact_requested.clone(),
        // `compact_requested`'s own shape: presence is the enablement, and
        // `--no-step-escalation` has already folded into `cfg.agent
        // .step_escalation` above (`prepare_tools`), so this is the one
        // place that decides it. `Agent::run_in` mints a fresh `Mutex` per
        // run regardless — this initial one is never actually read from.
        step_escalation: step_escalation_slot(cfg.agent.step_escalation),
        run_posture: Some(tools.posture),
        ..ToolCtx::default()
    };

    // Validated even when --no-hooks skips installing them: a typo in a hook's
    // event name should fail on every start, not only on the runs that use it.
    let hooks = mecha_core::hooks::HookSet::from_config(&cfg.hooks)?;
    let hooks = (!opts.no_hooks && !hooks.is_empty()).then(|| Arc::new(hooks));
    let hooks_attached = hooks.is_some();
    // Approval rules: validated again here (config load already did) so a
    // rule set built any other way fails on every start too. Installed on the
    // parent and on every child below, like hooks and for the same reason —
    // a rule only ever narrows, and delegating must not be the way around
    // one. There is deliberately no `--no-rules` *flag*: a `forbid` is the
    // operator's standing word, and a switch that lifts it for one run is the
    // silently-degrading-guard shape. `opts.no_rules` is set by one caller,
    // `mecha eval`'s `force_reproducible`, because a scorecard must not vary
    // with this machine's rules file.
    // (Built below, after the outbox route, because which rules are live
    // depends on whether the route is.)

    // The outbox route. Opening the store here — not lazily at first stage —
    // makes an unwritable outbox a startup error instead of a mid-run
    // surprise on the one call that mattered.
    let outbox = if !opts.no_outbox && !cfg.outbox.tools.is_empty() {
        let root = match &cfg.outbox.dir {
            Some(dir) => dir.clone(),
            None => mecha_core::outbox::OutboxStore::default_root()?,
        };
        // Forecast the owner's act on each drafted message (ruling (a) of
        // 2026-09-29): a sealed ledger beside the items, readout only.
        let store = mecha_core::outbox::OutboxStore::open(root)?
            .with_forecasts(mecha_core::forecast::Window::Charter);
        Some(Arc::new(mecha_core::outbox::OutboxRoute::new(
            store,
            cfg.outbox.tools.iter().cloned(),
            cfg.outbox.publish_tools.iter().cloned(),
        )))
    } else {
        None
    };

    // Which rules are live is the route's to say, so the policy is built
    // here, after it — through `live_rules`, the pure half a table of tests
    // covers, because the glue (`--no-outbox`, `--no-rules`, `--tool`, the
    // provenance mark, the bail) was exactly the part two review passes kept
    // finding wrong and nothing measured (PR #148's review).
    let policy = Arc::new(if opts.no_rules {
        mecha_core::policy::ExecPolicy::empty()
    } else {
        let live = live_rules(
            &cfg.rules,
            |tool| outbox.as_ref().is_some_and(|route| route.routes(tool)),
            |tool| {
                !excluded_by_allowlist(std::slice::from_ref(&tool.to_string()), &opts.tools)
                    .is_empty()
            },
        )?;
        if !live.set_aside.is_empty() {
            eprintln!(
                "mecha: {} project-layer [[rule]] entr{} name a tool `[outbox] tools` routes \
                 to staging and are set aside for this run — a staged call is reviewed at \
                 release, not judged by rules",
                live.set_aside.len(),
                if live.set_aside.len() == 1 {
                    "y"
                } else {
                    "ies"
                }
            );
        }
        // On `tracing::warn!`, the channel the sibling project-layer drops in
        // `merge_file` use: visible at the default `warn` filter (an `info`
        // was below it, so the config the refusal recommends had an invisible
        // caveat — PR #150's review) and filterable, where an `eprintln!`
        // every start was the nag the `--tool` reasoning argues against.
        for i in &live.unreached_forbids {
            tracing::warn!(
                rule = i + 1,
                tool = %cfg.rules[*i].tool,
                "a `forbid` on a routed tool is not reached while the route is on — the call \
                 becomes a draft a person can release; it is the gate `--no-outbox` runs against"
            );
        }
        policy_for(
            &live.rules,
            cfg.approval.strict_inline_eval,
            driven.is_some(),
        )?
    });

    // Subagents are built from the same tool pool but get their own registry —
    // an allowlist, not an inheritance. Do this before the parent takes
    // ownership of the registry.
    let mut registry = tools.registry;

    // Closing a task is the owner's act — §5.4's closure appraisal fires only
    // inside `tasks set`, so a model-driven `kg_task_update {status: done}`
    // consumed that one-shot moment silently. The guard also protects the owner's
    // task fields on both create and update. Wrapped HERE, before the subagent
    // loop below clones the pool, or a child registry would hold the
    // unwrapped handle — the delegation hole `withhold_tool`'s own doc names.
    // The wrapper keeps the inner tool's name and schema (the re-insert
    // lands on the same registry key) and deliberately extends the
    // description — the guard is a real capability change, and a
    // byte-identical spec would read `Match` in `tools_hash` across it.
    // (`tasks set` itself is unaffected: it calls through `prepare_tools`'s
    // registry directly, which this — the model-facing build — never touches.)
    //
    // The guard refuses *every* status write through the wrapped
    // `kg_task_update` (review of #293: a model could otherwise reopen a
    // closed task with nothing recorded). The copy `tasks work` and
    // `questions` pull back off this registry via `withhold_tool` — D5's
    // "the harness's hand" — is the wrapped one, and `move_task` reaches
    // past the guard through `Tool::unguarded` to move a task to `waiting`
    // or back to its pre-run status. It enforces the closure rule itself:
    // a closing status is refused there too, because a closure is the
    // *owner's* act on every path and `tasks set` is its one caller.
    crate::closure_guard::guard(&mut registry);
    for profile in &cfg.subagents {
        // The registry replaces duplicates. Reserve both driver names even
        // when this run would skip the profile or withhold the browser.
        anyhow::ensure!(
            !matches!(profile.name.as_str(), "browse" | "browse_site"),
            "subagent `{}` uses a reserved browser tool name. Rename it in `[[subagents]]`.",
            profile.name
        );
        if opts.tool_profile.is_some() {
            // `code` is not in the pool yet (it is built after every other
            // tool, below), and `build_subagent` builds the child's own over
            // the child's registry; it is judged once that is built.
            let excluded: Vec<&str> = profile
                .tools
                .iter()
                .filter(|t| registry.get(t).is_none() && *t != mecha_core::tool::code::NAME)
                .map(String::as_str)
                .collect();
            if !excluded.is_empty() {
                if !opts.tools_from_trigger {
                    eprintln!(
                        "mecha: subagent `{}` not registered — `--tool-profile` excludes {}",
                        profile.name,
                        excluded.join(", ")
                    );
                }
                continue;
            }
        }
        // `--tool` narrows the pool deliberately, and a subagent whose profile
        // names something the narrowing excluded is not a misconfiguration —
        // it is a subagent the caller has just said they do not want. Skip it,
        // loudly. Failing here instead made `--tool` unusable on any machine
        // with a subagent configured: `mecha run --tool fs_read` died on
        // `research` needing `web_search`, which is not what the flag means.
        //
        // The distinction is what keeps `build_subagent`'s error worth having:
        // a name that is missing *without* an active allowlist is still a
        // typo, and still fatal.
        {
            let excluded = excluded_by_allowlist(&profile.tools, &opts.tools);
            if !excluded.is_empty() {
                // Quiet under a trigger's own allowlist: that file names
                // exactly what the run may carry, so the skip is the config
                // working, not a surprise worth a journal line every morning.
                if !opts.tools_from_trigger {
                    eprintln!(
                        "mecha: subagent `{}` not registered — `--tool` excludes {}",
                        profile.name,
                        excluded.join(", ")
                    );
                }
                continue;
            }
        }
        // A profile naming `code` in a run that withholds code mode — the
        // switch on and the build able, but `--no-code-tool` (which `mecha
        // eval` throws), a `--tool` list without it, or `[tools]` — is a
        // subagent this run has said it does not want, as above: skipped,
        // loudly. Off or not built is still fatal, by name
        // (`subagent_code_refusal`): that is configuration, not this run.
        let names_code = profile
            .tools
            .iter()
            .any(|t| t == mecha_core::tool::code::NAME);
        if names_code
            && code.is_none()
            && mecha_core::feature::unbuilt(mecha_core::feature::Feature::Code).is_none()
            && mecha_core::feature::switched_on(&cfg, mecha_core::feature::Feature::Code)
        {
            if !opts.tools_from_trigger {
                eprintln!(
                    "mecha: subagent `{}` not registered — this run withholds `code`",
                    profile.name
                );
            }
            continue;
        }
        // A profile may point at a different provider entry entirely.
        let (_, child_provider_cfg) = cfg.provider(profile.provider.as_deref())?;
        let child = build_subagent(
            profile,
            &registry,
            &cfg,
            child_provider_cfg,
            &ctx,
            hooks.as_ref(),
            &policy,
            outbox.as_ref(),
            code.as_ref(),
        )?;
        // A `--tool-profile` judges the child's own `code` as it judges the
        // parent's (`narrow_code`): by what it declares, alone. One the
        // profile would not keep takes the subagent with it, loudly, rather
        // than handing the parent a program reach the profile refused.
        if let Some(tool_profile) = opts.tool_profile {
            let kept = child
                .agent()
                .registry()
                .get(mecha_core::tool::code::NAME)
                .is_none_or(|c| tool_profile.keeps(c.as_ref(), &cfg.outbox.tools));
            if !kept {
                if !opts.tools_from_trigger {
                    eprintln!(
                        "mecha: subagent `{}` not registered — `--tool-profile` excludes its `code`",
                        profile.name
                    );
                }
                continue;
            }
        }
        registry.insert(Arc::new(child));
    }

    // `browse` (BROWSER-DESIGN.md §4): a driver run with a new browser per
    // call, built here beside the subagents because it is one, with the
    // same hooks, approval rules and outbox route a configured child gets.
    // Behind its switch, and thrown by `--no-browse`, which `mecha eval`
    // forces. Never on a persona's list: `persona_agent` builds its own.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    if let Some(launcher) = browse_launcher(&cfg, opts)? {
        let browse = browse_tool(&cfg, provider_cfg, launcher, &ctx, &hooks, &policy, &outbox)?;
        register_driver(&mut registry, Arc::new(browse), &cfg, opts);
    }
    // `browse_site`: the vault's browser and not this machine's, so it asks
    // for no launcher. Under the same switch, and thrown by the same flag.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    if let Some(sites) = sites {
        let browse_site = browse_site_tool(
            &cfg,
            provider_cfg,
            opts.model.clone(),
            sites,
            &ctx,
            &hooks,
            &policy,
            &outbox,
        )?;
        register_driver(&mut registry, Arc::new(browse_site), &cfg, opts);
    }

    // The guard's presence is a startup invariant, not a hope about line
    // order: `closure_guard::guard` above is positional, and a refactor
    // that loses it must fail every start rather than ship a surface where
    // the model can close tasks around `mecha tasks set`.
    crate::closure_guard::verify(&registry)?;

    // `code`, built after every tool `prepare_tools` and the subagents put
    // here (`CODE-MODE-DESIGN.md` §7), so the learned rules, the capability
    // block and the run record all see it; the agent builds it again after
    // each later registration (`Agent::enable_code`). A `--tool-profile`
    // narrows it as it narrowed the rest, by what it declares.
    if let Some(interpreter) = &code {
        let route = outbox.clone();
        registry.insert(Arc::new(mecha_core::tool::code::CodeTool::over(
            &registry,
            |n| route.as_ref().is_some_and(|o| o.routes(n)),
            Arc::clone(interpreter),
        )));
        if let Some(profile) = opts.tool_profile {
            narrow_code(&mut registry, profile, &cfg.outbox.tools);
        }
    }

    // A scripted refusal that can never fire is measured as an owner who
    // refused: said here, against the registry the subagent profiles have
    // joined — the check ran before they had, and called a rule naming one
    // inert as it fired (found on review).
    for (rule, why) in mecha_core::tool::inert_rules(&denials, &registry) {
        eprintln!(
            "mecha: the scripted refusal of `{}` ({}) {why}, so it will never fire",
            rule.tool, rule.reason
        );
    }

    // Learned rules ride at the end of the system prompt — still inside the
    // cached prefix, and they only change at consolidation time. Read-only:
    // an agent that has learned nothing yet must not create state by starting.
    //
    // Rendered *here*, after the subagents above joined the registry and
    // before the agent is built, because which rules a run carries is
    // decided against the run's registry — a rule scoped to `shell` loads
    // only where `shell` is registered (`learning::carried_in`), and MCP
    // tools and subagents are part of that answer. An earlier draft rendered
    // at the end of `prepare_tools`, before subagents existed, so a rule
    // scoped to a subagent tool could never match (found on review). What
    // is still inserted later is the front-end's own tools — `ask_user`,
    // recall, the TUI's — after `prepare` returns and before `RunConfig::of`
    // reads the registry; a rule scoped to one of those would never match,
    // and `Situation::of_run`'s doc says so. Nothing else touches the system
    // prompt after this point, so the block stays last. What was rendered is
    // kept for `RunConfig`, whose `rules_hash` and `rule_ids` are this pair;
    // a record that named a hash and a set from two different moments would
    // be a record of nothing.
    // The agent's config with the block appended; `cfg` itself stays as
    // loaded, since `provider_cfg` above still borrows it.
    let mut agent_cfg = cfg.agent.clone();
    if opts.tool_profile.is_some() || outbox.is_some() {
        let routed: Vec<String> = outbox
            .as_ref()
            .map(|r| r.routed().map(str::to_owned).collect())
            .unwrap_or_default();
        let capabilities = mecha_core::tool::profile::capability_prompt(&registry, &routed);
        let base = agent_cfg.resolve_system_prompt()?.unwrap_or_default();
        agent_cfg.system_prompt = Some(format!("{base}\n\n{capabilities}"));
        agent_cfg.system_prompt_file = None;
    }
    let mut rules = mecha_core::learning::RulesCarried::none();
    if !opts.no_learned_rules {
        if let Some(store) = mecha_core::learning::LearningStore::open_existing_default() {
            // The cap's warning half (the gate in `mecha learn` is the
            // refusal half): a domain over budget degrades every run this
            // block rides in, so it is said where the run starts — the
            // routed-name-matches-no-tool precedent.
            for (domain, n) in store.over_budget_domains().unwrap_or_default() {
                eprintln!(
                    "mecha: learned rules for `{domain}` number {n}, over the cap of {} — \
                     adherence degrades; `mecha learn` will consolidate before it may add",
                    mecha_core::learning::MAX_ACTIVE_RULES_PER_DOMAIN
                );
            }
            // A domain holding rules that ride in no prompt is silent by
            // construction — same shape as a routed outbox name matching no
            // tool, and said at the same moment for the same reason.
            // Measured against every domain something loads, not just what a
            // *run* carries: `triage` is read by the mail classifier's own
            // pass, so warning about it would be false, permanent, and — worse
            // — the place a genuinely unrouted domain would hide.
            // Same shape one level down: a rule scoped to a tool the
            // front-end inserts after this block is rendered can never
            // load, and nothing but this line would say so.
            for (domain, what, text) in store
                .unloadable_rules(mecha_core::learning::RUN_DOMAINS)
                .unwrap_or_default()
            {
                eprintln!(
                    "mecha: a `{domain}` rule is scoped to {what} — it can never load: {text}"
                );
            }
            let routed = mecha_core::learning::routed_domains();
            for domain in store.unrouted_domains(&routed).unwrap_or_default() {
                eprintln!(
                    "mecha: rules for `{domain}` are never loaded — nothing carries that \
                     domain, so they cannot fire. Check the filename, or route it."
                );
            }
            // The surface the front-end says it is — and *not* the test
            // override. `MECHA_SESSION_KIND` is a corpus mark on the session
            // record (`Session::create` applies it there); applied to the
            // matched key it would take every surface-scoped rule out of
            // each `mecha exp` trial (spawned as `experiment` over a seeded
            // copy of the real store) and out of every smoke test, so the
            // trial measured a prompt the machine never renders and the
            // smoke test never exercised the shipped block (found on
            // review). `rules_surface` is its own field so the two may
            // disagree; the record keeps what was matched either way.
            let surface = opts.surface;
            let situation = mecha_core::situation::Situation::of_run(
                &registry
                    .iter()
                    .map(|t| t.name().to_string())
                    .collect::<Vec<_>>(),
                Some(&tools.workspace),
            )
            .on(surface)
            // The goal the front-end handed us, from a store the owner
            // wrote — never the conversation's anchor, which does not exist
            // yet and may later name a goal this block was not matched on.
            .toward(opts.goal.clone().map(Into::into));
            if let Ok(dir) = mecha_core::session::Session::default_dir() {
                ctx.goal_examples =
                    mecha_core::planning::examples(&dir, &situation).unwrap_or_default();
            }
            rules = store.rules_carried_for(mecha_core::learning::RUN_DOMAINS, &situation)?;
            // D1: a learned file that does not parse is skipped rather than
            // failing the run, and said here, where the run starts (the
            // routed-name precedent). doctor repeats it for the surfaces
            // whose stderr nobody sees.
            for s in &rules.skipped {
                eprintln!(
                    "mecha: learned rules for `{}` could not be read, so this run carries \
                     none of them — fix or remove {}: {}",
                    s.domain,
                    s.path.display(),
                    s.error
                );
            }
            if let Some(block) = rules.block.clone() {
                let base = agent_cfg.resolve_system_prompt()?.unwrap_or_default();
                agent_cfg.system_prompt = Some(if base.is_empty() {
                    block
                } else {
                    format!("{base}\n\n{block}")
                });
                agent_cfg.system_prompt_file = None;
            }
        }
    }
    let mut agent = Agent::new(
        provider,
        registry,
        tools.approver,
        ctx,
        agent_cfg,
        Some(model.clone()),
    )?
    .with_pricing(provider_cfg.pricing())
    .with_context_window(provider_cfg.context_window)
    .with_clock(run_clock()?)
    // Read-only: what the run happened under, recorded beside what it did.
    // `eval` and the probes build their own per-case contexts and so stay
    // unsampled — see `Agent::with_homeostat`.
    .with_homeostat();
    if opts.dynamic_goals {
        agent = agent.with_dynamic_goals();
        if let Some((path, range)) = goal_charter {
            agent = agent.with_goal_charter(path, range)?;
        }
    }

    if let Some(hooks) = hooks {
        agent.set_hooks(hooks);
    }
    agent.set_policy(Arc::clone(&policy));
    // A rule naming a tool that is not registered — `shel`, or an MCP tool
    // whose server did not come up — loads clean and judges nothing. Same
    // shape as the `[outbox]` warnings below, and it fires on every start
    // for the same reason; `--tool` narrowing is the caller saying so, and is
    // silent.
    // What registered, read once for both checks below.
    let registered: Vec<&str> = agent.registry().iter().map(|t| t.name()).collect();
    for name in policy.tools() {
        let narrowed_out =
            !excluded_by_allowlist(std::slice::from_ref(&name.to_string()), &opts.tools).is_empty();
        // A server that did not start, said already: nothing of it can run
        // for the rule to judge (review of #698).
        if agent.registry().get(name).is_none()
            && !narrowed_out
            && !routed_server_is_down(name, &cfg.mcp, &registered)
        {
            eprintln!(
                "mecha: [[rule]] names `{name}`, which is not a registered tool — check the \
                 spelling, or this rule judges nothing"
            );
        }
    }
    if let Some(outbox) = outbox {
        // A typo in `[outbox] tools` means the *real* tool executes unrouted,
        // silently — the degrading-sandbox shape. It cannot be a hard error
        // (a routed tool's MCP server may be legitimately off today), so say
        // it out loud on every start instead.
        //
        // Except when `--tool` excluded it: that is the caller naming exactly
        // what they want, not a mistake, and a warning that fires every
        // morning on a deliberately narrowed run is how a real typo later
        // gets ignored.
        for name in outbox.routed() {
            let narrowed_out =
                !excluded_by_allowlist(std::slice::from_ref(&name.to_string()), &opts.tools)
                    .is_empty();
            if agent.registry().get(name).is_none() && !narrowed_out {
                // A name under a configured server whose tools are all
                // missing is that server down, said above — not a typo to
                // hunt for (the owner's fresh Mac, 2026-10-14: eight lines
                // blamed spelling for two servers that did not start).
                if routed_server_is_down(name, &cfg.mcp, &registered) {
                    continue;
                }
                eprintln!(
                    "mecha: [outbox] routes `{name}`, which is not a registered tool — \
                     check the spelling, or this routing protects nothing"
                );
            }
        }
        // A name declared a publish but not routed is worse than a typo: the
        // tool executes for real, unstaged, while config reads as though it
        // were under review. Same shape as the warning above, and it fires on
        // every start for the same reason.
        for name in outbox.publishes() {
            if !outbox.routes(name) {
                eprintln!(
                    "mecha: [outbox] calls `{name}` a publish but does not route it — \
                     add it to `tools`, or it executes unstaged"
                );
            }
        }
        agent.set_outbox(outbox);
    }
    // A tool that exists to send and is not routed executes for real, with
    // the interlock as its only guard — a mail server registered before
    // `[outbox] tools` named it was live mail, and nothing said so. Same
    // shape as the two warnings above, and it fires on every start for the
    // same reason. `--no-outbox` is the caller saying so deliberately, and
    // is silent. Tested one level down (`Registry::senders`), not here:
    // this function builds a live agent from a full config, and nothing in
    // `setup` is unit-tested at that level yet — a known gap, stated so
    // nobody reads the registry test as covering the warning.
    if !opts.no_outbox {
        for name in agent.registry().senders() {
            // `shell` can send when unconfined, and is a sender by
            // capability; its guard is the sandbox (`[sandbox]`), not the
            // outbox, and routing a shell command through a draft would stage
            // nothing a reviewer could read. Excluded here by name rather
            // than by a capability filter, because the filter that used to do
            // it (`!destructive`) also dropped the calendar cancellation.
            // A fetch from fixed addresses into the workspace is left out one
            // level down, by its class (`Registry::senders`).
            if name == "shell" {
                continue;
            }
            let routed = agent
                .context()
                .outbox
                .as_ref()
                .is_some_and(|o| o.routes(name));
            if !routed {
                eprintln!(
                    "mecha: `{name}` can send and is not routed through the outbox — add it to \
                     `[outbox] tools`, or it executes unstaged"
                );
            }
        }
    }
    if let Some(mb) = &tools.mailbox {
        agent.set_mailbox(Arc::clone(mb));
    }
    // From here the agent keeps `code` built last, over whatever the front
    // end inserts after `prepare` returns (`recall`, `ask_user`, the TUI's).
    // A profile that narrowed it away keeps it away.
    #[cfg_attr(not(feature = "memory-prototype"), allow(unused_mut))]
    let mut library_unread = false;
    if let Some(interpreter) = code {
        if agent.registry().get(mecha_core::tool::code::NAME).is_some() {
            agent.enable_code(interpreter);
            // The library's functions, read once from the home store. A
            // store that cannot be read is said and the run goes without:
            // the library adds reach to nothing, so its absence loosens
            // nothing.
            #[cfg(feature = "memory-prototype")]
            if !opts.no_code_library {
                match mecha_core::work::mecha_home()
                    .and_then(|home| mecha_core::memory_home::library(&home))
                {
                    Ok(Some(library)) => agent.offer_library(library),
                    Ok(None) => {}
                    Err(e) => {
                        library_unread = true;
                        eprintln!(
                            "mecha: the code library could not be read, so `code` is offered none of its functions: {e:#}"
                        );
                    }
                }
            }
            // And held to the profile after each rebuild, not only this once.
            if let Some(profile) = opts.tool_profile {
                agent.narrow_code_by(profile, cfg.outbox.tools.clone());
            }
        }
    }

    // D1b's other direction: a driven run is refused if any surface it
    // forced off is still attached. The switches were thrown on `opts` and
    // the config forced in `prepare_tools`, so this should never fire; it is
    // the check that a future path around them stops the start rather than
    // running with the owner's servers, hooks, grants or mailbox, or a tool
    // nobody named (§7: an allowlist, never a sweep).
    if let Some(forced) = driven.as_mut() {
        forced.shell_rule_loaded = policy.rules_for("shell").next().is_some();
        let mut attached = Vec::new();
        if !tools._mcp.is_empty() {
            attached.push(format!("{} MCP server(s)", tools._mcp.len()));
        }
        if hooks_attached {
            attached.push("hooks".to_string());
        }
        if !grants_off {
            attached.push("grants".to_string());
        }
        if tools.mailbox.is_some() {
            attached.push("the mailbox".to_string());
        }
        let names: Vec<String> = agent
            .registry()
            .iter()
            .map(|t| t.name().to_string())
            .collect();
        let unlisted = mecha_core::driven::unlisted(names.iter().map(String::as_str));
        if !unlisted.is_empty() {
            attached.push(format!(
                "tools outside the allowlist: {}",
                unlisted.join(", ")
            ));
        }
        if !attached.is_empty() {
            anyhow::bail!(
                "refusing a driven run: still attached — {}",
                attached.join("; ")
            );
        }
    }

    // A library that could not be read was not on for this run, whatever
    // the switches say: the record must not count the run with those that
    // carried one.
    let thrown = levers_off(opts, &cfg);
    let levers_off: Vec<Lever> = Lever::ALL
        .into_iter()
        .filter(|l| thrown.contains(l) || (library_unread && *l == Lever::CodeLibrary))
        .collect();
    Ok(Prepared {
        agent,
        provider_name,
        model,
        workspace: tools.workspace,
        config: cfg,
        levers_off,
        rules,
        sandbox: tools.sandbox,
        todo: tools.todo,
        skill: tools.skill,
        mailbox: tools.mailbox,
        _mcp: tools._mcp,
        driven,
    })
}

/// Which levers ([`Lever`]) a run built from `opts` over `cfg` carries
/// **off** — the value `RunConfig::levers_off` records.
///
/// A pure function of the *switches*, never of what a store held or what
/// the built agent ended up with: an empty rules store leaves `LearnedRules`
/// on, because the lever was not thrown, and a provider with no
/// `context_window` leaves `CompactTool` on for the same reason — the
/// realised surface is `RunConfig::tools` and `system_prompt`'s to say, on
/// the same record, and `Lever`'s docs say which field answers which
/// question. (One variant briefly recorded its effect instead, and the field
/// then meant two things a reader could not tell apart; found on review.)
///
/// **`cfg` must be the config the agent was built from, after
/// [`fold_agent_switches`] has run on it** — `build` passes the very value
/// `Agent::new` took its `AgentConfig` from. The four switches that live in
/// config (`[agent] step_escalation|boredom|compact_validate`,
/// `[messages] enabled`) are read straight off it, never re-folded from the
/// flag here: an earlier version folded a private copy, which made the
/// record independent of whether `prepare_tools` had folded the real one —
/// delete that fold and the agent ran with boredom on while the record said
/// off, with every test green (found on review). Reading the agent's own
/// config makes that record impossible: whatever the fold did or did not
/// do, the record names the value the agent runs with. Paired with
/// [`switch_off`], and tested against it: forcing a lever off through one
/// must read as off through the other, or `mecha eval`'s bare arm and the
/// record's would name different sets.
pub fn levers_off(opts: &GlobalOpts, cfg: &Config) -> Vec<Lever> {
    let agent = &cfg.agent;
    Lever::ALL
        .into_iter()
        .filter(|lever| match lever {
            Lever::Mcp => opts.no_mcp,
            Lever::LearnedRules => opts.no_learned_rules,
            Lever::Hooks => opts.no_hooks,
            Lever::Outbox => opts.no_outbox,
            Lever::Fallback => opts.no_fallback,
            Lever::Messages => opts.no_messages || !cfg.messages.on(),
            Lever::Skills => opts.no_skills,
            Lever::Charter => opts.no_charter,
            Lever::CompactTool => opts.no_compact_tool,
            Lever::StepEscalation => !agent.step_escalation,
            Lever::StepChecks => !agent.step_checks,
            Lever::GoalGuidance => !agent.goal_guidance,
            Lever::ApprovalRules => opts.no_rules,
            Lever::Boredom => !agent.boredom,
            Lever::CompactValidate => !agent.compact_validate,
            Lever::PredictiveCompaction => !agent.predictive_compaction,
            Lever::CarriedState => !agent.carried_state,
            Lever::SituationBrief => !agent.situation_brief,
            // Removed levers: off in every record, as a default run
            // always recorded them, so old and new rows compare.
            Lever::PastAppraisals | Lever::SuccessExamples => true,
            // The appraiser lives in the memory build; a record must not
            // say it was on in a build that cannot make one.
            Lever::InRunAppraisal => !agent.in_run_appraisal || !cfg!(feature = "memory-prototype"),
            Lever::ControlCall => !agent.control_call || !cfg!(feature = "memory-prototype"),
            Lever::SystemRead => {
                opts.no_system_read
                    || !mecha_core::feature::switched_on(cfg, mecha_core::feature::Feature::System)
            }
            // The switch can be on even where browse_tool is compiled out.
            Lever::Browse => browse_off(opts, cfg),
            Lever::Grants => opts.no_grants,
            // Off wherever `code_interpreter` registers nothing for the
            // switch's sake: thrown, switched off, or not in this build. A run
            // record must not say programs were on in a build that cannot run
            // them (review of #774). `[tools]` and `--tool` are `tools`' to
            // say, as `Lever::CodeTool`'s doc has it.
            Lever::CodeTool => code_off(opts, cfg),
            // The library is offered to `code` and read from the memory
            // store, so it is off wherever either is.
            Lever::CodeLibrary => {
                opts.no_code_library || code_off(opts, cfg) || !cfg!(feature = "memory-prototype")
            }
        })
        .collect()
}

/// Whether `browse` was switched off for this run. A Mac whose browser
/// image is not built starts without the tool (BRM4) and leaves this lever
/// on: the tool is absent because the machine could not supply it, which
/// the run's `tools` say, as [`Lever::CompactTool`] leaves its lever on
/// (owner's ruling, 2026-12-17). So a stale image and `--no-browse` are
/// told apart in the record: switch on and no `browse`, against the lever
/// off.
fn browse_off(opts: &GlobalOpts, cfg: &mecha_core::config::Config) -> bool {
    opts.no_browse
        || !cfg!(any(target_os = "linux", target_os = "macos"))
        || !mecha_core::feature::switched_on(cfg, mecha_core::feature::Feature::Browser)
}

/// What a chat on a long-lived surface (`mecha serve`) is told when the
/// owner switched `browse` on and the agent was built without it: on a Mac,
/// an image not built when the agent was (BRM4), which starts the surface
/// without the tool rather than dashboard-only (owner's ruling, 2026-12-17).
/// The surface's log is not where the owner looks, so the chat says it.
/// `None` where the agent has the tool, the owner did not ask for it, or
/// the start would have refused instead. `opts` are the ones the agent was
/// built with: a surface started with `--no-browse`, a `--tool` list
/// without `browse` or a `--tool-profile` left the tool out on purpose,
/// and is told nothing.
pub(crate) fn browse_missing_notice(
    cfg: &Config,
    opts: &GlobalOpts,
    agent: &Agent,
) -> Option<String> {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    let has_browse = agent
        .registry()
        .get(mecha_core::tool::browse::BROWSE)
        .is_some();
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    let has_browse = {
        let _ = agent;
        false
    };
    // `[tools]` is not the lever's to say, and it is this notice's: an
    // owner who turned the tool off there is told nothing.
    if has_browse || browse_off(opts, cfg) || !browse_registered(cfg) || browse_left_out(opts) {
        return None;
    }
    browse_image_notice()
}

/// Whether the command line left `browse` out of an agent whose switch is
/// on: a `--tool` list that does not name it, or a profile, which may
/// exclude it (only the tool itself can say, and it was not built).
fn browse_left_out(opts: &GlobalOpts) -> bool {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    let named = opts
        .tools
        .iter()
        .any(|t| t == mecha_core::tool::browse::BROWSE);
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    let named = false;
    !(opts.tools.is_empty() || named) || opts.tool_profile.is_some()
}

#[cfg(target_os = "macos")]
fn browse_image_notice() -> Option<String> {
    image_notice(mecha_core::browser::vm::Vm::find_why().map(|_| ()))
}

/// The notice for each answer the Mac gives about its browser now, for an
/// agent built without `browse`.
#[cfg(target_os = "macos")]
fn image_notice(found: Result<(), mecha_core::browser::vm::Unready>) -> Option<String> {
    use mecha_core::browser::vm::Unready;
    match found {
        Err(Unready::Image(why)) => Some(format!(
            "browse is off in this server: {why}. A running `mecha serve` picks up the \
             built image when it restarts."
        )),
        Err(Unready::Version(why)) => Some(format!("browse is off in this server: {why}.")),
        Ok(()) => Some(
            "browse is off in this server: the browser's image was built after \
             `mecha serve` started; restart it to use browse."
                .into(),
        ),
        Err(Unready::Wall(_)) => None,
    }
}
#[cfg(not(target_os = "macos"))]
fn browse_image_notice() -> Option<String> {
    None
}

/// Whether `[tools]` registers `browse`; the name exists only where the
/// tool is built.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn browse_registered(cfg: &mecha_core::config::Config) -> bool {
    cfg.tools.registers(mecha_core::tool::browse::BROWSE)
}
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn browse_registered(_: &mecha_core::config::Config) -> bool {
    false
}

/// Whether `code` is off for the switch's sake ([`Lever::CodeTool`]).
fn code_off(opts: &GlobalOpts, cfg: &mecha_core::config::Config) -> bool {
    opts.no_code_tool
        || mecha_core::feature::unbuilt(mecha_core::feature::Feature::Code).is_some()
        || !mecha_core::feature::switched_on(cfg, mecha_core::feature::Feature::Code)
}

/// Throw one lever's switch on `opts`. The only place a [`Lever`] is mapped
/// to its flag in the *off* direction, so `mecha eval`'s bare arm and an
/// experiment's are built by the same hand. The `ApprovalRules` arm is the
/// second door onto `no_rules` (its doc names both); `Lever::bare` never
/// hands that lever in, so reaching it takes a caller naming it.
pub fn switch_off(opts: &mut GlobalOpts, lever: Lever) {
    match lever {
        Lever::Mcp => opts.no_mcp = true,
        Lever::LearnedRules => opts.no_learned_rules = true,
        Lever::Hooks => opts.no_hooks = true,
        Lever::Outbox => opts.no_outbox = true,
        Lever::Fallback => opts.no_fallback = true,
        Lever::Messages => opts.no_messages = true,
        Lever::Skills => opts.no_skills = true,
        Lever::Charter => opts.no_charter = true,
        Lever::CompactTool => opts.no_compact_tool = true,
        Lever::SystemRead => opts.no_system_read = true,
        Lever::Browse => opts.no_browse = true,
        Lever::Grants => opts.no_grants = true,
        Lever::CodeTool => opts.no_code_tool = true,
        Lever::CodeLibrary => opts.no_code_library = true,
        Lever::StepEscalation => opts.no_step_escalation = true,
        Lever::StepChecks => opts.no_step_checks = true,
        Lever::GoalGuidance => opts.no_goal_guidance = true,
        Lever::ApprovalRules => opts.no_rules = true,
        Lever::Boredom => opts.no_boredom = true,
        Lever::CompactValidate => opts.no_compact_validate = true,
        Lever::PredictiveCompaction => opts.no_predictive_compaction = true,
        Lever::CarriedState => opts.no_carried_state = true,
        Lever::SituationBrief => opts.no_situation_brief = true,
        // Removed levers have no switch left to throw: always off.
        Lever::PastAppraisals | Lever::SuccessExamples => {}
        Lever::InRunAppraisal => opts.no_in_run_appraisal = true,
        Lever::ControlCall => opts.no_control_call = true,
    }
}

/// The approval rules a run is judged by. A driven run keeps the
/// inline-eval floor behind its sandbox too: the owner's ruling
/// (`docs/DRIVER-DESIGN.md` R11), and its refusals are a count the run's
/// record is read by.
fn policy_for(
    rules: &[mecha_core::policy::RuleConfig],
    strict_inline_eval: bool,
    driven: bool,
) -> Result<mecha_core::policy::ExecPolicy> {
    let policy = mecha_core::policy::ExecPolicy::from_config(rules, strict_inline_eval)?;
    Ok(if driven {
        policy.keeping_the_floor()
    } else {
        policy
    })
}

/// The surfaces a driven run drops (`docs/DRIVER-DESIGN.md` D1b), as levers:
/// thrown through [`switch_off`], so the run record's `levers_off` names
/// them by the same definitions `mecha eval`'s bare arm uses.
///
/// `Fallback` is not in the design's list and is here on the subagent
/// argument (§7): a fallback answers a turn on a model that is not the
/// arm's, which is both an egress nobody priced and a confound for D4's
/// split between harness and model.
pub const DRIVEN_OFF: [Lever; 7] = [
    Lever::Mcp,
    Lever::Hooks,
    Lever::Grants,
    Lever::Messages,
    Lever::SystemRead,
    Lever::Browse,
    Lever::Fallback,
];

/// Make `opts` a driven run's: no project layer, the [`DRIVEN_OFF`] levers
/// thrown, and the tool surface narrowed to [`mecha_core::driven::TOOLS`]
/// through `--tool`'s own narrowing. That narrowing, and no other mechanism,
/// because the startup check that warns about an `[outbox] tools` name with
/// no registered tool stays quiet for a name narrowed out this way, and
/// every routed name in the owner's global file would otherwise warn on
/// every driven start for a reason that is not a typo.
///
/// A caller's own `--tool` list narrows further, never wider. An
/// intersection that leaves nothing is refused: an empty list means *every*
/// tool to `--tool`, which is the opposite of what was asked.
pub fn force_driven(opts: &mut GlobalOpts) -> Result<()> {
    opts.global_config_only = true;
    for lever in DRIVEN_OFF {
        switch_off(opts, lever);
    }
    let tools: Vec<String> = mecha_core::driven::TOOLS
        .iter()
        .filter(|t| opts.tools.is_empty() || opts.tools.iter().any(|k| k == *t))
        .map(|t| t.to_string())
        .collect();
    anyhow::ensure!(
        !tools.is_empty(),
        "a driven run's tools are {}, and `--tool` named none of them",
        mecha_core::driven::TOOLS.join(", ")
    );
    opts.tools = tools;
    opts.driven_run = true;
    Ok(())
}

/// Which of `wanted` an active `--tool` allowlist leaves out.
///
/// Empty when there is no allowlist, which is the load-bearing case: `--tool`
/// unset means "every tool", not "no tools", and reading it the other way is
/// what made `--tool` unusable on any machine with a subagent configured.
fn excluded_by_allowlist<'a>(wanted: &'a [String], allowlist: &[String]) -> Vec<&'a str> {
    if allowlist.is_empty() {
        return Vec::new();
    }
    wanted
        .iter()
        .filter(|t| !allowlist.iter().any(|kept| kept == *t))
        .map(String::as_str)
        .collect()
}

/// The standing grants a run on these options holds, and the `[[grant]]`
/// lines refused on the way — one computation for the context `build`
/// stamps and the lines that describe it, so they cannot disagree.
/// `--no-grants` is `Grants::off`, which no later step can widen.
pub fn standing_grants(
    cfg: &Config,
    opts: &GlobalOpts,
) -> (mecha_core::grant::Grants, Vec<String>) {
    if opts.no_grants {
        (mecha_core::grant::Grants::off(), Vec::new())
    } else {
        let (grants, refused) = mecha_core::grant::Grants::from_config(&cfg.grants);
        // A run that writes in its own folder without asking reads a
        // granted folder and writes nowhere in it: the approval in front of
        // each write there is what that run does without. Only a front end
        // with nobody at it sets the option, hence `false`.
        // (`tasks work --unattended`, `questions answer --unattended`); a
        // front end that set it with a person present would turn the
        // owner's write grants read-only in an attended run.
        if works_unasked(opts, false, cfg.tools.permission_mode) {
            (grants.reading_only(), refused)
        } else {
            (grants, refused)
        }
    }
}

/// One line saying what `shell` actually is right now. Shared between
/// `mecha tools` and the TUI's /tools modal, so the two cannot disagree about
/// the fact an operator most needs. Read off the sandbox as a call mounts it
/// — with the standing grants (`Sandbox::with_grants`) — or it said
/// "the workspace only" while every `shell` call mounted a granted directory
/// (review of #711). A conversation's own grants are `/grant`'s to list.
pub fn sandbox_line(
    sandbox: &mecha_core::sandbox::Sandbox,
    grants: &mecha_core::grant::Grants,
) -> String {
    let sandbox = &sandbox.with_grants(&grants.all());
    if sandbox.is_enabled() {
        format!(
            "sandbox: {} · network {} · reads {}",
            sandbox.backend().as_str(),
            // Landlock's "on" is a property of the backend, not a setting the
            // operator chose — say so, or the line reads like a config error.
            if sandbox.backend() == mecha_core::sandbox::Backend::Landlock {
                "reachable (landlock cannot close UDP)"
            } else if sandbox.can_reach_network() {
                "on"
            } else {
                "off"
            },
            if sandbox.reaches_beyond_workspace() {
                "beyond the workspace"
            } else {
                "the workspace only"
            }
        )
    } else {
        "sandbox: none — commands run as you, with your credentials".to_string()
    }
}

/// Whether this run carries the step-escalation slot, folding
/// `--no-step-escalation` over the config value the same way every other
/// flag in `prepare_tools`'s "flags override config" section does.
///
/// Pulled out as its own function, and paired with [`step_escalation_slot`]
/// below, because neither step is exercised by anything else: the loop gates
/// purely on `ToolCtx::step_escalation.is_some()`, so `cfg.agent
/// .step_escalation` is read nowhere but here. A `prepare_tools`/`build` run
/// through a real provider is not a test this crate has anywhere to hang —
/// see `a_subagent_inherits_the_window_its_compaction_threshold_derives_from`'s
/// own "skip if this machine cannot build one" escape — so without a plain
/// unit test on the mapping itself, dropping this fold (or the `.then` in
/// `step_escalation_slot`) to an unconditional `true`/`Some` would leave the
/// whole suite green while the feature shipped on for every run, `mecha
/// eval` included.
fn step_escalation_enabled(cfg_value: bool, no_step_escalation: bool) -> bool {
    cfg_value && !no_step_escalation
}

/// The `[agent]` switches a `--no-*` flag may narrow and never widen,
/// folded in one place, on the config the agent is then built from.
/// [`levers_off`] does **not** call this: it reads the folded config the
/// caller hands it, so the record is the agent's own value rather than a
/// second reading of the flag. (Two earlier shapes both let the record
/// diverge from the agent with every test green — an OR over the flag, then
/// a private re-fold here — because each answered from the flag whether or
/// not this fold had run on the real config; found on review, twice.)
/// The truth table over this function composed with `levers_off` is what
/// pins the mapping. The TUI's `record_config` does *not* fold: it records
/// `Live::levers_off`, the value the running agent was built with, because
/// the file may have moved since and `/mode` rebuilds nothing.
pub(crate) fn fold_agent_switches(agent: &mut mecha_core::config::AgentConfig, opts: &GlobalOpts) {
    agent.step_checks &= !opts.no_step_checks;
    agent.goal_guidance &= !opts.no_goal_guidance;
    agent.step_escalation = step_escalation_enabled(agent.step_escalation, opts.no_step_escalation);
    agent.boredom = agent.boredom && !opts.no_boredom;
    agent.compact_validate = agent.compact_validate && !opts.no_compact_validate;
    agent.predictive_compaction = agent.predictive_compaction && !opts.no_predictive_compaction;
    agent.carried_state = agent.carried_state && !opts.no_carried_state;
    agent.situation_brief = agent.situation_brief && !opts.no_situation_brief;
    agent.in_run_appraisal = agent.in_run_appraisal && !opts.no_in_run_appraisal;
    agent.control_call = agent.control_call && !opts.no_control_call;
}

/// The `ToolCtx` shape `compact_requested` already established: presence is
/// the enablement. See [`step_escalation_enabled`] for why this is its own
/// function rather than an inline `.then(...)` at the call site.
fn step_escalation_slot(
    enabled: bool,
) -> Option<Arc<std::sync::Mutex<Option<mecha_core::step::StepEscalation>>>> {
    enabled.then(|| Arc::new(std::sync::Mutex::new(None)))
}

/// `--model` pins, as `MECHA_MODEL` does (`Config::merge_env_from`). `build`
/// applies the flag's model *after* resolving the provider, so without this
/// a following default resolved to the sibling naming the resident model and
/// only its model string was replaced — `--model qwen3.8-27b` ran under
/// Gemma's entry and its 32,768-token window (found on review). The TUI's
/// `/model` rebuilds through here and is pinned the same way.
fn pin_named_model(cfg: &mut Config, opts: &GlobalOpts) {
    if opts.model.is_some() {
        cfg.pin_provider(opts.provider.as_deref());
    }
}

/// The model a run under `opts` names on the wire: `--model`, else the
/// entry the provider resolves to — a following default takes the router's
/// resident model (`provider::router`) — else the provider's own default.
/// The one resolution [`build`] records as `Prepared::model`, for a caller
/// that must know it before paying for a whole [`prepare`]: the nightly
/// picks the corpus slice it measures by it (`diagnose::Pick::Served`),
/// so its replays name the model that is already loaded.
///
/// **On a router, unknown is an error, never the default.** When nothing was
/// named and the entry sits on a router a `follow_loaded` entry stands for,
/// the name is checked against what that router had resident when this
/// process looked ([`router::resident_at`]). `Config::provider(None)` falls
/// back to the default entry whenever following fails — the router did not
/// answer, listed nothing readable, held none or two, or its resident model
/// is named by no entry or by several — and a replay naming that default
/// would load it over whatever is resident, or a model-less default would
/// name a placeholder as "the model in use" (found on review of #726). A
/// `--model` or `--provider` on the command line was pointed there on
/// purpose — by a person, or by `ruminate.sh`'s `MECHA_RUMINATE_PROVIDER` —
/// and is not checked; `pin.sh` passes none on a router that is followed.
///
/// [`router::resident_at`]: mecha_core::provider::router::resident_at
pub fn served_model(opts: &GlobalOpts) -> Result<String> {
    use mecha_core::provider::router;
    let cfg = load_config(opts)?;
    let (name, provider_cfg) = cfg.provider(opts.provider.as_deref())?;
    let provider = mecha_core::provider::build(provider_cfg)?;
    let model = model_for(opts, provider_cfg, provider.as_ref());
    if opts.model.is_none() && opts.provider.is_none() {
        if let Some(b) = provider_cfg.base_url.as_deref().map(router::base) {
            if router::followed_bases(&cfg).contains(&b) {
                ensure_resident(&b, &name, &model, router::resident_at(&b).as_deref())?;
            }
        }
    }
    Ok(model)
}

/// The pure half of [`served_model`]'s router check: `model` is what the
/// router at `base` has resident, or the run cannot claim it is in use.
fn ensure_resident(base: &str, entry: &str, model: &str, resident: Option<&str>) -> Result<()> {
    match resident {
        Some(r) if r == model => Ok(()),
        Some(r) => anyhow::bail!(
            "the router at {base} has `{r}` resident, and no single provider entry follows \
             it (the default resolved to `{entry}`, naming `{model}`) — a run naming `{model}` \
             would load it over `{r}`. Name one entry per model in config, or pass --provider."
        ),
        None => anyhow::bail!(
            "cannot tell which model the router at {base} has resident (it did not answer, \
             listed nothing readable, or held none or two), so `{model}` cannot be called the \
             model in use — and naming it could load it over whatever is. Nothing is replayed; \
             pass --provider or --model to choose."
        ),
    }
}

fn model_for(
    opts: &GlobalOpts,
    provider_cfg: &mecha_core::config::ProviderConfig,
    provider: &dyn mecha_core::provider::Provider,
) -> String {
    opts.model
        .clone()
        .or_else(|| provider_cfg.model.clone())
        .unwrap_or_else(|| provider.default_model().to_string())
}

/// The config a run under `opts` reads, with the flags that pin a provider
/// already applied — shared by [`prepare_tools`] and [`served_model`], so the
/// two cannot resolve different entries.
fn load_config(opts: &GlobalOpts) -> Result<Config> {
    let cwd = std::env::current_dir().context("cannot determine the working directory")?;
    let mut cfg = if opts.global_config_only {
        Config::load_global()?
    } else {
        Config::load(&cwd)?
    };
    pin_named_model(&mut cfg, opts);
    Ok(cfg)
}

/// Resolve config, workspace, tools, and the approval policy.
pub async fn prepare_tools(opts: &GlobalOpts, interactive: bool) -> Result<PreparedTools> {
    prepare_tools_carrying(opts, interactive, Carried::default()).await
}

/// Staged tools plus a frozen selected launch. No MCP child or provider has
/// started: a memory attachment can compare its launch digest first.
#[cfg(feature = "memory-prototype")]
pub struct SelectedGraphPreparation {
    pub tools: PreparedTools,
    pub launch: mcp::PreparedSelectedGraph,
    expected_tools: std::collections::BTreeSet<String>,
}

#[cfg(feature = "memory-prototype")]
impl SelectedGraphPreparation {
    pub async fn connect(mut self) -> Result<(PreparedTools, mcp::SelectedGraphTools)> {
        let graph = self.launch.connect().await?;
        for listed in graph.tools() {
            let name = &listed.descriptor().local_name;
            anyhow::ensure!(
                self.expected_tools.contains(name)
                    && !self.tools.config.tools.disabled.contains(name)
                    && self.tools.registry.get(name).is_none(),
                "selected graph tool `{name}` is withheld or collides with the local surface"
            );
        }
        let actual: std::collections::BTreeSet<_> = self
            .tools
            .registry
            .iter()
            .map(|tool| tool.name().to_string())
            .chain(
                graph
                    .tools()
                    .iter()
                    .map(|tool| tool.descriptor().local_name.clone()),
            )
            .collect();
        anyhow::ensure!(
            actual == self.expected_tools,
            "selected graph memory tools do not match the explicit tool allowlist"
        );
        for listed in graph.tools() {
            self.tools.registry.insert(Arc::clone(listed.tool()));
        }
        self.tools._mcp.push(Arc::clone(graph.client()));
        Ok((self.tools, graph))
    }
}

/// Prepare the existing builtin surface while suppressing ordinary MCP
/// attachment, then freeze exactly the owner-selected graph launch. The
/// original options must be used for finish/build and recorded lever metadata.
#[cfg(feature = "memory-prototype")]
pub async fn prepare_tools_for_memory_graph(
    opts: &GlobalOpts,
    interactive: bool,
    selection: &mecha_core::config::McpServerConfig,
    remote_names: &std::collections::BTreeSet<String>,
) -> Result<SelectedGraphPreparation> {
    use mecha_core::feature::{self, Feature};
    anyhow::ensure!(
        !opts.no_mcp && !opts.tools.is_empty(),
        "selected graph requires MCP and an explicit tool allowlist"
    );
    let mut local_opts = opts.clone();
    local_opts.no_mcp = true;
    let tools = prepare_tools(&local_opts, interactive).await?;
    let matching: Vec<_> = tools
        .config
        .mcp
        .iter()
        .filter(|server| server.name == selection.name)
        .collect();
    anyhow::ensure!(
        matching.len() == 1,
        "selected graph configuration is missing or ambiguous"
    );
    let configured = matching[0];
    anyhow::ensure!(
        configured.from_operator
            && selection.from_operator
            && !configured.disabled
            && configured.owner_zone == selection.owner_zone
            && serde_json::to_value(configured)? == serde_json::to_value(selection)?
            && !opts.no_mcp_servers.contains(&configured.name)
            && feature::server_feature(configured) == Some(Feature::Graph)
            && feature::switched_on(&tools.config, Feature::Graph),
        "selected graph configuration changed or is no longer enabled"
    );
    let launch =
        mcp::prepare_selected_graph(configured, &tools.sandbox, &tools.workspace, remote_names)?;
    Ok(SelectedGraphPreparation {
        tools,
        launch,
        expected_tools: opts.tools.iter().cloned().collect(),
    })
}

/// Finish already-prepared tools after a surface-specific admission check.
/// Provider preflight and agent construction keep their ordinary single path.
pub async fn finish_prepared_tools(tools: PreparedTools, opts: &GlobalOpts) -> Result<Prepared> {
    preflight_provider(&tools.config, opts).await;
    let code = code_interpreter(&tools, opts).await?;
    let sites = sites_to_read(&tools.config, opts).await?;
    build(tools, code, sites, opts)
}

enum CheckSetup<'a> {
    Task(&'a mecha_core::wait::Wait),
    Schedule(&'a str, Option<&'a mecha_core::wait::CheckReach>),
}

pub(crate) async fn prepare_schedule_check(
    opts: &GlobalOpts,
    program: &str,
    reach: Option<&mecha_core::wait::CheckReach>,
) -> Result<Prepared> {
    prepare_program(opts, CheckSetup::Schedule(program, reach)).await
}

/// Only connect the server pinned at staging. Stop before preparing a
/// model provider or interpreter.
pub(crate) async fn prepare_mail_check(
    opts: &GlobalOpts,
    wait: &mecha_core::wait::Wait,
) -> Result<PreparedTools> {
    prepare_tools_for(
        opts,
        false,
        Carried::default(),
        Some(CheckSetup::Task(wait)),
    )
    .await
}

/// The unattended task's normal registry, jail, approval policy and
/// preflighted interpreter. No provider preflight (even a router probe
/// would be a request) and no session or model turn.
pub(crate) async fn prepare_check(
    opts: &GlobalOpts,
    wait: &mecha_core::wait::Wait,
) -> Result<Prepared> {
    prepare_program(opts, CheckSetup::Task(wait)).await
}

async fn prepare_program(opts: &GlobalOpts, check: CheckSetup<'_>) -> Result<Prepared> {
    let mut tools = prepare_tools_for(opts, false, Carried::default(), Some(check)).await?;
    // A subagent may itself require an omitted MCP server. No subagent
    // can be a repeatable read, so do not construct one.
    tools.config.subagents.clear();
    let code = code_interpreter(&tools, opts)
        .await?
        .context(mecha_core::wait::Failure::CodeOff)?;
    // A check only reads what it can read twice the same.
    build(tools, Some(code), None, opts)
}

/// [`prepare_tools`], with what a rebuild carries ([`prepare_carrying`]).
async fn prepare_tools_carrying(
    opts: &GlobalOpts,
    interactive: bool,
    carried: Carried,
) -> Result<PreparedTools> {
    prepare_tools_for(opts, interactive, carried, None).await
}

async fn prepare_tools_for(
    opts: &GlobalOpts,
    interactive: bool,
    carried: Carried,
    check: Option<CheckSetup<'_>>,
) -> Result<PreparedTools> {
    let Carried {
        todo: carried_todo,
        skill: carried_skill,
    } = carried;
    let cwd = std::env::current_dir().context("cannot determine the working directory")?;
    // A driven run is honoured through one door: a fresh one-shot `mecha
    // run`, which forces its switches (`force_driven`) before it gets here
    // (`docs/DRIVER-DESIGN.md` §6, D1b). Every other start under the mark is
    // refused, so a verb nobody thought about cannot build an agent with
    // the owner's surfaces attached and a driven label on its session.
    let marked = mecha_core::driven::marked();
    anyhow::ensure!(
        marked || !opts.driven_run,
        "a driven run needs `{}=driven` in its environment",
        mecha_core::session::SESSION_KIND_ENV
    );
    anyhow::ensure!(
        !marked || opts.driven_run,
        "`{}=driven` is a driven run, and a driven run is a fresh one-shot `mecha run`; \
         this command does not take it",
        mecha_core::session::SESSION_KIND_ENV
    );
    let mut cfg = load_config(opts)?;
    // And its switches thrown *before* anything below can spawn a server or
    // open a store: `build`'s audit of what ended up attached is the second
    // check, and by then an owner's MCP server would already have started.
    if opts.driven_run {
        let off = levers_off(opts, &cfg);
        let on: Vec<String> = DRIVEN_OFF
            .iter()
            .filter(|l| !off.contains(l))
            .map(|l| format!("{l:?}"))
            .collect();
        anyhow::ensure!(
            on.is_empty() && opts.global_config_only && !opts.tools.is_empty(),
            "refusing a driven run: its switches are not thrown ({}{}{})",
            on.join(", "),
            if opts.global_config_only {
                ""
            } else {
                " project layer;"
            },
            if opts.tools.is_empty() {
                " no tool allowlist"
            } else {
                ""
            }
        );
    }

    // --- flags override config ---
    if let Some(effort) = opts.effort {
        cfg.agent.effort = Some(effort);
    }
    if let Some(max_turns) = opts.max_turns {
        cfg.agent.max_turns = max_turns;
    }
    if opts.max_output_tokens.is_some() {
        cfg.agent.max_output_tokens = opts.max_output_tokens;
    }
    if opts.max_cost.is_some() {
        cfg.agent.max_cost_usd = opts.max_cost;
    }
    if opts.compact_at.is_some() {
        cfg.agent.compact_at_tokens = opts.compact_at;
    }
    fold_agent_switches(&mut cfg.agent, opts);
    if opts.no_thinking {
        cfg.agent.thinking = false;
        // Disabling thinking above `high` effort is rejected by the API. The
        // user asked for no thinking, so honour that and cap the effort.
        if matches!(
            cfg.agent.effort,
            Some(mecha_core::Effort::XHigh) | Some(mecha_core::Effort::Max)
        ) {
            cfg.agent.effort = Some(mecha_core::Effort::High);
        }
    }
    if let Some(system) = &opts.system {
        cfg.agent.system_prompt = Some(read_maybe_file(system)?);
        cfg.agent.system_prompt_file = None;
    }
    // A front-end's standing block, appended rather than replacing: `--system`
    // is the user's voice and this is the harness's, and clobbering the first
    // with the second would make configuring both impossible. It sits before
    // the date stamp so the parts that never change stay contiguous at the
    // front of the cached prefix.
    if let Some(extra) = &opts.system_extra {
        let base = cfg.agent.resolve_system_prompt()?.unwrap_or_default();
        cfg.agent.system_prompt = Some(if base.is_empty() {
            extra.clone()
        } else {
            format!("{base}\n\n{extra}")
        });
        cfg.agent.system_prompt_file = None;
    }
    // How to read a calendar reference, because a model has no clock and every
    // calendar or mail question is relative to one. Found by running it: asked
    // for "the next three days" the model queried a window in January, six
    // months stale, and the tool dutifully returned nothing wrong — just
    // nothing useful.
    //
    // **The standing instruction only: the reading itself is no longer here.**
    // This block used to carry the date, which gave a value that changes daily
    // the lifetime of a prompt that never changes — fine for a one-shot, and
    // wrong for a daemon, which is what `mecha serve` is. It told a Monday
    // morning voice call it was Sunday. The loop now reads the clock per
    // request and sends the reading as a run note, never stored
    // (`Agent::calendar_note`); see `mecha_core::clock` and
    // `mecha_core::date_context`.
    {
        let base = cfg.agent.resolve_system_prompt()?.unwrap_or_default();
        let guidance = mecha_core::date_context::GUIDANCE;
        cfg.agent.system_prompt = Some(if base.is_empty() {
            guidance.to_string()
        } else {
            format!("{base}\n\n{guidance}")
        });
        cfg.agent.system_prompt_file = None;
    }
    // Skills, at level 1: a name and a description each, and nothing else
    // until the model asks. They sit inside the cached prefix like the learned
    // rules, and change only when the user edits the store — so enabling or
    // disabling one re-pays the prefix for that session, which is the reason
    // nothing here may toggle per turn.
    //
    // Read-only and best-effort: a machine with no skills gets no block and no
    // tool, and one bad SKILL.md never stops the others loading.
    let skills = if opts.no_skills {
        Vec::new()
    } else {
        let dir = match cfg.skills.dir.clone() {
            Some(dir) => dir,
            None => mecha_core::skill::SkillStore::default_dir()?,
        };
        let (store, errors) = mecha_core::skill::SkillStore::load(&dir);
        // A skill that failed to parse is indistinguishable from one the model
        // chose not to use, which is the unrouted-domain shape: said at
        // startup, naming the file and the reason, or it is silent forever.
        for e in &errors {
            eprintln!(
                "mecha: skill `{}` did not load — {}",
                e.dir.file_name().and_then(|n| n.to_str()).unwrap_or("?"),
                e.why
            );
        }
        // And a name in config matching nothing on disk means a skill the user
        // believes is enabled and is not — the routed-outbox-name precedent.
        for name in store
            .unknown_names(&cfg.skills.enabled)
            .into_iter()
            .chain(store.unknown_names(&cfg.skills.disabled))
        {
            eprintln!(
                "mecha: [skills] names `{name}`, which is not a skill in {} — check the \
                 spelling, or the directory name",
                dir.display()
            );
        }
        // `--skill` narrows further, and only further: it intersects with
        // what config already selected rather than replacing it, so the flag
        // cannot turn on something `[skills] disabled` withheld. Same
        // direction as the project layer, for the same reason.
        let selected = store.select(&cfg.skills.enabled, &cfg.skills.disabled);
        if opts.skills.is_empty() {
            selected
        } else {
            // Two different silences to break, and only one is a missing
            // file. A skill that *exists* but sits outside `[skills] enabled`
            // (or inside `disabled`) intersects away to nothing — and for a
            // trigger, which derives `no_skills` from its own list, that means
            // the scheduled run carries no skills and no `skill` tool at all.
            // "My trigger names a skill and it never fires" needs an answer on
            // screen.
            for name in &opts.skills {
                if store.get(name).is_none() {
                    eprintln!(
                        "mecha: --skill names `{name}`, which is not a skill in {}",
                        dir.display()
                    );
                } else if !selected.iter().any(|s| &s.name == name) {
                    eprintln!(
                        "mecha: --skill names `{name}`, which `[skills]` withholds — it \
                         will not be carried, because narrowing cannot re-enable what \
                         config disabled"
                    );
                }
            }
            selected
                .into_iter()
                .filter(|s| opts.skills.iter().any(|n| n == &s.name))
                .collect()
        }
    };
    // Gated on the same condition the tool registration below is. A `--tool`
    // allowlist that omits `skill` (the shipped Slack path sets one from
    // `[slack] tools`) would otherwise leave a system prompt saying "call the
    // `skill` tool" with no such tool in the surface, costing the model a turn
    // on a call that can only fail.
    let skills: Vec<_> = if opts.tools.is_empty() || opts.tools.iter().any(|t| t == "skill") {
        skills
    } else {
        Vec::new()
    };
    if let Some(block) = mecha_core::skill::prompt_block(&skills) {
        let base = cfg.agent.resolve_system_prompt()?.unwrap_or_default();
        cfg.agent.system_prompt = Some(if base.is_empty() {
            block
        } else {
            format!("{base}\n\n{block}")
        });
        cfg.agent.system_prompt_file = None;
    }

    // The charter, right after skills and before learned rules: standing
    // priorities the owner wrote once, rendered straight into the prompt —
    // no progressive disclosure and no tool, unlike skills, because §11 says
    // this rides in the cached prefix "like RULES_CHAR_BUDGET" rather than
    // being loaded on demand. Global-only and read-only by construction: see
    // `mecha_core::charter`'s module doc for why there is no config field to
    // point this at a project file instead.
    let mut goal_charter = None;
    if !opts.no_charter {
        let charter_path = mecha_core::charter::Charter::default_path()?;
        // The legacy prompt loads best-effort, like skills and learned rules:
        // a malformed charter (bad TOML, a duplicate or empty id) must not brick
        // every legacy run until it is fixed. Dynamic goal requests instead
        // reload the charter and refuse malformed input before dispatch.
        // `mecha doctor` and `mecha charter`
        // are where that failure is surfaced as the emergency it is, since
        // stderr here is covered for a whole TUI session by the alternate
        // screen. Crossing the character budget is *not* one of these
        // failures — `Charter::load` still returns the document, on the
        // learned-rules `over_budget_domains` precedent of warning rather
        // than dropping what is over cap.
        let charter = mecha_core::charter::Charter::load(&charter_path).unwrap_or_else(|e| {
            let consequence = if opts.dynamic_goals {
                "dynamic goal requests require a readable, valid charter if one is present"
            } else {
                "starting with none"
            };
            eprintln!(
                "mecha: charter at {} did not load — {e:#} — {consequence}",
                charter_path.display()
            );
            mecha_core::charter::Charter::default()
        });
        if charter.over_budget() {
            eprintln!(
                "mecha: charter at {} is {} characters, over the {}-character budget — it \
                 still rides in the prompt in full, but costs more of the cached prefix than \
                 argued",
                charter_path.display(),
                charter.char_count(),
                mecha_core::charter::CHARTER_CHAR_BUDGET
            );
        }
        // The block asks for a `serves: charter:<id>` cite on the `todo`
        // tool, and only when `todo` will actually be in the surface — the
        // skills block's rule, one block over: a prompt naming a tool the
        // surface lacks costs the model a turn on a call that can only
        // fail. Asked of the same predicate `with_builtins` registers by,
        // with `--tool` applied the way it is applied further down.
        let todo_in_surface = {
            let mut tools = cfg.tools.clone();
            if !opts.tools.is_empty() {
                tools.enabled = opts.tools.clone();
            }
            tools.registers("todo")
        };
        let slot =
            if let Some(block) = mecha_core::charter::prompt_block_for(&charter, todo_in_surface) {
                let mut base = cfg.agent.resolve_system_prompt()?.unwrap_or_default();
                let start = base.len();
                if !base.is_empty() {
                    base.push_str("\n\n");
                }
                base.push_str(&block);
                let slot = start..base.len();
                cfg.agent.system_prompt = Some(base);
                cfg.agent.system_prompt_file = None;
                Some(slot)
            } else if opts.dynamic_goals {
                // Keep the same slot when the owner creates a charter after setup.
                let base = cfg.agent.resolve_system_prompt()?;
                let start = base.as_ref().map_or(0, String::len);
                cfg.agent.system_prompt = base;
                cfg.agent.system_prompt_file = None;
                Some(start..start)
            } else {
                None
            };
        goal_charter = Some((charter_path, slot));
    }

    if !opts.tools.is_empty() {
        cfg.tools.enabled = opts.tools.clone();
    }
    if opts.yes {
        cfg.tools.permission_mode = PermissionMode::Allow;
    }
    if opts.read_only {
        cfg.tools.permission_mode = PermissionMode::ReadOnly;
    }
    // The half of a driven run's forcing that is not a lever: the leak
    // guard, `trifecta = "block"`, `permission_mode = "allow"`, and no
    // subagent. After every flag is folded, so nothing later undoes it.
    anyhow::ensure!(
        !(opts.driven_run && opts.read_only),
        "a driven run's approvals are `allow` inside its sandbox; `--read-only` would refuse \
         every edit as a harness refusal"
    );
    let mut driven = opts.driven_run.then(|| mecha_core::driven::force(&mut cfg));

    let workspace = opts
        .workspace
        .clone()
        .or_else(|| cfg.tools.workspace.clone())
        .unwrap_or_else(|| cwd.clone());
    let workspace = if check.is_some() {
        workspace
            .canonicalize()
            .context(mecha_core::wait::Failure::WorkspaceMoved)?
    } else {
        workspace
            .canonicalize()
            .with_context(|| format!("workspace {} does not exist", workspace.display()))?
    };
    // A jail rooted where the secrets live is close to no jail. `$HOME`
    // contains `~/.mecha/` — the mail OAuth tokens, every transcript, the
    // learning store — so `mecha chat` started from a home directory could
    // `fs_read` all of it. Caught here rather than per-front-end, so it covers
    // every future interface too.
    mecha_core::work::ensure_outside_mecha_home(&workspace)?;
    if check.is_some() {
        // Check before any server can start in the directory.
        anyhow::ensure!(
            opts.workspace.as_ref() == Some(&workspace),
            mecha_core::wait::Failure::WorkspaceMoved
        );
        anyhow::ensure!(
            matches!(&check, Some(CheckSetup::Task(w)) if w.kind == mecha_core::wait::Kind::Reply)
                || (!code_off(opts, &cfg) && cfg.tools.registers(mecha_core::tool::code::NAME)),
            mecha_core::wait::Failure::CodeOff
        );
    }

    // --- tools ---
    let sandbox = Arc::new(mecha_core::sandbox::Sandbox::new(cfg.sandbox.clone()));
    // Both directions of the driven mark are refused at start (D1b). A
    // driven run whose sandbox can reach the network, or whose binds overlap
    // the home, stops here; a run *not* marked driven whose workspace a
    // driven marker covers stops too, expired marker or not, because every
    // surface the mark removes is gated on the mark alone.
    {
        let home = mecha_core::work::mecha_home()?;
        match driven.as_mut() {
            Some(forced) => {
                let why = mecha_core::driven::refusals(&cfg, &sandbox, &workspace, &home);
                if !why.is_empty() {
                    anyhow::bail!("refusing a driven run:\n  - {}", why.join("\n  - "));
                }
                (forced.project_configs, forced.project_configs_truncated) =
                    mecha_core::driven::project_configs(&cwd, &workspace);
                forced.marker =
                    mecha_core::driven::live_task(&home, &workspace, chrono::Utc::now())?;
            }
            None => mecha_core::driven::refuse_unmarked(&home, &workspace)?,
        }
    }
    let mut registry = Registry::new().with_builtins(&cfg.tools, Arc::clone(&sandbox));

    // A concrete handle onto the todo tool, for a UI that renders the list
    // live — `TodoTool::items()` exists for exactly that, but the registry
    // type-erases on insert. Shadow-insert a fresh instance (same type, so
    // the spec the model sees is byte-identical and the prompt-cache prefix
    // and eval surface are untouched) and keep the handle. Gated on the name:
    // config may have disabled the tool, and then there is nothing to watch.
    // Before subagents are built, so a child that allowlists `todo` shares
    // the same list.
    // `compact` exists only where compaction does, on `web_search`'s rule: a
    // tool that can only ever answer "not enabled here" is worse than no tool,
    // and it would cost a slot in every prompt to say so. Resolved here and
    // carried on `PreparedTools`, so `build` fits `ToolCtx` with this same
    // channel rather than deciding the question a second time.
    // `.ok()` and not `?`: this function deliberately stops short of building
    // a provider, and `mecha tools`, `mecha kg`, `mecha mail …` and `mecha
    // outbox send` all call it without ever reaching `build`. CLAUDE.md states
    // that `mecha tools` runs with no provider configured — it is the MCP
    // smoke test — and a release path running hours later in another process
    // must not start failing because `default_provider` names an entry defined
    // on a different machine. No window resolves to no threshold, hence no
    // tool, which is the same answer this run would have got anyway.
    let window = cfg
        .provider(opts.provider.as_deref())
        .ok()
        .and_then(|(_, p)| p.context_window);
    let compact_requested = cfg
        .agent
        .compact_at(window)
        .map(|_| Arc::new(std::sync::atomic::AtomicBool::new(false)));
    // `web_search`'s rule is the whole precedent, and it has two halves: the
    // tool exists only where its mechanism does, *and* an explicit allowlist
    // still excludes it. `CompactTool` is not in `builtin::all`, so
    // `[tools] enabled`/`disabled` never sees it and only this check can —
    // without which `mecha run --tool fs_read` and a trigger narrowed to
    // `mail__*` both get `compact` in the surface anyway, which makes "what
    // does this run actually do" unanswerable from the trigger file.
    let compact_allowed = opts.tools.is_empty() || opts.tools.iter().any(|t| t == "compact");
    let compact_disabled = cfg.tools.disabled.iter().any(|t| t == "compact")
        || (!cfg.tools.enabled.is_empty() && !cfg.tools.enabled.iter().any(|t| t == "compact"));
    let compact_requested =
        compact_requested.filter(|_| compact_allowed && !compact_disabled && !opts.no_compact_tool);
    if compact_requested.is_some() {
        registry.insert(Arc::new(mecha_core::tool::builtin::CompactTool));
    }

    let todo = registry.get("todo").is_some().then(|| {
        let handle =
            carried_todo.unwrap_or_else(|| Arc::new(mecha_core::tool::todo::TodoTool::new()));
        registry.insert(Arc::clone(&handle) as Arc<dyn mecha_core::tool::Tool>);
        handle
    });

    // The `skill` tool exists only when there is a skill to load, on the same
    // rule as `web_search`: a tool that can only ever answer "nothing here" is
    // worse than no tool, and it would cost a slot in every prompt to say so.
    // Registered before subagents are built, so a child that allowlists
    // `skill` gets the same set the parent has.
    // `skills` is already empty when a `--tool` allowlist excludes `skill` —
    // filtered where the prompt block is built, so the block and the tool
    // cannot disagree about whether skills exist.
    //
    // The handle is kept for the same reason `todo`'s is: a UI asking "what
    // does this agent know how to do" has to read the tool the run is actually
    // using. Which skills are *loaded* is conversation state living behind that
    // Mutex, and the carried set has already had `--skill` applied — neither is
    // recoverable from config and the store.
    let skill = (!skills.is_empty()).then(|| {
        // A rebuild's tool shares what each open conversation loaded with
        // the one before it; the enabled set is this build's own.
        let handle = Arc::new(match &carried_skill {
            Some(previous) => {
                mecha_core::tool::skill::SkillTool::carrying(skills.clone(), previous)
            }
            None => mecha_core::tool::skill::SkillTool::new(skills.clone()),
        });
        registry.insert(Arc::clone(&handle) as Arc<dyn mecha_core::tool::Tool>);
        handle
    });

    // Each optional feature registers only when its `[features]` switch is on
    // (FEATURES-DESIGN.md §4.2 item 6): the switch from the owner, the
    // settings from this session's config as before.
    //
    // **Said here only when the run named the tool** (`--tool`), the one
    // case where its absence would surprise. Every verb that builds a
    // registry passes through here, including the children `mecha serve`
    // and Slack spawn per request, so a line per build would repeat into the
    // journal forever; an unanswered switch is announced once per session or
    // service start instead (`Cli::announces_features`), and an explicit
    // `false` is the owner's answer (found on review of #445).
    use mecha_core::feature::{self, Feature};
    let feature_on = |f: Feature| feature::switched_on(&cfg, f);
    let asked_for = |tool: &str| opts.tools.iter().any(|t| t == tool);
    let switched_off = |f: Feature, tool: &str| {
        if asked_for(tool) {
            eprintln!(
                "mecha: {tool} not registered — `{}` is not switched on in [features] \
                 (`{}`)",
                f.switch_owner().id(),
                feature::enable_command(&cfg, f)
            )
        }
    };
    // Search is only registered when a backend is configured — an agent with a
    // `web_search` tool that always errors is worse than no tool at all.
    if !cfg.search.is_empty() && !feature_on(Feature::Search) {
        switched_off(Feature::Search, "web_search");
        switched_off(Feature::Search, "web_open");
    }
    if !cfg.search.is_empty() && feature_on(Feature::Search) {
        let (chain, errors) = build_search_chain(&cfg.search);
        for error in errors {
            eprintln!("mecha: search backend unavailable — {error}");
        }
        if !chain.is_empty() {
            let wants = |name: &str| opts.tools.is_empty() || opts.tools.iter().any(|t| t == name);
            if wants("web_search") {
                // `web_open` only ever opens what a search returned, so it is
                // registered with a search or not at all, and the two share
                // one ledger (`PROVENANCE-DESIGN.md` §4).
                let search = WebSearch::new(Arc::new(chain));
                if wants("web_open") {
                    let ledger = Arc::new(ResultLedger::new());
                    registry.insert(Arc::new(search.with_ledger(Arc::clone(&ledger))));
                    registry.insert(Arc::new(WebOpen::new(ledger)));
                } else {
                    registry.insert(Arc::new(search));
                }
            } else if wants("web_open") {
                // Named alone, it would open nothing: its handles come only
                // from a search. Say so rather than register neither in silence.
                eprintln!(
                    "mecha: `web_open` needs `web_search` beside it (it opens only search \
                     results); add `--tool web_search`"
                );
            }
        }
    }
    // Image generation, on the same rule as search: only with a server
    // configured. A configuration naming a server off this machine is refused
    // rather than registered, because the tool's no-egress declaration would
    // then be false — said loudly, since a tool missing from the list is
    // otherwise indistinguishable from one never configured.
    if cfg.image.is_some() && !feature_on(Feature::Image) {
        switched_off(Feature::Image, "image_generate");
        // The library's doors ride with `[image]` and the same switch.
        switched_off(Feature::Library, "image_library");
        switched_off(Feature::Library, "image_library_propose");
        switched_off(Feature::Library, "image_library_reference");
    }
    if let Some(image) = cfg.image.clone().filter(|_| feature_on(Feature::Image)) {
        let wants = opts.tools.is_empty() || opts.tools.iter().any(|t| t == "image_generate");
        if wants {
            match mecha_core::imagegen::ImageGenerate::new(image) {
                Ok(tool) => {
                    // The operator's `[system]` floor, not the defaults.
                    let tool = tool.with_floor(cfg.system.clone());
                    // Which model the image server holds, shared with every
                    // other process that draws (IMAGE-DESIGN.md §16.2).
                    let tool = match mecha_core::work::mecha_home() {
                        Ok(home) => {
                            let tool =
                                tool.with_model_record(home.join("image").join("held-model.json"));
                            // What the server says about segmenting, kept
                            // where `mecha doctor` reads it: a server that
                            // cannot counts no picture, and says nothing.
                            let tool = tool
                                .with_segment_record(mecha_core::imagegen::segment_record(&home));
                            // The chat's picture settings, under every surface
                            // that names itself — a chat, `mecha run`, a
                            // trigger, a persona's chat over it. Not under the
                            // callers that name none (eval, batch, a persona
                            // replay): an arm measures what it names (the
                            // owner, 2026-10-11).
                            // The owner's picture LoRAs ride the same layers,
                            // resolved against the registry in this home.
                            if opts.surface.is_some() {
                                tool.with_chat_settings(mecha_core::sampling::chat_path(&home))
                                    .with_loras(home.clone())
                            } else {
                                tool
                            }
                        }
                        Err(_) => tool,
                    };
                    // A new picture's seed is the CLI's and the evals' only:
                    // `mecha run`, and the one-shot callers that name no
                    // surface (eval, batch). Never a chat (IMAGE-DESIGN.md §5.1).
                    let tool = if matches!(
                        opts.surface,
                        None | Some(mecha_core::session::SessionKind::Run)
                    ) {
                        tool.with_seeds()
                    } else {
                        tool
                    };
                    registry.insert(Arc::new(tool));
                }
                Err(e) => eprintln!("mecha: image_generate not registered — {e:#}"),
            }
        }
        // The image library's doors ride with `[image]`: without a server
        // there is nothing to compile a cast into. The store is global only
        // (`~/.mecha/imagelib`), with no config key — a cloned repository must
        // not choose where characters come from.
        match mecha_core::imagelib::Library::default_dir() {
            Ok(dir) => {
                use mecha_core::tool::image_library::{
                    ImageLibrary, ImageLibraryPropose, ImageLibraryReference,
                };
                // `[tools]` narrows these like any builtin, as `image_view`'s
                // registration below does — the proposing door writes into
                // the mecha home with no approver, so its off switch must work
                // (found on review of #383).
                let asked = |name: &str| {
                    (opts.tools.is_empty() || opts.tools.iter().any(|t| t == name))
                        && cfg.tools.registers(name)
                };
                if asked("image_library") {
                    registry.insert(Arc::new(ImageLibrary::new(dir.clone())));
                }
                if asked("image_library_propose") {
                    registry.insert(Arc::new(ImageLibraryPropose::new(dir.clone())));
                }
                if asked("image_library_reference") {
                    registry.insert(Arc::new(ImageLibraryReference::new(dir)));
                }
            }
            Err(e) => eprintln!("mecha: image library tools not registered — {e:#}"),
        }
    }
    // Video generation, on image generation's rule: only with a server
    // configured and the switch on. `[video] url` off this machine fails the
    // load (`Config::validate`), so a tool built here declares no egress
    // truthfully. Its guide rides with it: without a video server there is
    // nothing to write a prompt for.
    if cfg.video.is_some() && !feature_on(Feature::Video) {
        switched_off(Feature::Video, mecha_core::videogen::tool::NAME);
        switched_off(Feature::Video, mecha_core::videogen::tool::GUIDE_NAME);
    }
    if let Some(video) = cfg.video.clone().filter(|_| feature_on(Feature::Video)) {
        let asked = |name: &str| {
            (opts.tools.is_empty() || opts.tools.iter().any(|t| t == name))
                && cfg.tools.registers(name)
        };
        if asked(mecha_core::videogen::tool::NAME) {
            match mecha_core::videogen::VideoGenerate::new(video.clone()) {
                Ok(tool) => {
                    // A LoRA entry left out is said at start, once: a clip
                    // the owner expects to carry it would otherwise just
                    // look worse.
                    for problem in tool.lora_problems() {
                        eprintln!("mecha: clip LoRAs: {problem}");
                    }
                    // The voice library is cloning's, part of `voice`:
                    // with `voice` off no voice is read, and H3 voices the
                    // lines itself, said in the result (review of #733).
                    let tool = tool.with_floor(cfg.system.clone()).with_voices_dir(
                        cfg.voice
                            .voices_dir
                            .clone()
                            .filter(|_| feature_on(Feature::Voice)),
                    );
                    // So are the image library and the persona store: with
                    // either feature off its tools are unregistered, and a
                    // clip reads no portrait, description or persona voice
                    // from it (review of #733, pass 4).
                    let tool = tool
                        .with_library_dir(
                            mecha_core::imagelib::Library::default_dir()
                                .ok()
                                .filter(|_| feature_on(Feature::Library)),
                        )
                        .with_personas_dir(
                            mecha_core::persona::Store::default_dir()
                                .ok()
                                .filter(|_| feature_on(Feature::Personas)),
                        );
                    // A chat's clips keep its last settings, under every
                    // surface that names itself; never under the callers that
                    // name none (eval, batch, a persona replay), where an arm
                    // measures what it names — `image_generate`'s rule.
                    let tool = if opts.surface.is_some() {
                        tool.with_chat_settings()
                    } else {
                        tool
                    };
                    registry.insert(Arc::new(tool));
                }
                Err(e) => eprintln!("mecha: video_generate not registered — {e:#}"),
            }
        }
        if asked(mecha_core::videogen::tool::GUIDE_NAME) {
            registry.insert(Arc::new(mecha_core::videogen::VideoPromptGuide::new(
                &video,
            )));
        }
    }
    // `persona_propose` rides with the Personas switch: it stages a candidate
    // persona for the owner to approve on the Personas page (§4.4, the
    // owner's rulings of 2026-10-01). Both stores are global only, as the
    // library's are — a cloned repository must not choose where a persona is
    // written. `[tools]` narrows it like any builtin: it writes into the
    // mecha home with no approver, so its off switch must work.
    if feature_on(Feature::Personas) {
        let asked = (opts.tools.is_empty() || asked_for("persona_propose"))
            && cfg.tools.registers("persona_propose");
        if asked {
            match (
                mecha_core::persona::Store::default_dir(),
                mecha_core::imagelib::Library::default_dir(),
            ) {
                (Ok(dir), Ok(library)) => {
                    registry.insert(Arc::new(
                        mecha_core::tool::persona_propose::PersonaPropose::new(dir, library),
                    ));
                }
                (Err(e), _) | (_, Err(e)) => {
                    eprintln!("mecha: persona_propose not registered — {e:#}")
                }
            }
        }
    } else {
        switched_off(Feature::Personas, "persona_propose");
    }
    // `system_read` (SYSTEM-STATE-DESIGN.md §5, R3): the machine's state for
    // the owner's questions, behind its own switch, and thrown off by
    // `--no-system-read`, which `mecha eval` forces — its readings are this
    // box's. Never on a persona's list: `persona::registry_as` admits only a
    // tool whose `Tool::for_persona` answers, and `SystemRead` keeps the
    // default `None` (review of #660).
    // Registered whether or not the series exists yet, so the tool list does
    // not move with the sampler's uptime; the tool says "no series" per call.
    if !feature_on(Feature::System) {
        switched_off(Feature::System, "system_read");
    } else if !opts.no_system_read
        && (opts.tools.is_empty() || asked_for("system_read"))
        && cfg.tools.registers("system_read")
    {
        match mecha_core::system::db_path() {
            Ok(db) => registry.insert(Arc::new(mecha_core::tool::system_read::SystemRead::new(
                db,
                Some(cfg.clone()),
            ))),
            Err(e) => eprintln!("mecha: system_read not registered — {e:#}"),
        }
    }
    // The dashboard tools (LIVE-DASHBOARD-DESIGN.md §5.3, the owner's ruling
    // R18): all three read-only, so a web chat drafts in its default mode.
    // Only where a source is registered — with none, no dashboard can read
    // anything. The store is global only (`~/.mecha/hud`), as the library's
    // is. `[tools]` narrows them like any builtin: `hud_propose` writes into
    // the mecha home with no approver, so its off switch must work.
    let hud_named = ["hud_sources", "hud_preview", "hud_propose"]
        .iter()
        .any(|t| asked_for(t));
    match mecha_core::hud::Store::open() {
        Err(e) if hud_named => {
            eprintln!("mecha: the dashboard tools are not registered — {e:#}")
        }
        Err(_) => {}
        Ok(store) => {
            let has_source = matches!(store.sources(), Ok(Ok(s)) if s.names().next().is_some());
            if has_source {
                use mecha_core::tool::hud::{HudPreview, HudPropose, HudSources};
                let asked = |name: &str| {
                    (opts.tools.is_empty() || asked_for(name)) && cfg.tools.registers(name)
                };
                if asked("hud_sources") {
                    registry.insert(Arc::new(HudSources::new(store.clone())));
                }
                if asked("hud_preview") {
                    // `look` (a screenshot) only for a model that can see
                    // one, on `image_view`'s rule; the renderer is the one a
                    // publish vendors, beside the web app's assets.
                    let sees = cfg
                        .provider(opts.provider.as_deref())
                        .ok()
                        .is_some_and(|(_, p)| p.vision_enabled());
                    let assets = cfg.web.assets.clone().or_else(|| {
                        mecha_core::work::mecha_home()
                            .ok()
                            .map(|h| h.join("web").join("dist"))
                    });
                    let tool = HudPreview::new(store.clone());
                    let tool = match assets.filter(|_| sees) {
                        Some(assets) => tool.with_look(mecha_core::tool::hud::Look {
                            renderer: assets.join(mecha_core::hud::publish::RENDERER_DIR),
                            timezone: cfg.agent.timezone().map(|t| t.name().to_string()),
                        }),
                        None => tool,
                    };
                    registry.insert(Arc::new(tool));
                }
                if asked("hud_propose") {
                    registry.insert(Arc::new(HudPropose::new(store)));
                }
            } else if hud_named {
                // Why, as the store says it: a file that does not load is not
                // an absent one (review of #659, pass 5).
                let why = match store.sources() {
                    Ok(Ok(_)) => "no source is registered in ~/.mecha/hud/sources.toml".to_string(),
                    Ok(Err(r)) => format!("~/.mecha/hud/sources.toml does not load: {r}"),
                    Err(e) => format!("~/.mecha/hud/sources.toml could not be read: {e:#}"),
                };
                eprintln!("mecha: the dashboard tools are not registered — {why}");
            }
        }
    }
    // `image_view` reaches no server, so it is not `[image]`'s: it is how any
    // model with eyes looks at a workspace picture — a result, or an
    // attachment it was not shown (found on review of #365). Only for such a
    // model: to a blind one every look is a decode whose pixels the loop
    // throws away, the TUI's drop path's call (`dropped_images`). A later
    // `/model` switch to a blind provider keeps the tool, and the loop tells
    // the model in words. `[tools]` narrows it like any builtin.
    let asked = opts.tools.iter().any(|t| t == "image_view");
    if (opts.tools.is_empty() || asked) && cfg.tools.registers("image_view") {
        let sees = cfg
            .provider(opts.provider.as_deref())
            .ok()
            .is_some_and(|(_, p)| p.vision_enabled());
        if sees {
            registry.insert(Arc::new(mecha_core::tool::image_view::ImageView));
        } else if asked {
            eprintln!(
                "mecha: image_view not registered — this provider cannot see images \
                 (`[providers.*] vision`)"
            );
        }
    }
    // PDFs, on `[image]`'s rule: only with `[documents]` configured, and a
    // configuration whose promises cannot be kept (a remote OCR server, a
    // docker confinement) is refused out loud rather than registered.
    // `[tools]` narrows it like any builtin. An incognito chat never offers
    // it: its cache writes outside the room (`incognito::ALLOWED_BUILTINS`).
    if cfg.documents.is_some() && !feature_on(Feature::Documents) {
        switched_off(Feature::Documents, "document_read");
    }
    if cfg.documents.is_some() && feature_on(Feature::Documents) {
        let name = "document_read";
        if (opts.tools.is_empty() || opts.tools.iter().any(|t| t == name))
            && cfg.tools.registers(name)
        {
            // One construction, shared with a persona's files (§10), so the
            // cache and confinement rules cannot drift between the two
            // (review of #459). Its warning names what refused it.
            if let Some(ex) = document_extractor(&cfg) {
                registry.insert(Arc::new(mecha_core::tool::document::DocumentRead::new(ex)));
            } else {
                eprintln!("mecha: document_read not registered — see the warning above");
            }
        }
    }
    let mut clients = Vec::new();
    // Named servers are dropped before connecting rather than after: a server
    // that is off should not have been spawned, since spawning it is what runs
    // third-party code.
    // A server that belongs to a feature connects only when that feature is
    // switched on — the bool gates the server, not just its tab, and dropping
    // it here means it is never spawned. A server that belongs to none
    // connects as it always has.
    let mut wanted: Vec<_> = cfg
        .mcp
        .iter()
        .filter(|c| !opts.no_mcp_servers.iter().any(|n| n == &c.name))
        .filter(|c| match feature::server_feature(c) {
            Some(f) => feature_on(f),
            None => true,
        })
        .cloned()
        .collect();
    if let Some(check) = &check {
        let needed = match check {
            CheckSetup::Task(wait) => wait
                .needed_servers()
                .map_err(|failure| anyhow::anyhow!(failure.reason()))?,
            CheckSetup::Schedule(program, Some(saved)) => saved.needed_servers(program),
            CheckSetup::Schedule(program, None) => {
                // First sample discovers ownership. Unprefixed tools cannot
                // be attributed until tools/list. Later samples are pinned.
                cfg.mcp
                    .iter()
                    .filter(|s| {
                        let prefix = format!("{}__", s.name);
                        let unprefixed = s.prefix_tools == Some(false);
                        !s.disabled
                            && !opts.no_mcp
                            && wanted.iter().any(|w| w.name == s.name)
                            && (unprefixed || program.contains(&prefix))
                            && (opts.tools.is_empty()
                                || opts.tools.iter().any(|n| {
                                    !matches!(n.as_str(), "code" | "fs_read" | "fs_list")
                                        && program.contains(n)
                                        && (unprefixed || n.starts_with(&prefix))
                                }))
                    })
                    .map(|s| s.name.as_str())
                    .collect()
            }
        };
        wanted.retain(|s| !opts.no_mcp && !s.disabled && needed.contains(s.name.as_str()));
        // A missing or ambiguous owner cannot silently turn a provider
        // failure into a different value (even if Python catches NameError).
        anyhow::ensure!(
            needed
                .iter()
                .all(|n| wanted.iter().filter(|s| s.name == *n).count() == 1),
            "Required check server unavailable"
        );
    }
    if !opts.no_mcp && !wanted.is_empty() {
        let (tools, connected, errors) = mcp::connect_all(&wanted, &sandbox, &workspace).await;
        anyhow::ensure!(
            check.is_none() || errors.is_empty(),
            "Required check server did not start"
        );
        for error in errors {
            // A dead server is worth saying out loud, but it shouldn't stop the
            // run — the other tools still work.
            eprintln!("mecha: MCP server unavailable — {error}");
        }
        for tool in tools {
            // `--tool` filters MCP tools too, so a run can be narrowed to
            // exactly one remote capability.
            if opts.tools.is_empty() || opts.tools.iter().any(|t| t == tool.name()) {
                // A prefixed MCP tool always contains `__` (the prefix is the
                // marker) and shadowing through it keeps its existing
                // semantics. An UNPREFIXED tool arrived on a promise of
                // distinct names — `prefix_tools = false` — and a collision
                // is that promise broken: fail the start rather than let one
                // tool silently replace another, which is the
                // silently-degrading-sandbox shape wearing a tool name.
                if !tool.name().contains("__") && registry.get(tool.name()).is_some() {
                    anyhow::bail!(
                        "MCP tool `{}` collides with an already-registered tool; its \
                         server sets `prefix_tools = false`, which promises distinct \
                         names. Restore the prefix or rename the tool.",
                        tool.name()
                    );
                }
                registry.insert(tool);
            }
        }
        clients = connected;
    }

    // The messaging route. Opened here like the outbox — an unwritable store
    // fails at startup, not on the one send that mattered. Built whenever
    // `[messages]` is enabled, delivery or not: the route is also what stamps
    // outgoing taint, and a surface that can send must never send unstamped.
    let mailbox = if !opts.no_messages && cfg.messages.on() {
        let store = mecha_core::mailbox::MailboxStore::from_config(&cfg.messages)?;
        // The inbound decision: config's word wins; otherwise a *scheduled*
        // run (the trigger runner is the only caller that sets
        // `global_config_only`) accepts — nobody is coming to release a hold,
        // and its own defaults (read-only mode, outbox staging, the interlock
        // plus merged sender taint) govern what a message can provoke — while
        // everything a person drives (chat, tui, and a one-shot `run`,
        // whether or not its stdin is a pipe) holds and reports the backlog.
        // Keyed on `global_config_only`, deliberately not on `interactive`:
        // the latter is the approval-mode signal, and a piped `run --json` is
        // unattended for approvals but must still *hold* mail rather than fold
        // a stray message into a scripted task.
        use mecha_core::mailbox::InboundPolicy;
        let inbound = cfg.messages.inbound.unwrap_or(if opts.global_config_only {
            InboundPolicy::Accept
        } else {
            InboundPolicy::Hold
        });
        // `refuse` is reserved and behaves as `hold` today; say so rather than
        // letting a config author believe sends are being turned away.
        if inbound == InboundPolicy::Refuse {
            eprintln!(
                "mecha: [messages] inbound = \"refuse\" is not yet implemented and \
                 behaves as \"hold\" — messages accumulate pending until the cap"
            );
        }
        let deliver = inbound == InboundPolicy::Accept;
        let route = Arc::new(mecha_core::mailbox::MailboxRoute::new(store, deliver));
        // `--tool` filters this like it filters MCP tools: an active
        // allowlist that does not name it has said no.
        if opts.tools.is_empty() || opts.tools.iter().any(|t| t == "message_send") {
            registry.insert(Arc::new(mecha_core::mailbox::MessageSendTool::new(
                Arc::clone(&route),
            )));
        }
        Some(route)
    } else {
        None
    };

    // `request_access` exists only where a person can answer it, on
    // `compact`'s rule: every call goes to `Approver::escalate_access`, which
    // a headless approver answers `Blocked`, so on a trigger or a piped `run`
    // it could only ever fail — and would cost a slot in every prompt to say
    // so. The web and Slack approvers put the call on the owner's card in
    // every mode (the tool is `read_only`, so a read-only chat asks too; a
    // voice turn's approver does as well), and those surfaces switch modes
    // per session at runtime, so they register it whatever the startup mode
    // and leave the answer to the approver. A terminal does only
    // when a person is at it **and the mode is `ask`**: under `-y` or
    // `permission_mode = "allow"` its approver is a `ModeApprover`, whose
    // `escalate_access` is `Blocked` (review of #711). A TUI started that
    // way and switched to `/mode ask` later goes without the tool until
    // restarted — the tool list is the front of the cached prefix and does
    // not toggle.
    // Filtered like `compact` too: an allowlist that does not name it has
    // said no.
    if offers_request_access(opts, &cfg, interactive) {
        registry.insert(Arc::new(mecha_core::tool::request_access::RequestAccess));
    }

    // A driven run's approver answers its own calls `allow` and refuses
    // every question for a person: the only one there is the driver.
    let approver: Arc<dyn Approver> = if driven.is_some() {
        Arc::new(mecha_core::driven::DrivenApprover)
    } else if interactive && cfg.tools.permission_mode == PermissionMode::Ask {
        Arc::new(TerminalApprover::default())
    } else if works_unasked(opts, interactive, cfg.tools.permission_mode) {
        Arc::new(work_folder_approver(&cfg))
    } else {
        Arc::new(ModeApprover {
            mode: cfg.tools.permission_mode,
        })
    };
    let (approver, denials) = scripted_refusals(approver)?;

    if let Some(profile) = opts.tool_profile {
        profile.narrow(&mut registry, &cfg.outbox.tools);
    }

    // An MCP server may legitimately shadow `todo` (registered after the
    // built-ins, deliberately). The handle would then be live but frozen —
    // watching a list nothing writes to — so drop it unless the registered
    // tool is still ours.
    let todo = todo.filter(|handle| still_ours(&registry, "todo", handle));
    // And `skill` the same way: a server shadowing it would leave the modal
    // listing procedures nothing can load.
    let skill = skill.filter(|handle| still_ours(&registry, "skill", handle));

    // Prove the sandbox works before the agent can call anything, and refuse
    // to start if it doesn't. Falling back to unconfined execution would be
    // worse than never having configured one: `shell` declares narrower
    // capabilities when confined, and the loop's interlock trusts that claim.
    if sandbox.is_enabled() && registry.get("shell").is_some() {
        sandbox
            .preflight(&workspace)
            .await
            .context("sandbox preflight failed — refusing to run `shell` unconfined")?;
    }

    // `cfg` is final here: `-y` and `--read-only` were folded into
    // `cfg.tools.permission_mode` above.
    let posture = opts.run_posture.unwrap_or_else(|| {
        let person = front_end_interactive(interactive, startup_shell_reading());
        posture_for(opts.surface, person, cfg.tools.permission_mode)
    });
    Ok(PreparedTools {
        registry,
        denials,
        sandbox,
        workspace,
        config: cfg,
        goal_charter,
        approver,
        todo,
        skill,
        mailbox,
        compact_requested,
        posture,
        _mcp: clients,
        driven,
    })
}

/// Is the tool registered under `name` still the one this handle points at?
///
/// An MCP server may legitimately shadow a built-in — servers are registered
/// after them, deliberately — and a shadowed handle stays live while watching
/// state nothing writes to any more, which is worse than having no handle at
/// all: a UI would show a frozen list with no sign it had been replaced.
///
/// Data pointers, not `Arc::ptr_eq`: comparing a concrete `Arc` with a
/// trait-object `Arc` through `ptr_eq` compares vtables too, which is the
/// documented footgun.
fn still_ours<T: mecha_core::tool::Tool + 'static>(
    registry: &Registry,
    name: &str,
    handle: &Arc<T>,
) -> bool {
    registry.get(name).is_some_and(|registered| {
        std::ptr::eq(
            Arc::as_ptr(registered) as *const (),
            Arc::as_ptr(handle) as *const (),
        )
    })
}

/// Build the search chain in configured order, skipping backends that cannot
/// be constructed (usually a missing key) rather than failing the whole run.
fn build_search_chain(configs: &[SearchBackendConfig]) -> (SearchChain, Vec<String>) {
    let mut backends: Vec<mecha_core::search::ChainEntry> = Vec::new();
    let mut errors = Vec::new();

    for cfg in configs.iter().filter(|c| !c.disabled) {
        let built: Result<Box<dyn SearchBackend>> = match cfg.kind.as_str() {
            "exa" => cfg
                .resolve_api_key()
                .context("no API key (set api_key_env, e.g. EXA_API_KEY)")
                .and_then(|k| {
                    Ok(Box::new(Exa::new(k, cfg.base_url.clone())?) as Box<dyn SearchBackend>)
                }),
            "tavily" => cfg
                .resolve_api_key()
                .context("no API key (set api_key_env, e.g. TAVILY_API_KEY)")
                .and_then(|k| {
                    Ok(Box::new(Tavily::new(k, cfg.base_url.clone())?) as Box<dyn SearchBackend>)
                }),
            "searxng" => cfg
                .base_url
                .clone()
                .context("searxng needs `base_url` pointing at your instance")
                .and_then(|u| Ok(Box::new(Searxng::new(u)?) as Box<dyn SearchBackend>)),
            other => Err(anyhow::anyhow!(
                "unknown search backend {other:?} (expected: exa, tavily, searxng)"
            )),
        };

        match built {
            Ok(backend) => backends.push(mecha_core::search::ChainEntry {
                backend,
                prefer_deep: cfg.prefer_deep,
            }),
            Err(e) => errors.push(format!("{}: {e}", cfg.kind)),
        }
    }

    (SearchChain::with_entries(backends), errors)
}

/// Why a subagent profile naming `code` does not start (`CODE-MODE-DESIGN.md`
/// §8): the feature, by name, when code mode is off or not in this build —
/// never the typo message, since `code` is no tool of the pool a child is
/// built from — and otherwise that this run serves no code mode, so there
/// is no interpreter to build the child's own `code` over (`build` skips
/// such a subagent before asking, as it skips one `--tool` excludes).
fn subagent_code_refusal(name: &str, cfg: &Config) -> String {
    use mecha_core::feature::{self, Feature};
    if let Some(why) = feature::unbuilt(Feature::Code) {
        return format!(
            "subagent `{name}` asks for `code`, and code mode is not in this build: {why} — {}",
            feature::BUILD_WITH_MONTY
        );
    }
    if !feature::switched_on(cfg, Feature::Code) {
        return format!(
            "subagent `{name}` asks for `code`, and code mode is off: `[features] code` is not \
             switched on — `{}`",
            feature::enable_command(cfg, Feature::Code)
        );
    }
    format!(
        "subagent `{name}` asks for `code`, and this run serves no code mode (`--no-code-tool`, \
         a `--tool` list without it, or `[tools]`), so there is no interpreter to build its \
         `code` over"
    )
}

/// Probe only when this run gets `browse`. As with code mode, a missing
/// dependency or a broken jail must fail startup.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn browse_launcher(
    cfg: &Config,
    opts: &GlobalOpts,
) -> Result<Option<mecha_core::browser::chrome::Launcher>> {
    use mecha_core::browser::chrome::Launcher;
    use mecha_core::feature::{self, Feature};
    use mecha_core::tool::browse::BROWSE;
    let named = opts.tools.iter().any(|t| t == BROWSE);
    if !feature::switched_on(cfg, Feature::Browser) {
        if named {
            eprintln!(
                "mecha: {BROWSE} not registered — `browser` is not switched on in [features] (`{}`)",
                feature::enable_command(cfg, Feature::Browser)
            );
        }
        return Ok(None);
    }
    if named && !cfg.tools.registers(BROWSE) {
        eprintln!("mecha: {BROWSE} not registered — it is turned off in [tools]");
    }
    if opts.no_browse || !(opts.tools.is_empty() || named) || !cfg.tools.registers(BROWSE) {
        return Ok(None);
    }
    // Two reasons let the start go on, without `browse`, and say so: an
    // image not built yet (an upgrade changed it; the owner's ruling of
    // 2026-12-16, BRM4) and a `container` of another version than the pin
    // (2026-12-18, BRM8). A wall that cannot be built still refuses the
    // start.
    #[cfg(target_os = "macos")]
    if let Err(why) = mecha_core::browser::vm::Vm::find_why() {
        use mecha_core::browser::vm::Unready;
        let scheduled = opts.surface == Some(mecha_core::session::SessionKind::Trigger);
        if let Some(warning) = browse_skipped(&why, scheduled)? {
            eprintln!("mecha: warning: {warning}");
        }
        match why {
            // No `browse`, so no call's sweep follows: a VM a killed
            // client of the build before left is reaped here or not until
            // the image is built. The reaper's query is start condition 3
            // and refuses this start as it does any other (BRM4 excuses
            // the image alone); a delete that fails is logged and refuses
            // nothing.
            Unready::Image(_) => {
                mecha_core::browser::vm::Vm::sweep_without_the_image()
                    .map_err(anyhow::Error::msg)
                    .context(
                        "`[features] browser` is on and the browser's VMs cannot be listed \
                         (use `--no-browse` or `mecha features disable browser` to run without it)",
                    )?;
                return Ok(None);
            }
            // Nothing is swept: a `container` that is not the pin is run
            // no further than its `--version`.
            Unready::Version(_) => return Ok(None),
            Unready::Wall(_) => {}
        }
    }
    Launcher::find()
        .and_then(|launcher| {
            launcher.preflight()?;
            Ok(Some(launcher))
        })
        .map_err(anyhow::Error::msg)
        .context(
            "`[features] browser` is on and the browser cannot start \
             (use `--no-browse` or `mecha features disable browser` to run without it)",
        )
}

/// What a start does with a browser that cannot start: the warning to
/// say when it goes on without `browse` (BRM4, BRM8), `None` when the
/// reason is the wall's and the start is refused further on, or, for a
/// scheduled run, the refusal itself (BRM9). A scheduled run has nobody to
/// read the warning and would conclude done having never browsed; it
/// reaches here only if its trigger was given `browse` (an empty `tools`
/// list gives every tool), so it is refused, and the refusal is its record.
#[cfg(target_os = "macos")]
fn browse_skipped(
    why: &mecha_core::browser::vm::Unready,
    scheduled: bool,
) -> Result<Option<String>> {
    use mecha_core::tool::browse::BROWSE;
    let Some(reason) = why.skips_browse() else {
        return Ok(None);
    };
    if scheduled {
        anyhow::bail!(
            "this scheduled run was given `{BROWSE}` and the browser cannot start: {reason}. \
             It is refused rather than run without the page; a trigger whose `tools` list \
             does not name `{BROWSE}` runs without it"
        );
    }
    Ok(Some(format!("{BROWSE} is off for this start: {reason}")))
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn register_driver(
    registry: &mut Registry,
    driver: Arc<dyn mecha_core::tool::Tool>,
    cfg: &Config,
    opts: &GlobalOpts,
) {
    let kept = opts
        .tool_profile
        .is_none_or(|p| p.keeps(driver.as_ref(), &cfg.outbox.tools));
    if kept {
        registry.insert(driver);
    } else if !opts.tools_from_trigger {
        eprintln!(
            "mecha: {} not registered — `--tool-profile` excludes it",
            driver.name()
        );
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
async fn sites_to_read(_: &Config, _: &GlobalOpts) -> Result<Option<Vec<String>>> {
    Ok(None)
}

/// The owner's sites, where this run gets `browse_site`: the browser is
/// switched on and the vault has a site set up. **A vault that does not
/// answer costs the run the tool and says so**, where a browser that cannot
/// start refuses the start: nothing here is a wall, and the vault stops for
/// its own updates.
#[cfg(any(target_os = "linux", target_os = "macos"))]
async fn sites_to_read(cfg: &Config, opts: &GlobalOpts) -> Result<Option<Vec<String>>> {
    use mecha_core::feature::{switched_on, Feature};
    use mecha_core::tool::browse_site::{Opener, BROWSE_SITE};
    let named = opts.tools.iter().any(|t| t == BROWSE_SITE);
    if !switched_on(cfg, Feature::Browser)
        || opts.no_browse
        || !(opts.tools.is_empty() || named)
        || !cfg.tools.registers(BROWSE_SITE)
    {
        return Ok(None);
    }
    let why = match Opener::sites(cfg).await {
        Ok(sites) if !sites.is_empty() => return Ok(Some(sites)),
        // Nothing to say where nobody asked for it.
        Ok(_) if !named => return Ok(None),
        Ok(_) => "no site is set up in the vault".to_string(),
        Err(why) => why,
    };
    // A run nobody watches would answer without having read the site (BRM9).
    if named && opts.surface == Some(mecha_core::session::SessionKind::Trigger) {
        anyhow::bail!(
            "this scheduled run was given `{BROWSE_SITE}` and no site can be opened: {why}. It is \
             refused rather than run without it"
        );
    }
    eprintln!("mecha: warning: {BROWSE_SITE} is off for this start: {why}");
    Ok(None)
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[allow(clippy::too_many_arguments)]
fn browse_site_tool(
    cfg: &Config,
    provider_cfg: &mecha_core::config::ProviderConfig,
    model: Option<String>,
    sites: Vec<String>,
    ctx: &ToolCtx,
    hooks: &Option<Arc<mecha_core::hooks::HookSet>>,
    policy: &Arc<mecha_core::policy::ExecPolicy>,
    outbox: &Option<Arc<mecha_core::outbox::OutboxRoute>>,
) -> Result<mecha_core::tool::browse_site::BrowseSite> {
    use mecha_core::tool::browse_site::{driver_profile, BrowseSite, BuildDriver, Opener};
    let opener = Opener {
        config: Arc::new(cfg.clone()),
        provider: provider_cfg.clone(),
        model,
    };
    let (cfg, provider_cfg, ctx) = (cfg.clone(), provider_cfg.clone(), ctx.clone());
    let (hooks, policy, outbox) = (hooks.clone(), Arc::clone(policy), outbox.clone());
    let build: BuildDriver = Arc::new(move |browser| {
        // The driver's whole registry, and the interlock's exemption holds
        // only while it is.
        let mut pool = Registry::new();
        pool.insert(browser);
        build_subagent(
            &driver_profile(),
            &pool,
            &cfg,
            &provider_cfg,
            &ctx,
            hooks.as_ref(),
            &policy,
            outbox.as_ref(),
            None,
        )
    });
    BrowseSite::new(build, opener, sites)
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn browse_tool(
    cfg: &Config,
    // The run's own provider: a driver answers on the model its parent does.
    provider_cfg: &mecha_core::config::ProviderConfig,
    launcher: mecha_core::browser::chrome::Launcher,
    ctx: &ToolCtx,
    hooks: &Option<Arc<mecha_core::hooks::HookSet>>,
    policy: &Arc<mecha_core::policy::ExecPolicy>,
    outbox: &Option<Arc<mecha_core::outbox::OutboxRoute>>,
) -> Result<mecha_core::tool::browse::Browse> {
    use mecha_core::tool::browse::{driver_profile, Browse, BrowserTool};
    let (cfg, provider_cfg, ctx) = (cfg.clone(), provider_cfg.clone(), ctx.clone());
    let (hooks, policy, outbox) = (hooks.clone(), Arc::clone(policy), outbox.clone());
    let build: mecha_core::tool::browse::BuildDriver = Arc::new(move || {
        // A pool of one, made for this call: the driver's whole registry.
        let mut pool = Registry::new();
        pool.insert(Arc::new(BrowserTool::new(launcher.clone())));
        build_subagent(
            &driver_profile(),
            &pool,
            &cfg,
            &provider_cfg,
            &ctx,
            hooks.as_ref(),
            &policy,
            outbox.as_ref(),
            // No `code` in a driver: its reach would be the browser's.
            None,
        )
    });
    Browse::new(build)
}

/// Build one subagent: a child [`Agent`] with a restricted registry, wrapped as
/// a tool the parent can call.
///
/// **A profile naming `code` gets a `code` of its own** (`CODE-MODE-DESIGN.md`
/// §6), built over the child's registry, after every other tool and the
/// outbox route are in, by the child agent itself (`Agent::enable_code`) —
/// never the parent's `Arc` cloned in, which would carry the parent's
/// admitted set and its declaration. So a profile granting `code` but not
/// `mail_search` reaches no `mail_search` from a program, though its effect
/// class would admit it. `interpreter` is the run's (`code_interpreter`);
/// without one the profile is refused, naming why.
#[allow(clippy::too_many_arguments)]
fn build_subagent(
    profile: &SubagentProfile,
    pool: &Registry,
    cfg: &Config,
    provider_cfg: &mecha_core::config::ProviderConfig,
    ctx: &ToolCtx,
    hooks: Option<&Arc<mecha_core::hooks::HookSet>>,
    policy: &Arc<mecha_core::policy::ExecPolicy>,
    outbox: Option<&Arc<mecha_core::outbox::OutboxRoute>>,
    interpreter: Option<&Arc<dyn mecha_core::interpreter::Interpreter>>,
) -> Result<Subagent> {
    let mut child_registry = Registry::new();
    let mut child_code = None;
    for wanted in &profile.tools {
        // A subagent cannot safely send inter-agent mail: its message_send
        // would stamp the taint of its *own* fresh conversation (or, unwatched,
        // a frozen snapshot of the parent's) rather than what actually entered
        // the context that asked for the send — either way a laundering path
        // around the taint forwarding the whole feature rests on. So it is not
        // offered to children at all, and a profile that asks for it is a hard
        // error rather than a silent strip. The parent sends, based on the
        // prose the subagent returns.
        if wanted == "message_send" {
            anyhow::bail!(
                "subagent `{}` asks for `message_send`, which is not available to \
                 subagents: a child cannot stamp inter-agent messages with the \
                 taint of the context that requested them. Have the parent send \
                 based on the child's returned answer.",
                profile.name
            );
        }
        // Built last, below, over the child's own registry: never taken from
        // the pool, where it is not yet and where it would be the parent's.
        if wanted == mecha_core::tool::code::NAME {
            match interpreter {
                Some(i) => {
                    child_code = Some(Arc::clone(i));
                    continue;
                }
                None => anyhow::bail!("{}", subagent_code_refusal(&profile.name, cfg)),
            }
        }
        match pool.get(wanted) {
            // The closure guard again, at the clone: `build` wraps the pool's
            // handle before this loop runs, but that protection is an
            // *ordering* — reviewed as the one load-bearing line position in
            // the arrangement — and a reorder would silently hand every
            // child the unwrapped tool. Wrapping here too makes the property
            // structural rather than positional; a double wrap is harmless
            // (the outer guard refuses first, and everything else delegates
            // straight through), and the ordering test in this file's tests
            // drives exactly this seam with a raw pool.
            Some(tool) if wanted == "kg_task_update" || wanted.ends_with("__kg_task_update") => {
                child_registry.insert(crate::closure_guard::ClosedStatusGuard::wrap(Arc::clone(
                    tool,
                )))
            }
            // And the create tool's wrap, for the same reason: a child's
            // call must not put its own words on the task log.
            Some(tool) if wanted == "kg_task_create" || wanted.ends_with("__kg_task_create") => {
                child_registry.insert(crate::closure_guard::ClosedStatusGuard::wrap_create(
                    Arc::clone(tool),
                ))
            }
            Some(tool) => child_registry.insert(Arc::clone(tool)),
            // A typo here silently produces a child that cannot do its job, so
            // say so rather than starting a crippled agent.
            None => anyhow::bail!(
                "subagent `{}` asks for tool `{wanted}`, which is not available. \
                 Available: {}",
                profile.name,
                pool.iter().map(|t| t.name()).collect::<Vec<_>>().join(", ")
            ),
        }
    }

    // A child cannot prompt anyone, so `ask` degrades to read-only rather than
    // to a blanket denial that would make the child useless.
    let mode = match cfg.tools.permission_mode {
        PermissionMode::Ask => PermissionMode::ReadOnly,
        other => other,
    };

    let mut child_cfg = cfg.agent.clone();
    child_cfg.max_turns = profile.max_turns;
    child_cfg.system_prompt = profile.system_prompt.clone();
    child_cfg.system_prompt_file = None;

    // The refusals reach a delegated call too: a subagent built with a
    // fresh mode approver ran unrefused what the parent could not (found
    // on review).
    let (child_approver, _) = scripted_refusals(Arc::new(ModeApprover { mode }))?;
    let mut child = Agent::new(
        mecha_core::provider::build(provider_cfg)?,
        child_registry,
        child_approver,
        ToolCtx {
            workspace: ctx.workspace.clone(),
            // The parent's standing grants. A dispatched child runs on its
            // caller's context, live grants and all (`Subagent::call`); this
            // is the context it would run on alone.
            grants: ctx.grants.standing_only(),
            shell_timeout: ctx.shell_timeout,
            security: ctx.security.clone(),
            output_budget_bytes: ctx.output_budget_bytes,
            // A subagent is its own isolation domain; the default derives a
            // fresh spill directory rather than sharing the parent's.
            ..ToolCtx::default()
        },
        child_cfg,
        // Profile model wins; otherwise the child uses its provider's default.
        profile.model.clone().or_else(|| provider_cfg.model.clone()),
    )?
    // **The child's own window, or its compaction threshold is not merely
    // different — it does not exist.** `AgentConfig::compact_at` *derives* the
    // threshold from the window when `compact_at_tokens` is unset, which is
    // the default, so a child built without one has `compact_limit() == None`
    // and never compacts at any length.
    //
    // That was survivable while nothing said otherwise, and stopped being so
    // when the model got a button for it: a profile listing `compact` gets the
    // tool (it is in the pool before children are built) and gets the channel
    // (`subagent.rs` clones the parent's `ToolCtx` wholesale), so the child was
    // told *"the transcript will be summarised before your next turn"* by a
    // loop that would never read the flag. The two halves are inherited by
    // different mechanisms — the channel rides on the context, the threshold
    // on the agent — and only one of them made the trip.
    .with_context_window(provider_cfg.context_window)
    // A child is built while the parent's registry is still being assembled,
    // so there is no parent yet to borrow a clock from — this is an
    // equivalently configured one, which reads the same because `run_clock`
    // is a pure function of the fixture file and the host clock. It matters
    // for an experiment rather than for a normal run: `[fixtures] clock` has
    // to reach the child, or a delegated turn dates itself from the host
    // while its parent dates itself from the manifest.
    .with_clock(run_clock()?);
    // The parent's hooks apply to the child too, or delegating would be the
    // way around a pre_tool policy.
    if let Some(hooks) = hooks {
        child.set_hooks(Arc::clone(hooks));
    }
    // And the approval rules, which only ever narrow.
    child.set_policy(Arc::clone(policy));
    // Same rule for the outbox: a child's send stages like the parent's, or
    // delegating becomes the way to send unstaged.
    if let Some(outbox) = outbox {
        child.set_outbox(Arc::clone(outbox));
    }
    // The child's own `code`, last: over its registry as it now stands, with
    // its outbox route, so a routed read stays out of its programs. Built
    // before `Subagent::new`, which derives what the parent sees from the
    // child's registry, `code` included.
    if let Some(interpreter) = child_code {
        child.enable_code(interpreter);
    }

    Subagent::new(profile.clone(), Arc::new(child))
}

/// The provider a persona agent speaks through: the one `bound` resolved, so
/// a persona chat follows the router's loaded model exactly as the
/// assistant's chats do. No fallbacks — a persona answering on a different
/// model than the one named is the silent swap §12.6 exists to prevent.
///
/// **The conversation goes without the provider's `seed`; a judge keeps
/// it** ([`PersonaUse`]). A pinned seed is how a measured run repeats
/// exactly. In a conversation it restarts the sampler's draws at the same
/// state every turn, and a turn that adds little ("mm") comes back as an
/// earlier reply word for word — 7 of 7 in the 2026-10-02 replay; the
/// server picks a fresh seed per request when none is sent. The crisis
/// judge is the measuring case: the same words should get the same verdict,
/// and a reported miss should be reproducible from the text.
pub fn persona_provider(
    bound: &crate::follow::Bound,
    for_use: PersonaUse,
) -> Result<Box<dyn mecha_core::provider::Provider>> {
    let (_, provider_cfg) = bound.config.provider(Some(&bound.provider_name))?;
    build_for(provider_cfg, for_use)
}

/// The seed a persona's conversation is sent: `None` whatever the provider
/// pins ([`persona_provider`]). What a persona chat's `RunConfig` records,
/// so a replay reads the sampler the turn ran under, not the config's: a
/// chat recorded `seed: 42` while its turns went unseeded, and a replay at
/// seed 42 was taken for the live sample (2026-10-09).
pub fn persona_converse_seed(bound: &crate::follow::Bound) -> Option<u64> {
    let (_, cfg) = bound.config.provider(Some(&bound.provider_name)).ok()?;
    persona_provider_config(cfg, PersonaUse::Converse).seed
}

/// [`persona_provider`] with the seed a replay sample names: the one
/// deliberate difference from a served turn, which goes unseeded. N samples
/// at one pinned seed would be one sample N times.
pub fn persona_provider_seeded(
    bound: &crate::follow::Bound,
    for_use: PersonaUse,
    seed: u64,
) -> Result<Box<dyn mecha_core::provider::Provider>> {
    let (_, provider_cfg) = bound.config.provider(Some(&bound.provider_name))?;
    mecha_core::provider::build(provider_cfg)?;
    mecha_core::provider::build(&mecha_core::config::ProviderConfig {
        seed: Some(seed),
        ..persona_provider_config(provider_cfg, for_use)
    })
}

/// Build `cfg` for `for_use`, after building it **as configured** — one
/// verdict on the config for every use. A provider can refuse the config
/// itself (Anthropic refuses any `seed`), and stripping the seed for the
/// conversation alone would open a chat whose crisis judge then cannot be
/// built: the chat running with its safety check degraded, where before
/// both refused together.
fn build_for(
    cfg: &mecha_core::config::ProviderConfig,
    for_use: PersonaUse,
) -> Result<Box<dyn mecha_core::provider::Provider>> {
    // The verdict on the config as written, for every use; what each use
    // then gets is `persona_provider_config`'s alone to say.
    mecha_core::provider::build(cfg)?;
    mecha_core::provider::build(&persona_provider_config(cfg, for_use))
}

/// What a persona chat asks a provider for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PersonaUse {
    /// The persona's own turns.
    Converse,
    /// A one-shot that classifies the owner's words (`persona::judge`).
    Judge,
}

/// `cfg` as `for_use` gets it: unseeded to converse, untouched to judge.
fn persona_provider_config(
    cfg: &mecha_core::config::ProviderConfig,
    for_use: PersonaUse,
) -> mecha_core::config::ProviderConfig {
    match for_use {
        PersonaUse::Converse => mecha_core::config::ProviderConfig {
            seed: None,
            ..cfg.clone()
        },
        PersonaUse::Judge => cfg.clone(),
    }
}

/// A persona chat's agent (`docs/PERSONA-DESIGN.md` §3.4): one per persona
/// version and binding, beside the assistant's rather than derived from it.
///
/// What it takes from `bound` is the run's mechanics — the provider, the
/// model, the window, the tool context's limits. What it never takes is
/// anything of the owner's: its registry is `persona::agent::registry_as`
/// over the assistant's pool (declared tools only, none that can aim), its
/// system prompt replaces the assistant's (no charter, skills or learned
/// rules), its config switches off every lever that reads an owner store,
/// and it gets no hooks, approval policy, outbox or mailbox. Its approver is
/// read-only: every persona tool today is read-only and never reaches it,
/// and one that stopped being so is refused rather than approved.
/// The document extractor `[documents]` configures, when documents are
/// switched on — what `document_read` reads with, and what a persona's
/// files are read with (§10). `None` when off or unconfigured: a persona's
/// text files are still read, its PDFs are not.
pub fn document_extractor(cfg: &Config) -> Option<mecha_core::document::Extractor> {
    let docs = cfg.documents.clone().filter(|_| {
        mecha_core::feature::switched_on(cfg, mecha_core::feature::Feature::Documents)
    })?;
    let cache = if docs.cache {
        mecha_core::document::Cache::default_dir()
            .ok()
            .map(mecha_core::document::Cache::new)
    } else {
        None
    };
    mecha_core::document::Extractor::new(docs, cache)
        .map_err(|e| eprintln!("mecha: the document extractor was not built — {e:#}"))
        .ok()
}

/// How many consecutive turns a persona's run may get one identical failure
/// to one identical call before it ends (`Agent::with_refused_repeats`):
/// the guard's floor, which leaves room for one retry.
const PERSONA_REFUSED_REPEATS: u32 = 3;

/// The embeddings client `file_search` and the persona file index use:
/// `[documents] embed_url` (default `:8081`), where a `[documents]` table
/// is configured. Without one, or with a URL refused, search works by words
/// alone — said in every result, never an error, and not printed here: this
/// is asked on every upload and first turn, and a refused URL is already
/// refused by `DocumentsConfig::validate` where `[documents]` is checked.
pub fn file_embedder(cfg: &Config) -> Option<mecha_core::embed::Embedder> {
    // The switch, as every other connection asks it (`feature::switched_on`):
    // documents switched off reach no server (review of #467).
    let docs = cfg.documents.as_ref().filter(|_| {
        mecha_core::feature::switched_on(cfg, mecha_core::feature::Feature::Documents)
    })?;
    mecha_core::embed::Embedder::new(&docs.embed_url).ok()
}

pub fn persona_agent(
    bound: &crate::follow::Bound,
    pinned: &mecha_core::persona::agent::Pinned,
    provider: Box<dyn mecha_core::provider::Provider>,
    store: &std::path::Path,
) -> Result<(Agent, Vec<mecha_core::persona::agent::Refused>)> {
    use mecha_core::persona::agent as persona;
    let mut tools = persona::registry_as(bound.agent.registry(), &pinned.name, &pinned.settings);
    // The persona's files (§10): its own reader over its own folders, put in
    // after the registry is built — so `answers = "files"`, which withholds
    // what reads beyond them, keeps the one tool that reads them — and never
    // in the assistant's registry, which has no persona to read for. Over
    // the store the caller's chats live in, never a second guess at it.
    let extractor = document_extractor(&bound.config).map(Arc::new);
    // The reader's cap, read off the reader the config builds — 0 without
    // one, or with its cache off, where no document is indexed ahead.
    let max_doc_bytes = extractor
        .as_ref()
        .filter(|e| e.config().cache)
        .map(|e| e.config().max_file_bytes())
        .unwrap_or(0);
    let reader = mecha_core::persona::files::FileRead::new(
        store.to_path_buf(),
        pinned.name.clone(),
        extractor,
    );
    // Past `registry_as`, through its checks all the same (#776): a form
    // that could send is refused by name — in a release build too (review
    // of #459).
    persona::admit_own(&mut tools, Arc::new(reader), &pinned.name, &pinned.settings);
    // Its search beside it, on the same terms (§10.4).
    let search = mecha_core::persona::search::FileSearch::new(
        store.to_path_buf(),
        pinned.name.clone(),
        file_embedder(&bound.config),
        max_doc_bytes,
    );
    persona::admit_own(&mut tools, Arc::new(search), &pinned.name, &pinned.settings);
    // Its own memory, on the same terms (§9.7, "on demand"): offered when
    // the pinned version's memory is on, so the tool list — the front of the
    // cached prefix — never changes mid-chat; each call reads the switches
    // live, so turning memory off reaches the chat at its next call.
    // `answers = "files"` keeps them — each declares it reaches nothing
    // beyond the persona's own store: the `[memory]` switches are memory's
    // control, and a files-only `memory_read` returns the owner's words and
    // the persona's, never what a tool brought back (owner ruling
    // 2026-10-02).
    use mecha_core::persona::memory_tools;
    if memory_tools::offers_search(&pinned.settings) {
        let search = memory_tools::MemorySearch::new(
            store.to_path_buf(),
            pinned.name.clone(),
            file_embedder(&bound.config),
            bound.config.agent.timezone(),
        );
        persona::admit_own(&mut tools, Arc::new(search), &pinned.name, &pinned.settings);
    }
    if memory_tools::offers_read(&pinned.settings) {
        let read = memory_tools::MemoryRead::new(
            store.to_path_buf(),
            pinned.name.clone(),
            bound.config.agent.timezone(),
        );
        persona::admit_own(&mut tools, Arc::new(read), &pinned.name, &pinned.settings);
    }
    let system = persona::system_prompt(pinned)?;
    let ctx = bound.agent.ctx();
    let agent = Agent::new(
        provider,
        tools.registry,
        Arc::new(ModeApprover {
            mode: PermissionMode::ReadOnly,
        }),
        ToolCtx {
            workspace: ctx.workspace.clone(),
            shell_timeout: ctx.shell_timeout,
            security: persona::security(&ctx.security),
            output_budget_bytes: ctx.output_budget_bytes,
            ..ToolCtx::default()
        },
        persona::agent_config(&bound.config.agent, system),
        Some(bound.model.clone()),
    )?
    .with_context_window(bound.context_window)
    .with_clock(run_clock()?)
    // A persona answers the turn in front of it from what was said, not
    // from its own earlier plans, which it otherwise re-reads and re-sends.
    .with_prior_thinking(mecha_core::message::PriorThinking::Drop)
    // A persona that keeps sending one failed call, unchanged, does not
    // find its way out: after one retry the third identical failure ends
    // the run, so the owner hears of it instead of waiting through four
    // more (`Agent::with_refused_repeats`).
    .with_refused_repeats(PERSONA_REFUSED_REPEATS)
    // Nor from earlier replies cut off mid-sentence, which it otherwise
    // learns to write: "…\n\nI", spoken as a dangling word.
    .with_prior_tails(mecha_core::message::PriorTails::Trim)
    // And none of the per-run notes a chat recorded into its owner turns
    // before run notes (`RunContext::notes`) existed: those now ride their own
    // run only, so each recorded copy is stale (`message::is_recorded_note`).
    // The first chat-start memory block is material and stays (#575).
    .with_prior_nudges(mecha_core::message::PriorNudges::Drop);
    Ok((agent, tools.refused))
}

/// Register the recall tool over this session's transcript, so the run can
/// search its own recorded history — including what a compaction summarised
/// away — instead of re-running tools or re-living the dropped stretch.
///
/// Call this *before* appending the session's `Record::Config`: that record
/// captures the registry's tool list for replay, and a list missing `recall`
/// would make every replay diff against a surface the run never had.
///
/// Where it belongs is decided by what the transcript can hold (see
/// `mecha_core::tool::recall`): chat and the TUI always (their sessions span
/// runs, and prior turns are exactly what compaction removes), a resumed
/// `mecha run` (the resumed file holds the history). Not fresh one-shots or
/// triggers — a per-run session's record is empty until the run ends, so the
/// tool would be a dead spec in the prompt. And not Slack: one shared agent
/// serves every thread while sessions are per-run, so a per-run insert into
/// the shared registry would point one thread's recall at another thread's
/// transcript — a cross-conversation read the fixed path exists to prevent.
pub fn register_recall(agent: &mut Agent, session: &mecha_core::session::Session) {
    agent
        .registry_mut()
        .insert(Arc::new(mecha_core::tool::recall::Recall::new(
            session.path.clone(),
        )));
}

/// Give the agent `propose_follow_up`, over the owner's follow-up store.
///
/// Registered by the front ends a follow-up can return to — the web chat
/// and the TUI — and nowhere a run's conversation is not the owner's to come
/// back to: not a trigger, a batch, an eval or Slack (whose sessions are
/// per-run, the `register_recall` reason). Not yet the readline `mecha
/// chat` either, which records a session and could: web first, then the
/// TUI, is the owner's order (design F4), and the REPL follows with Slack. The tool refuses at call time
/// where the run records no session (`ToolCtx::recorded_session`).
///
/// **Off unless the owner switched it on** — `[features] followups`, the
/// switch Settings → Features writes — and withheld like any tool by
/// `[tools] disabled` (or an `[tools] enabled` list that does not name it),
/// the predicate `mecha features` reads for the row. A store that cannot
/// be opened leaves the tool out, and the reason comes back for the caller
/// to show where its surface can: the TUI's switch path holds the
/// alternate screen, where a stderr line would be drawn over and lost.
pub fn register_follow_ups(agent: &mut Agent, cfg: &mecha_core::config::Config) -> Option<String> {
    let name = mecha_core::tool::follow_up::NAME;
    if !mecha_core::feature::switched_on(cfg, mecha_core::feature::Feature::Followups)
        || !cfg.tools.registers(name)
    {
        return None;
    }
    match mecha_core::followup::FollowUpStore::open_default() {
        Ok(store) => {
            agent.registry_mut().insert(Arc::new(
                mecha_core::tool::follow_up::ProposeFollowUp::new(
                    Arc::new(store),
                    Arc::new(mecha_core::clock::SystemClock),
                ),
            ));
            None
        }
        Err(e) => Some(format!(
            "proposed follow-ups are unavailable: the store could not be opened ({e:#})"
        )),
    }
}

/// Give the agent `propose_job`, over the owner's job proposal store.
///
/// Registered exactly where [`register_follow_ups`] is, and for its reason:
/// the proposal waits for the owner in the web app, and the chat's **auto**
/// (or the TUI's `/review auto`) is the standing word that may accept it —
/// neither of which a trigger, a batch, an eval or Slack has. A trigger in
/// particular never holds it: a job cannot propose the next job.
///
/// **A part of follow-ups** (`Feature::ProposedJobs`): on wherever
/// `[features] followups` is, and withheld alone by `[tools] disabled`. The
/// cron line a model gives is read in the owner's zone, taken here from the
/// same config the Jobs form falls back to.
pub fn register_proposed_jobs(
    agent: &mut Agent,
    cfg: &mecha_core::config::Config,
) -> Option<String> {
    let name = mecha_core::tool::propose_job::NAME;
    if !mecha_core::feature::switched_on(cfg, mecha_core::feature::Feature::ProposedJobs)
        || !cfg.tools.registers(name)
    {
        return None;
    }
    let opened = mecha_core::job_proposal::JobProposalStore::open_default()
        .and_then(|store| Ok((store, mecha_core::trigger::TriggerStore::default_root()?)));
    match opened {
        Ok((store, triggers)) => {
            let tool = mecha_core::tool::propose_job::ProposeJob::new(
                Arc::new(store),
                triggers,
                Arc::new(mecha_core::clock::SystemClock),
                cfg.agent.timezone(),
            )
            .with_checker(agent.wait_checker().map(|checker| {
                checker.with_page_reader(Arc::new(crate::commands::trigger::ProposalPage))
            }));
            agent.registry_mut().insert(Arc::new(tool));
            None
        }
        Err(e) => Some(format!(
            "proposed jobs are unavailable: the store could not be opened ({e:#})"
        )),
    }
}

/// Give the agent `propose_browse`, over the owner's store of proposed
/// browses (`BROWSER-DESIGN.md` §8 item 3, BR4).
///
/// Only beside a browser that could run a release: `browse`, or `browse_site`,
/// which starts nothing on this machine and so can be there without it. With
/// only the second, only a site can be proposed. And only from the web
/// chat, whose process lands the answer in the conversation that asked
/// (`serve::chat::spawn_browse_answers`); a surface that could not bring the
/// answer back must not offer to ask.
pub fn register_proposed_browses(
    agent: &mut Agent,
    cfg: &mecha_core::config::Config,
) -> Option<String> {
    let name = mecha_core::tool::propose_browse::NAME;
    if !cfg.tools.registers(name) {
        return None;
    }
    // The names `browse_site` was built with, so the two cannot disagree.
    let sites = agent
        .registry()
        .get("browse_site")
        .map(|t| t.input_schema()["properties"]["site"]["enum"].take())
        .and_then(|names| serde_json::from_value::<Vec<String>>(names).ok())
        .unwrap_or_default();
    let web = agent.registry().get("browse").is_some();
    if !web && sites.is_empty() {
        return None;
    }
    match mecha_core::browse_proposal::BrowseProposalStore::open_default() {
        Ok(store) => {
            let tool = mecha_core::tool::propose_browse::ProposeBrowse::new(
                Arc::new(store),
                Arc::new(mecha_core::clock::SystemClock),
                sites,
            );
            agent.registry_mut().insert(Arc::new(match web {
                true => tool,
                false => tool.only_sites(),
            }));
            None
        }
        Err(e) => Some(format!(
            "proposed browses are unavailable: the store could not be opened ({e:#})"
        )),
    }
}

/// `@path` reads from a file; anything else is the literal value. Lets
/// `--system @prompts/reviewer.md` work without a second flag.
pub fn read_maybe_file(value: &str) -> Result<String> {
    match value.strip_prefix('@') {
        Some(path) => std::fs::read_to_string(path)
            .with_context(|| format!("reading system prompt from {path}")),
        None => Ok(value.to_string()),
    }
}

/// Find a tool by its bare name whatever prefix config gave the server.
///
/// `mail__mail_recent` assumes the server is aliased `mail` with
/// `prefix_tools` on, and neither is guaranteed — a deployment that renamed
/// the server would get "tool not available" from a driver that hardcoded the
/// prefix. Matching on the suffix is what `[outbox] tools` already does when
/// it warns about a routed name.
///
/// Lives here rather than beside its first caller because there is now more
/// than one driver reaching the tool surface from the command line, and two
/// copies of this rule is two places for a prefix assumption to creep back in.
pub fn find_tool<'a>(
    registry: &'a Registry,
    bare: &str,
) -> Option<&'a Arc<dyn mecha_core::tool::Tool>> {
    registry
        .iter()
        .find(|t| t.name() == bare || t.name().ends_with(&format!("__{bare}")))
}

/// The board, read **by the harness** for the situation brief
/// (`mecha_core::brief`, B1): one `kg_task_list` through the run's own tool
/// surface, called here rather than by the model, so its answer never
/// enters the conversation and arms no taint — the graph server is
/// registered untrusted, and the same rows fetched by the model inside the
/// run would. The answer goes to `brief::board_of`, which keeps counts and
/// pointers and drops every row's prose.
///
/// `Err` is the reason in the harness's own words, never the server's: a
/// refusal's text is the server's to write, and the reason is recorded.
pub async fn read_board_for_brief(
    registry: &Registry,
    tctx: &mecha_core::tool::ToolCtx,
    deadline: std::time::Duration,
) -> std::result::Result<serde_json::Value, String> {
    let Some(list) = find_tool(registry, "kg_task_list") else {
        return Err("`kg_task_list` is not on this run's tool surface".into());
    };
    // Bounded: the brief is a record, and a graph server that hangs must
    // cost the brief its board, never the run its start.
    let call = list.call(serde_json::json!({ "include_closed": false }), tctx);
    match tokio::time::timeout(deadline, call).await {
        Err(_) => Err(format!(
            "`kg_task_list` did not answer within {} ms",
            deadline.as_millis()
        )),
        Ok(Err(_)) => Err("the `kg_task_list` call failed".into()),
        Ok(Ok(out)) if out.is_error => Err("`kg_task_list` answered with an error".into()),
        Ok(Ok(out)) => serde_json::from_str(&out.content)
            .map_err(|_| "`kg_task_list` did not answer with JSON".into()),
    }
}

/// How long the brief's board read may hold an unattended run's start — a
/// delegated task or a trigger, where it is amortised over the run.
pub const BRIEF_BOARD_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

/// The same, for an interactive turn (a web chat, a spoken one): a person
/// is waiting for the first word, so a slow graph server costs the brief its
/// board after two seconds rather than the person ten (found on review).
pub const BRIEF_BOARD_TIMEOUT_INTERACTIVE: std::time::Duration = std::time::Duration::from_secs(2);

/// The provider's address when it is a local llama-server — the one server
/// here known to answer `/slots`, scoped the way `preflight_provider` scopes
/// `/props` — and `None` for any other, which the brief records as having
/// no slots of ours to count.
pub fn local_server_for_brief(
    config: &mecha_core::config::Config,
    provider: &str,
    model: &str,
) -> Option<mecha_core::brief::LocalServer> {
    let (_, pcfg) = config.provider(Some(provider)).ok()?;
    if pcfg.kind != "local" {
        return None;
    }
    // The run's model, not the entry's: under `--model` they differ, and a
    // router answers `/slots` for the model named (found on review).
    Some(mecha_core::brief::LocalServer {
        base_url: pcfg.base_url.clone()?,
        model: Some(model.to_string()),
    })
}

/// Assemble this run's situation brief and put it on the run's context —
/// the one call the front-ends outside `serve` make (`tasks work`, a
/// trigger, `mecha run`), after the anchor is seeded and the budget set,
/// before the run. The board is read here, open tasks only, the same read on
/// every door, under `deadline` — [`BRIEF_BOARD_TIMEOUT`] where the run is
/// unattended, [`BRIEF_BOARD_TIMEOUT_INTERACTIVE`] where a person waits;
/// the web door makes the same reads itself (`serve::chat`). Assembled and
/// recorded whatever `[agent] situation_brief` says: that lever decides
/// only whether the loop delivers it.
pub async fn brief_run(
    agent: &Agent,
    config: &mecha_core::config::Config,
    provider: &str,
    cx: &mut mecha_core::agent::RunContext,
    convo: &mecha_core::agent::Conversation,
    session: Option<&str>,
    deadline: std::time::Duration,
) {
    let local = local_server_for_brief(config, provider, agent.model());
    // The reads that wait on another process or the disk, taken together;
    // the previous-attempts walk (3a-2) under the board's deadline.
    let (board, slots, attempts) = tokio::join!(
        read_board_for_brief(agent.registry(), &cx.tools, deadline),
        mecha_core::brief::slots_for(local.as_ref()),
        mecha_core::brief::attempts::for_run_within(
            convo.goal_anchor.clone(),
            session.map(str::to_string),
            agent.now(),
            deadline,
        ),
    );
    let brief = mecha_core::brief::assemble_for_run(agent, cx, convo, attempts, board, slots);
    cx.brief = Some(Arc::new(brief));
}

/// The in-run appraiser for a run about to start, for the front ends that
/// install one: `None` with `[agent] in_run_appraisal` off, and otherwise
/// the handle or the reason there is none, for the caller to say. Called
/// after the brief is on the context, since the arming test reads it.
#[cfg(feature = "memory-prototype")]
pub fn in_run_appraiser(
    agent: &Agent,
    session: Option<&mecha_core::session::Session>,
    anchor: Option<&mecha_core::goal::GoalRef>,
    brief: Option<&mecha_core::brief::SituationBrief>,
    server: Option<&mecha_core::brief::LocalServer>,
) -> Option<
    Result<Arc<mecha_core::appraisal_run::InRunAppraiser>, mecha_core::appraisal_run::NotArmed>,
> {
    use mecha_core::appraisal_run::{InRunAppraiser, NotArmed};
    if !agent.config().in_run_appraisal {
        return None;
    }
    Some(match session {
        None => Err(NotArmed::NotRecorded),
        Some(session) => InRunAppraiser::for_run(
            agent.provider_shared(),
            agent.model(),
            session,
            anchor,
            brief,
            server,
        )
        .map(Arc::new),
    })
}

/// Take a tool off a run's surface by its bare name, prefix or not.
///
/// [`find_tool`]'s rule in the other direction, and it must stay that way:
/// withholding `kg_task_update` while a deployment has `prefix_tools` on
/// would otherwise silently withhold nothing, and a control that quietly
/// stops applying is worse than one that was never claimed.
///
/// **The withdrawn tool is handed back, and that is the point.** The harness
/// keeps a handle the model can no longer dispatch through, which is exactly
/// what "status is moved by the harness, and the model is never given a tool
/// that sets it" (D5) needs to be true of: one tool, one holder, and the
/// holder is not the party the status is a judgement about. Returning the
/// name too lets a caller report what it actually withheld rather than
/// assuming the name it asked for was there.
/// Subagent profiles that would hand a withheld tool back to the model.
///
/// **`withhold_tool` cannot reach a child registry, and that is structural.**
/// `build_subagent` clones each allowed tool out of the pool into a separate
/// registry while the agent is being prepared, so removing a tool from the
/// parent afterwards leaves any child that allowlisted it holding a live
/// handle. A run told "you have no tool that sets status" could then simply
/// delegate — the same hole hooks and the outbox route close by inheritance
/// (`subagents inherit the parent's hooks, or delegating is the way around a
/// pre_tool policy`), arriving where inheritance cannot reach.
///
/// So the caller refuses instead. Named profiles rather than a silent strip,
/// because a subagent quietly missing the tool its description promises is
/// the crippled-child failure `build_subagent` already rejects a typo for.
pub fn subagents_holding(config: &mecha_core::config::Config, bare: &str) -> Vec<String> {
    config
        .subagents
        .iter()
        .filter(|p| {
            p.tools
                .iter()
                .any(|t| t == bare || t.ends_with(&format!("__{bare}")))
        })
        .map(|p| p.name.clone())
        .collect()
}

pub fn withhold_tool(
    registry: &mut Registry,
    bare: &str,
) -> Option<(String, Arc<dyn mecha_core::tool::Tool>)> {
    let name = registry
        .iter()
        .map(|t| t.name().to_string())
        .find(|n| n == bare || n.ends_with(&format!("__{bare}")))?;
    registry.remove(&name).map(|tool| (name, tool))
}

/// The outbox items one session has staged so far.
///
/// Beside [`find_tool`] for the reason that one is here: more than one driver
/// now runs a seeded agent and reports what it staged by diffing this across
/// the run, and two copies is two places for the session-id join to drift.
pub fn staged_ids(session_id: &str) -> std::collections::HashSet<String> {
    mecha_core::outbox::OutboxStore::open_existing_default()
        .and_then(|s| s.items().ok())
        .map(|items| {
            items
                .iter()
                .filter(|i| i.session_id.as_deref() == Some(session_id))
                .map(|i| i.id.clone())
                .collect()
        })
        .unwrap_or_default()
}

/// The context a command-line driver calls a tool with: the run's workspace,
/// the configured limits, and nothing else. Same shape every driver needs, so
/// it is built once.
pub fn tool_ctx(prepared: &PreparedTools) -> ToolCtx {
    ToolCtx {
        workspace: prepared.workspace.clone(),
        shell_timeout: std::time::Duration::from_secs(prepared.config.tools.shell_timeout_secs),
        security: prepared.config.security.clone(),
        output_budget_bytes: prepared.config.tools.resolved_output_budget(None),
        ..Default::default()
    }
}

/// An [`Asker`] with nobody behind it: every question is declined at once.
///
/// Two callers, one fact — there is no human. An eval run has nobody watching,
/// and declining is the honest thing for the tool to report, leaving the model
/// to proceed and say which reading it chose. A replay has nobody either, and
/// there it is stronger than honesty: `Asker`'s own contract says a tool that
/// blocks forever is worse than one that does not exist, and a corpus walk is
/// exactly the job that would otherwise hang overnight on a prompt nobody will
/// ever see.
///
/// [`Asker`]: mecha_core::tool::ask::Asker
pub struct NoOneToAsk;

#[async_trait::async_trait]
impl mecha_core::tool::ask::Asker for NoOneToAsk {
    async fn ask(&self, _question: &str, _options: &[String]) -> Option<String> {
        None
    }
    /// Nobody: no answer of either kind.
    async fn ask_about(
        &self,
        _ctx: &mecha_core::tool::ToolCtx,
        _question: &str,
        _options: &[String],
        _goal: Option<&mecha_core::goal::GoalHypothesis>,
    ) -> Option<mecha_core::tool::ask::Reply> {
        None
    }
}

/// Tools a replay may offer **for their description alone**, when the live
/// registry cannot build them.
///
/// **The membership rule is one sentence: a tool whose presence depends on a
/// *front-end* rather than on configuration.** An MCP server that is not
/// connected, or a mail server since renamed, is a real difference between the
/// recording and now, and the bail is right for it — the replay would be
/// asking a different agent a different question. A tool that the replaying
/// process does not build — one a front end, or a command's own run, installs
/// beside the surface [`prepare`] returns — is a different thing: its absence
/// says nothing about the run and everything about the process doing the
/// reading. (`ask_user` was once a front end's alone; since #904
/// `mecha trigger run` installs it too, after `prepare`, so the replaying
/// process still does not hold it.)
///
/// Eight qualify; the first three, measured, account for the store:
///
/// | tool | registered by | sessions it blocked |
/// |---|---|---|
/// | `ask_user` | a front-end that owns a human; a trigger's run (#904) | 246 of 408 |
/// | `recall` | the session-recording front-ends | 122 |
/// | `show_file` | a front-end with a thread attached | 55 |
/// | `propose_follow_up` | the web chat and the TUI, since 2026-11-18 | new |
/// | `propose_job` | the web chat and the TUI, beside it | new |
/// | `propose_browse` | the web chat, where `browse` or `browse_site` is | new |
/// | `wait_for` | delegated task runs and their resumes | new |
/// | `propose_plan` | delegated task runs and their resumes | new |
///
/// Together they take the store from **22% replayable to 76%**, measured by
/// comparing each session's recorded tool list against the surface
/// [`prepare`] builds. The residual 97 sessions name a `pkg__*` or a
/// `google__*` tool and stay refused, which is the bail doing its job — the
/// second of those is a server that was renamed to `mail__*`, so those
/// recordings are permanently unreplayable and nothing here should pretend
/// otherwise.
///
/// Two properties make this faithful rather than a fake.
///
/// **Every entry is the real tool**, so its description and schema are the
/// bytes the recording put in front of the model rather than a stub written to
/// look similar. That matters most for `ask_user`, whose decline wording is
/// A/B-measured, and it costs nothing for the other two.
///
/// **And each is unreachable rather than merely unused.**
/// [`mecha_core::replay_run::replay_registry`] consults this only in the modes
/// where nothing executes — `Stop` and `Error` — so the constructor arguments
/// below are never read. That is what licenses the inert ones: a `recall` over
/// a path that does not exist and a `show_file` that would refuse every size
/// are not lies waiting to be believed, they are values in a branch the replay
/// cannot enter. **A plausible-looking argument would be the worse choice** —
/// a real transcript path here reads to the next person as though the tool
/// were live, and invites them to rely on it.
///
/// Not `Live`: there the replay leaves the recording and executes the reads
/// its gate admits for real, and a run holding a permanently-erroring tool is
/// not that — its divergence would read as a finding about the model when it is
/// a finding about the harness. That is a measurement-validity argument rather
/// than a fail-fast preference, and it is why the gate is on what a mode
/// *does* and never on its name.
pub fn surface_only_registry() -> Registry {
    let mut r = Registry::new();
    r.insert(Arc::new(mecha_core::tool::ask::AskUserTool::new(Arc::new(
        NoOneToAsk,
    ))));
    r.insert(Arc::new(mecha_core::tool::wait_for::WaitFor::default()));
    r.insert(Arc::new(mecha_core::tool::plan::ProposePlan::new(
        Arc::new(NoOneToAsk),
        &[],
    )));
    // Named for what it is, not for a session: see the note above on why an
    // inert argument beats a plausible one.
    r.insert(Arc::new(mecha_core::tool::recall::Recall::new(
        std::path::PathBuf::from("(no transcript — a replay never calls this)"),
    )));
    // Kept whatever `slack` says: this reproduces what recorded sessions
    // were shown, and is never executed (see above). The live registration
    // — the TUI's — asks the switch.
    r.insert(Arc::new(crate::slack::show::ShowFileTool::new(0)));
    // A store under a path that does not exist, never opened: the replay
    // modes this serves execute nothing (above).
    r.insert(Arc::new(mecha_core::tool::follow_up::ProposeFollowUp::new(
        Arc::new(mecha_core::followup::FollowUpStore::open_unchecked(
            std::path::PathBuf::from("(no store — a replay never calls this)"),
        )),
        Arc::new(mecha_core::clock::SystemClock),
    )));
    r.insert(Arc::new(mecha_core::tool::propose_job::ProposeJob::new(
        Arc::new(mecha_core::job_proposal::JobProposalStore::open_unchecked(
            std::path::PathBuf::from("(no store — a replay never calls this)"),
        )),
        std::path::PathBuf::from("(no triggers — a replay never calls this)"),
        Arc::new(mecha_core::clock::SystemClock),
        None,
    )));
    r.insert(Arc::new(
        mecha_core::tool::propose_browse::ProposeBrowse::new(
            Arc::new(
                mecha_core::browse_proposal::BrowseProposalStore::open_unchecked(
                    std::path::PathBuf::from("(no store — a replay never calls this)"),
                ),
            ),
            Arc::new(mecha_core::clock::SystemClock),
            Vec::new(),
        ),
    ));
    r
}

#[cfg(test)]
mod persona_provider_tests {
    use super::*;

    #[test]
    fn a_persona_converses_unseeded_and_its_judge_keeps_the_seed() {
        let cfg = mecha_core::config::ProviderConfig {
            kind: "local".into(),
            model: Some("m".into()),
            temperature: Some(0.6),
            seed: Some(42),
            ..Default::default()
        };
        let chat = persona_provider_config(&cfg, PersonaUse::Converse);
        assert_eq!(chat.seed, None);
        assert_eq!(
            (&chat.kind, &chat.model, chat.temperature),
            (&cfg.kind, &cfg.model, cfg.temperature)
        );
        let judge = persona_provider_config(&cfg, PersonaUse::Judge);
        assert_eq!(judge.seed, Some(42), "a verdict reproducible from the text");
    }

    /// A config the provider refuses is refused for the chat as well as its
    /// judge: unseeding the chat alone would open it with no crisis judge.
    #[test]
    fn a_config_the_judge_cannot_run_on_opens_no_chat() {
        let refused = mecha_core::config::ProviderConfig {
            kind: "anthropic".into(),
            model: Some("claude-opus-5".into()),
            api_key: Some("unused".into()),
            seed: Some(42),
            ..Default::default()
        };
        for use_ in [PersonaUse::Converse, PersonaUse::Judge] {
            let err = build_for(&refused, use_).err().map(|e| format!("{e:#}"));
            assert!(
                err.as_deref().is_some_and(|e| e.contains("seed")),
                "{use_:?}: {err:?}"
            );
        }
        let fine = mecha_core::config::ProviderConfig {
            seed: None,
            ..refused
        };
        assert!(build_for(&fine, PersonaUse::Converse).is_ok());
        assert!(build_for(&fine, PersonaUse::Judge).is_ok());
    }
}

#[cfg(test)]
mod refusal_tests {
    use super::*;

    /// The denials file wraps only an experiment's run, stops any other
    /// run's start, and an unnamed file passes the approver through.
    #[test]
    fn the_denials_file_gates_on_the_experiment_kind() {
        let dir = std::env::temp_dir().join(format!("mecha-setup-deny-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("denials.toml");
        std::fs::write(&path, "[[deny]]\ntool = \"shell\"\nreason = \"no\"\n").unwrap();
        let inner = || -> Arc<dyn Approver> {
            Arc::new(ModeApprover {
                mode: PermissionMode::Allow,
            })
        };
        let file = || Some(path.to_string_lossy().to_string());
        let (_, rules) =
            scripted_refusals_from(inner(), file(), Some("experiment".into())).unwrap();
        assert_eq!(rules.len(), 1, "wrapped under the experiment's kind");
        for kind in [Some("test"), Some("task"), None] {
            let e = match scripted_refusals_from(inner(), file(), kind.map(str::to_string)) {
                Err(e) => e.to_string(),
                Ok(_) => panic!("{kind:?} must not be wrapped"),
            };
            assert!(e.contains("is an experiment's channel"), "{kind:?}: {e}");
        }
        let (_, rules) = scripted_refusals_from(inner(), None, Some("test".into())).unwrap();
        assert!(rules.is_empty(), "no file: the approver passes through");
        let (_, rules) = scripted_refusals_from(inner(), Some(String::new()), None).unwrap();
        assert!(rules.is_empty(), "an empty name is no file");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod file_embedder_tests {
    use super::*;

    /// Review of #467: persona file search reaches the embeddings server
    /// only where documents are configured *and* switched on — the switch,
    /// as every connection asks it.
    #[test]
    fn the_documents_switch_gates_the_embeddings_server() {
        let mut cfg = Config::default();
        assert!(file_embedder(&cfg).is_none(), "no [documents] table");
        cfg.documents = Some(mecha_core::document::DocumentsConfig::default());
        cfg.features.0.insert("documents".into(), true);
        assert!(file_embedder(&cfg).is_some());
        cfg.features.0.insert("documents".into(), false);
        assert!(file_embedder(&cfg).is_none(), "switched off");
    }
}

#[cfg(test)]
mod proposed_browse_tests {
    use super::*;

    struct Named(&'static str);
    #[async_trait::async_trait]
    impl mecha_core::tool::Tool for Named {
        fn name(&self) -> &str {
            self.0
        }
        fn description(&self) -> &str {
            "a stand-in"
        }
        fn input_schema(&self) -> serde_json::Value {
            serde_json::json!({"type": "object", "properties": {"site": {"enum": ["acme"]}}})
        }
        async fn call(
            &self,
            _: serde_json::Value,
            _: &mecha_core::tool::ToolCtx,
        ) -> Result<mecha_core::tool::ToolOutput> {
            unreachable!("never called")
        }
    }

    /// Offered beside a browser that could run what is released, and for no
    /// more than that browser could run.
    #[test]
    fn a_browse_is_proposed_only_where_one_could_run() {
        let _home = crate::testenv::HomeGuard::new("proposed-browse-offer");
        for (beside, offered) in [("browse", true), ("browse_site", true), ("fs_read", false)] {
            let mut agent = crate::commands::serve::test_agent();
            agent.registry_mut().insert(Arc::new(Named(beside)));
            assert_eq!(
                register_proposed_browses(&mut agent, &Config::default()),
                None
            );
            let held = agent.registry().get("propose_browse");
            assert_eq!(held.is_some(), offered, "beside {beside}");
            if let Some(held) = held {
                let required = &held.input_schema()["required"];
                let needs_a_site = required.as_array().unwrap().iter().any(|r| r == "site");
                assert_eq!(needs_a_site, beside == "browse_site");
            }
        }
    }

    /// Only `serve` lands an answer, so only `serve` may offer the asking. A
    /// terminal chat that proposed one would never hear back.
    #[test]
    fn no_terminal_surface_offers_to_propose_a_browse() {
        assert!(include_str!("commands/serve/chat.rs").contains("register_proposed_browses("));
        for source in [
            include_str!("tui/mod.rs"),
            include_str!("commands/chat.rs"),
            include_str!("commands/run.rs"),
        ] {
            assert!(!source.contains("register_proposed_browses"));
        }
    }
}

#[cfg(test)]
mod surface_only_tests {
    use super::surface_only_registry;

    /// The three names that made 78% of the store unreplayable, asserted by
    /// name rather than by count.
    ///
    /// A count would pass while the set drifted; these are the ones measured
    /// against the store, and each is here because **no CLI process can build
    /// it however it is configured** — which is the membership rule, and the
    /// line between this and the bail. If a fourth front-end tool is ever
    /// registered, this test failing is the reminder that a replay of every
    /// session recorded after it will refuse to start.
    #[test]
    fn the_front_end_tools_are_all_of_them_and_only_them() {
        let r = surface_only_registry();
        let mut names: Vec<&str> = r.iter().map(|t| t.name()).collect();
        names.sort();
        assert_eq!(
            names,
            [
                "ask_user",
                "propose_browse",
                "propose_follow_up",
                "propose_job",
                "propose_plan",
                "recall",
                "show_file",
                "wait_for"
            ]
        );
    }

    /// Faithful rather than a fake: each entry is the *real* tool, so what the
    /// model is offered is the bytes the recording offered it.
    ///
    /// Checked on the description because that is the part a stub would get
    /// wrong and nobody would notice — a name and a schema are easy to
    /// reproduce, and prose is not.
    #[test]
    fn every_stand_in_carries_a_real_description_and_schema() {
        for tool in surface_only_registry().iter() {
            let d = tool.description();
            assert!(
                d.len() > 80,
                "`{}` has a stub description ({} bytes)",
                tool.name(),
                d.len()
            );
            assert!(
                tool.input_schema().get("properties").is_some(),
                "`{}` has no schema properties",
                tool.name()
            );
        }
    }

    /// The constructor arguments are inert on purpose, and this is the
    /// assertion that keeps them that way.
    ///
    /// `replay_registry` consults this registry only where nothing executes,
    /// so a `recall` pointed at a path that cannot exist is a value in an
    /// unreachable branch rather than a lie. If someone later makes one of
    /// these look real — a live transcript path, a genuine upload cap — the
    /// next reader will believe it, and the branch it sits in will still never
    /// run.
    #[test]
    fn the_inert_arguments_are_visibly_inert() {
        let r = surface_only_registry();
        let recall = r.get("recall").expect("recall is a stand-in");
        // Nothing to assert about behaviour — it cannot be reached. What is
        // assertable is that the thing standing in is the real type, which is
        // what `every_stand_in_carries_a_real_description_and_schema` covers,
        // and that it is registered at all.
        assert_eq!(recall.name(), "recall");
        assert_eq!(
            r.get("show_file").map(|t| t.name()),
            Some("show_file"),
            "show_file is a mecha-cli tool, so core cannot build it — this \
             registry is where the caller supplies what core cannot"
        );
    }
}

#[cfg(test)]
mod tests {
    /// Every tool `persona_agent` builds over the persona's own store goes
    /// through `persona::admit_own` (#776): the rule lives where the compiler
    /// cannot see it, and a bare insert there skips the persona declaration,
    /// the read-only refusal and `answers = "files"` without a test noticing
    /// — the four tools it builds today would pass either way (review of
    /// #778).
    #[test]
    fn persona_agent_admits_every_tool_through_the_persona_checks() {
        let src = include_str!("setup.rs");
        let start = src
            .find("pub fn persona_agent(")
            .expect("persona_agent is here");
        let body = &src[start..];
        let body = &body[..body.find("\n}\n").expect("persona_agent ends")];
        assert!(
            !body.contains("registry.insert("),
            "persona_agent inserts a tool directly; use persona::admit_own"
        );
        assert_eq!(
            body.matches("persona::admit_own(").count(),
            4,
            "a tool was added to or removed from the persona's own store; \
             check it goes through `admit_own` and bump the count"
        );
    }

    /// The persona door is where a run of identical failures ends sooner
    /// (`Agent::with_refused_repeats`), and that one line is the whole
    /// behaviour: the guard and the builder are tested in `agent.rs`, which
    /// builds its own agent, so deleting the line here left every test
    /// green (review of #869). Read from the source, as the admit check
    /// above is.
    #[test]
    fn persona_agent_ends_a_refused_repeat_sooner() {
        let src = include_str!("setup.rs");
        let start = src
            .find("pub fn persona_agent(")
            .expect("persona_agent is here");
        let body = &src[start..];
        let body = &body[..body.find("\n}\n").expect("persona_agent ends")];
        assert!(
            body.contains(".with_refused_repeats(PERSONA_REFUSED_REPEATS)"),
            "persona_agent no longer sets its own count of identical failures"
        );
        // Three: one retry, then the stop. Fewer is held to the guard's
        // floor anyway; more gives back the resends this was added to end.
        assert_eq!(super::PERSONA_REFUSED_REPEATS, 3);
    }

    #[cfg(feature = "monty")]
    #[tokio::test]
    async fn wait_check_starts_only_the_saved_mentioned_servers_and_fails_closed() {
        use serde_json::json;
        let home = crate::testenv::HomeGuard::new("check-mcp");
        let workspace = mecha_core::testdir::TestDir::new("check-mcp-work");
        let fixture = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../mecha-core/tests/fixtures/selected_graph_mcp.py"
        );
        let mut config = String::from("[features]\ncode=true\n");
        for (server, prefix) in [("letters", false), ("folder", true), ("other", true)] {
            let marker = home.dir.join(server);
            config.push_str(&format!(
                r#"
[[mcp]]
name = "{server}"
command = "python3"
args = [{fixture:?}]
prefix_tools = {prefix}
[mcp.env]
GRAPH_FIXTURE_MODE = "inbox"
GRAPH_FIXTURE_MARKER = {marker:?}
[mcp.effects]
mail_search = "read"
docs_read = "read"
"#
            ));
        }
        let path = home.dir.join("config.toml");
        std::fs::write(&path, &config).unwrap();
        let opts = GlobalOpts {
            global_config_only: true,
            workspace: Some(workspace.canonicalize().unwrap()),
            ..Default::default()
        };
        let now = chrono::Utc::now();
        let mut wait:mecha_core::wait::Wait=serde_json::from_value(json!({
            "id":"wait-basket","kind":"check","what":"the tally","then":"Recount.",
            "since":now,"deadline":now+chrono::Duration::days(2),
            "session":"session-basket","state":"waiting","program":"mail_search(query='other__mail_search')",
            "baseline":"six", "check_tools":["mail_search","folder__docs_read"],
            "check_servers":{"mail_search":"letters","folder__docs_read":"folder","other__mail_search":"other"}
        })).unwrap();
        let tasks = super::prepare_tools_for(
            &opts,
            false,
            super::Carried::default(),
            Some(super::CheckSetup::Task(&wait)),
        )
        .await
        .unwrap();
        assert_eq!(tasks._mcp.len(), 1);
        assert!(tasks.registry.get("mail_search").is_some());
        assert_eq!(
            std::fs::read_to_string(home.dir.join("letters")).unwrap(),
            "spawn\n"
        );
        assert!(!home.dir.join("folder").exists() && !home.dir.join("other").exists());
        drop(tasks);
        wait.program = Some("folder__docs_read()".into());
        let tasks = super::prepare_tools_for(
            &opts,
            false,
            super::Carried::default(),
            Some(super::CheckSetup::Task(&wait)),
        )
        .await
        .unwrap();
        assert_eq!(tasks._mcp.len(), 1);
        assert!(tasks.registry.get("folder__docs_read").is_some());
        assert!(home.dir.join("folder").exists());
        assert!(!home.dir.join("other").exists());
        drop(tasks);
        std::fs::write(
            &path,
            config.replace("python3", "/nonexistent/fixture-interpreter"),
        )
        .unwrap();
        assert!(super::prepare_tools_for(
            &opts,
            false,
            super::Carried::default(),
            Some(super::CheckSetup::Task(&wait))
        )
        .await
        .is_err());
        wait.program = Some("'seven'".into());
        assert!(super::prepare_tools_for(
            &opts,
            false,
            super::Carried::default(),
            Some(super::CheckSetup::Task(&wait))
        )
        .await
        .unwrap()
        ._mcp
        .is_empty());
    }

    /// A routed name under a server that did not start is that server
    /// down, not a typo; a typo under a live server, or a name under no
    /// server, still warns (the owner's fresh Mac, 2026-10-14).
    #[test]
    fn a_down_server_is_not_blamed_on_spelling() {
        let server = |name: &str, prefix: Option<bool>| mecha_core::config::McpServerConfig {
            name: name.into(),
            prefix_tools: prefix,
            ..Default::default()
        };
        let servers = [server("mail", None), server("docs", None)];
        let live = ["docs__docs_append", "fs_read"];
        let down = |name: &str| super::routed_server_is_down(name, &servers, &live);
        assert!(down("mail__mail_send"));
        assert!(!down("docs__docs_apend"));
        assert!(!down("mial__mail_send"));
        assert!(!down("mailx__send"));
        // An unprefixed server registers bare names: a route spelled with
        // its prefix is a real miss, and still warns (review of #698).
        let bare = [server("graph", Some(false))];
        assert!(!super::routed_server_is_down(
            "graph__kg_search",
            &bare,
            &["kg_search"]
        ));
    }

    use super::{
        build_subagent, ensure_resident, excluded_by_allowlist, fold_agent_switches,
        front_end_interactive, jail_requests_answered, levers_off, offers_request_access,
        pin_named_model, posture_for, sandbox_line, step_escalation_enabled, step_escalation_slot,
    };
    use crate::GlobalOpts;

    /// The nightly's served model is the router's resident one or an error:
    /// a default that following fell back to is never "the model in use"
    /// (review of #726 — it would load over the resident, or name a
    /// placeholder).
    #[test]
    fn only_the_resident_model_passes_as_served_on_a_router() {
        let at = "http://127.0.0.1:8080";
        assert!(ensure_resident(at, "local-x", "x", Some("x")).is_ok());
        let other = ensure_resident(at, "local", "default-model", Some("x")).unwrap_err();
        assert!(format!("{other:#}").contains("would load it over `x`"));
        let unknown = ensure_resident(at, "local", "gpt-4o-mini", None).unwrap_err();
        assert!(format!("{unknown:#}").contains("cannot tell which model"));
    }

    /// `--model` pins: the default no longer follows the router to a sibling
    /// whose window and prices belong to another model.
    #[test]
    fn a_named_model_stops_the_default_following_the_router() {
        use mecha_core::config::{Config, ProviderConfig};
        use mecha_core::provider::router::{followed, Seen};
        let mut cfg = Config {
            default_provider: "local".into(),
            ..Default::default()
        };
        for (name, model, follow) in [
            ("local", "qwen3.6-35b-a3b", true),
            ("gemma26", "gemma-4-26b-a4b", false),
        ] {
            cfg.providers.insert(
                name.into(),
                ProviderConfig {
                    kind: "local".into(),
                    base_url: Some("http://127.0.0.1:8080".into()),
                    model: Some(model.into()),
                    follow_loaded: follow,
                    ..Default::default()
                },
            );
        }
        let seen = [Seen {
            base_url: "http://127.0.0.1:8080".into(),
            resident: Some("gemma-4-26b-a4b".into()),
            slots: Some(1),
        }];

        let mut unnamed = cfg.clone();
        pin_named_model(&mut unnamed, &GlobalOpts::default());
        assert_eq!(
            followed(&unnamed, "local", &seen).as_deref(),
            Some("gemma26")
        );

        let named = GlobalOpts {
            model: Some("qwen3.8-27b".into()),
            ..GlobalOpts::default()
        };
        pin_named_model(&mut cfg, &named);
        assert_eq!(followed(&cfg, "local", &seen), None);
    }

    /// The `shell` line describes the sandbox a call actually gets: a
    /// standing grant is mounted, so "the workspace only" would be false.
    #[test]
    fn the_sandbox_line_counts_the_grants_shell_mounts() {
        use mecha_core::grant::{Access, Grant, Grants, Source};
        use mecha_core::sandbox::{Backend, Sandbox, SandboxConfig};
        let sandbox = Sandbox::new(SandboxConfig {
            kind: Backend::Bwrap,
            ..SandboxConfig::default()
        });
        assert!(sandbox_line(&sandbox, &Grants::default()).ends_with("the workspace only"));
        let granted = Grants::standing(vec![Grant {
            path: std::path::PathBuf::from("/srv/papers"),
            access: Access::Read,
            source: Source::Config,
        }]);
        let line = sandbox_line(&sandbox, &granted);
        assert!(line.ends_with("beyond the workspace"), "{line}");
    }

    /// The options the web and Slack doors really build offer the tool, and a
    /// trigger's do not. Hand-written options are what let the first gate
    /// refuse `global_config_only` — which both doors set — with every test
    /// green (2026-10-18).
    #[test]
    fn the_web_and_slack_doors_offer_a_jail_request_and_a_trigger_does_not() {
        use mecha_core::session::SessionKind;
        let _home = crate::testenv::HomeGuard::new("offers-request-access");
        let cfg = Config::default();
        // The web door's own options are checked beside them, in
        // `serve::chat` (its module is private to `serve`).
        let slack = crate::slack::connector::agent_opts(
            &GlobalOpts::default(),
            &mecha_core::config::SlackConfig::default(),
        )
        .unwrap();
        assert!(
            slack.global_config_only,
            "the premise: the Slack door sets it"
        );
        assert!(offers_request_access(&slack, &cfg, false), "slack");
        let trigger = GlobalOpts {
            global_config_only: true,
            surface: Some(SessionKind::Trigger),
            ..GlobalOpts::default()
        };
        assert!(!offers_request_access(&trigger, &cfg, false), "trigger");
        let off = GlobalOpts {
            no_grants: true,
            ..slack.clone()
        };
        assert!(!offers_request_access(&off, &cfg, false), "--no-grants");
        let narrowed = GlobalOpts {
            tools: vec!["fs_read".into()],
            ..slack
        };
        assert!(
            !offers_request_access(&narrowed, &cfg, false),
            "an allowlist without it"
        );
    }

    /// `request_access` is registered only where its `escalate_access`
    /// reaches a person: never under `-y` on a terminal, never headless.
    #[test]
    fn a_jail_request_is_offered_only_where_a_person_can_answer_it() {
        use mecha_core::config::PermissionMode::{Allow, Ask, ReadOnly};
        use mecha_core::session::SessionKind as K;
        // A terminal with a person at it, asking.
        for s in [K::Chat, K::Tui, K::Run] {
            assert!(jail_requests_answered(Some(s), true, Ask), "{s:?}");
            // `-y` / `permission_mode = "allow"`: a `ModeApprover`, whose
            // `escalate` is `Blocked` (review of #711), and read-only.
            assert!(!jail_requests_answered(Some(s), true, Allow), "{s:?} -y");
            assert!(!jail_requests_answered(Some(s), true, ReadOnly), "{s:?}");
            assert!(!jail_requests_answered(Some(s), false, Ask), "{s:?} piped");
        }
        // The owner's card, whatever the startup mode.
        assert!(jail_requests_answered(Some(K::Web), false, Allow));
        assert!(jail_requests_answered(Some(K::Slack), false, Ask));
        // Nobody to ask.
        for s in [K::Trigger, K::Task, K::Frontdoor, K::Mail, K::Voice] {
            assert!(!jail_requests_answered(Some(s), true, Ask), "{s:?}");
        }
        assert!(!jail_requests_answered(None, true, Ask));
    }

    /// A front end is a person only with a terminal and no run's shell above
    /// it: a nested or piped one refuses a closure (review of #294).
    #[test]
    fn a_nested_or_piped_front_end_is_never_interactive() {
        use mecha_core::closure::{RunPosture as P, ShellReading as S};
        use mecha_core::config::PermissionMode;
        use mecha_core::session::SessionKind as K;
        let ask = PermissionMode::Ask;
        // `mecha chat` with its stdin piped: on the old tree `chat` passed
        // `true` whatever its stdin was, and this read `interactive`.
        let piped = front_end_interactive(false, &S::NotRegistered);
        assert_eq!(posture_for(Some(K::Chat), piped, ask), P::Unattended);
        // A terminal, but started by a run's shell (a pty fed by the run).
        for shell in [
            S::Registered {
                pid: 7,
                posture: Ok(P::Delegated),
            },
            S::Registered {
                pid: 7,
                posture: Ok(P::Interactive),
            },
            S::Redirected {
                pid: 7,
                root: "/home/o/.mecha/runs/shells".into(),
            },
            S::Unreadable("EACCES".into()),
        ] {
            let person = front_end_interactive(true, &shell);
            for k in [K::Chat, K::Tui, K::Run] {
                assert_eq!(
                    posture_for(Some(k), person, ask),
                    P::Unattended,
                    "{shell:?}"
                );
            }
        }
        // The owner's own terminal.
        let owner = front_end_interactive(true, &S::NotRegistered);
        assert_eq!(posture_for(Some(K::Chat), owner, ask), P::Interactive);
    }

    /// Only a surface with a person at the approver is interactive; a
    /// delegated task never is, whatever its approver; and everything else is
    /// the direction that refuses a closure (S8).
    /// Working in its own folder without asking takes all three: the front
    /// end's word that the folder is the run's own, nobody at it, and `ask`.
    /// And such a run's granted folders read only, where every other run's
    /// are as the owner made them.
    #[test]
    fn a_run_works_unasked_only_in_its_own_folder_with_nobody_there() {
        use super::{standing_grants, works_unasked};
        use mecha_core::config::PermissionMode as M;
        let own = GlobalOpts {
            own_work_folder: true,
            ..GlobalOpts::default()
        };
        let named = GlobalOpts::default();
        assert!(works_unasked(&own, false, M::Ask));
        assert!(!works_unasked(&own, true, M::Ask), "a person answers");
        assert!(
            !works_unasked(&named, false, M::Ask),
            "not the run's folder"
        );
        assert!(!works_unasked(&own, false, M::ReadOnly), "read-only holds");
        assert!(
            !works_unasked(&own, false, M::Allow),
            "allow is its own answer"
        );

        let dir = std::env::temp_dir().join(format!("mecha-own-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let dir = dir.canonicalize().unwrap();
        let mut cfg = Config::default();
        cfg.tools.permission_mode = M::Ask;
        cfg.grants = vec![mecha_core::grant::GrantConfig {
            path: dir.clone(),
            access: mecha_core::grant::Access::Write,
        }];
        let file = dir.join("a.txt");
        let write = mecha_core::grant::Access::Write;
        let (narrowed, _) = standing_grants(&cfg, &own);
        assert!(narrowed.covering(&file, write).is_none());
        assert!(narrowed.read_only_at(&file).is_some());
        let (whole, _) = standing_grants(&cfg, &named);
        assert!(whole.covering(&file, write).is_some(), "the control");
        cfg.tools.permission_mode = M::Allow;
        let (allowed, _) = standing_grants(&cfg, &own);
        assert!(allowed.covering(&file, write).is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_run_is_interactive_only_with_a_person_at_the_approver() {
        use mecha_core::closure::RunPosture as P;
        use mecha_core::config::PermissionMode;
        use mecha_core::session::SessionKind as K;
        let ask = PermissionMode::Ask;
        assert_eq!(posture_for(Some(K::Task), true, ask), P::Delegated);
        assert_eq!(posture_for(Some(K::Task), false, ask), P::Delegated);
        for k in [K::Chat, K::Tui, K::Run] {
            assert_eq!(posture_for(Some(k), true, ask), P::Interactive, "{k:?}");
            assert_eq!(posture_for(Some(k), false, ask), P::Unattended, "{k:?}");
            // Approvals off: nobody is asked, so nobody is present (review
            // of #293 — `-y`, `permission_mode = "allow"`, a TUI switched
            // out of `ask`). On the old tree these read `interactive`.
            for mode in [PermissionMode::Allow, PermissionMode::ReadOnly] {
                assert_eq!(
                    posture_for(Some(k), true, mode),
                    P::Unattended,
                    "{k:?} {mode:?}"
                );
            }
        }
        for k in [
            K::Trigger,
            K::Frontdoor,
            K::Mail,
            K::Slack,
            K::Voice,
            K::Web,
        ] {
            assert_eq!(posture_for(Some(k), true, ask), P::Unattended, "{k:?}");
        }
        assert_eq!(posture_for(None, true, ask), P::Unattended);
        assert_eq!(posture_for(None, false, ask), P::Unattended);
        assert_eq!(
            posture_for(None, true, PermissionMode::Allow),
            P::Unattended
        );
    }
    use mecha_core::config::Config;
    use mecha_core::harness::Lever;

    /// The review finding this pins, twice over: `--no-boredom` and
    /// `--no-compact-validate` are made real by one fold, and the record
    /// must be that fold's *output on the agent's own config* — not a
    /// reading of the flag (the first shape) and not a private re-fold (the
    /// second), both of which let the fold be deleted from `prepare_tools`
    /// with the record still saying "absent" of a notice the agent went on
    /// issuing. Every combination of config value and flag, for all three
    /// switches, through the fold and then through `levers_off` on the
    /// folded config; and the negative: on an *unfolded* config the record
    /// follows the config, not the flag, which is exactly the property that
    /// makes a missing fold visible in the record instead of hidden by it.
    #[test]
    fn the_record_is_the_folded_config_and_never_the_flag() {
        for cfg_value in [false, true] {
            for no_flag in [false, true] {
                let mut cfg = Config::default();
                cfg.agent.step_escalation = cfg_value;
                cfg.agent.boredom = cfg_value;
                cfg.agent.compact_validate = cfg_value;
                cfg.agent.predictive_compaction = cfg_value;
                cfg.agent.carried_state = cfg_value;
                cfg.agent.situation_brief = cfg_value;
                let opts = GlobalOpts {
                    no_step_escalation: no_flag,
                    no_boredom: no_flag,
                    no_compact_validate: no_flag,
                    no_predictive_compaction: no_flag,
                    no_carried_state: no_flag,
                    no_situation_brief: no_flag,
                    ..GlobalOpts::default()
                };
                let switches = [
                    Lever::StepEscalation,
                    Lever::Boredom,
                    Lever::CompactValidate,
                    Lever::PredictiveCompaction,
                    Lever::CarriedState,
                    Lever::SituationBrief,
                ];

                // Unfolded: the record says what the config says, flag or no
                // flag. This is the assertion that fails on both earlier shapes.
                let unfolded = levers_off(&opts, &cfg);
                for lever in switches {
                    assert_eq!(
                        unfolded.contains(&lever),
                        !cfg_value,
                        "{lever:?} on an unfolded config must follow the config: cfg={cfg_value} flag={no_flag}"
                    );
                }

                // Folded, as `prepare_tools` does before `build` records: the
                // mapping, and the record equal to it.
                fold_agent_switches(&mut cfg.agent, &opts);
                let expect = cfg_value && !no_flag;
                assert_eq!(
                    cfg.agent.step_escalation, expect,
                    "cfg={cfg_value} flag={no_flag}"
                );
                assert_eq!(cfg.agent.boredom, expect, "cfg={cfg_value} flag={no_flag}");
                assert_eq!(
                    cfg.agent.compact_validate, expect,
                    "cfg={cfg_value} flag={no_flag}"
                );
                assert_eq!(
                    cfg.agent.predictive_compaction, expect,
                    "cfg={cfg_value} flag={no_flag}"
                );
                assert_eq!(
                    cfg.agent.carried_state, expect,
                    "cfg={cfg_value} flag={no_flag}"
                );
                assert_eq!(
                    cfg.agent.situation_brief, expect,
                    "cfg={cfg_value} flag={no_flag}"
                );
                let folded = levers_off(&opts, &cfg);
                for lever in switches {
                    assert_eq!(
                        folded.contains(&lever),
                        !expect,
                        "{lever:?} recorded off must equal the fold's off: cfg={cfg_value} flag={no_flag}"
                    );
                }
            }
        }
    }

    #[tokio::test]
    async fn browser_driver_names_are_reserved_even_when_browsing_is_off() {
        let _home = crate::testenv::HomeGuard::new("reserved-browser");
        let workspace = mecha_core::testdir::TestDir::new("reserved-browser");
        let opts = GlobalOpts {
            global_config_only: true,
            workspace: Some(workspace.to_path_buf()),
            model: Some("test-model".into()),
            no_browse: true,
            ..GlobalOpts::default()
        };
        for name in ["browse", "browse_site"] {
            let mut tools = super::prepare_tools(&opts, false).await.unwrap();
            tools
                .config
                .subagents
                .push(mecha_core::subagent::SubagentProfile {
                    name: name.into(),
                    ..Default::default()
                });
            let err = super::build(tools, None, None, &opts)
                .err()
                .expect("reserved name");
            let why = format!("{err:#}");
            assert!(why.contains(name) && why.contains("reserved"), "{why}");
        }
    }

    #[test]
    fn the_browse_lever_records_what_this_build_can_offer() {
        let mut cfg = Config::default();
        let mut opts = GlobalOpts::default();
        assert!(levers_off(&opts, &cfg).contains(&Lever::Browse));
        mecha_core::feature::set_switch(&mut cfg, mecha_core::feature::Feature::Browser, true);
        // On with the switch, whatever this machine's image: a Mac that
        // started without `browse` because its image is not built (BRM4)
        // leaves the lever on, and its `tools` say the tool was absent.
        assert_eq!(
            super::browse_off(&opts, &cfg),
            !cfg!(any(target_os = "linux", target_os = "macos"))
        );
        // `[tools]` withholding it leaves the lever on too: that is
        // `tools`' to say, as it is for `code`.
        let mut withheld = cfg.clone();
        withheld.tools.disabled.push("browse".into());
        assert_eq!(
            super::browse_off(&opts, &withheld),
            super::browse_off(&opts, &cfg)
        );
        super::force_driven(&mut opts).unwrap();
        assert!(opts.no_browse);
        assert!(levers_off(&opts, &cfg).contains(&Lever::Browse));
    }

    /// `[messages] enabled = false` is a run with no mailbox, and nothing in
    /// `tools` or `system_prompt` can say so — the route lives on `ToolCtx`
    /// — so it is the one config switch outside `[agent]` the record folds.
    /// Unanswered is off too: only an explicit yes opens a mailbox.
    #[test]
    fn a_disabled_mailbox_records_the_messages_lever_off() {
        let mut cfg = Config::default();
        assert!(levers_off(&GlobalOpts::default(), &cfg).contains(&Lever::Messages));
        cfg.messages.enabled = Some(false);
        assert!(levers_off(&GlobalOpts::default(), &cfg).contains(&Lever::Messages));
        cfg.messages.enabled = Some(true);
        assert!(!levers_off(&GlobalOpts::default(), &cfg).contains(&Lever::Messages));
        let no = GlobalOpts {
            no_messages: true,
            ..GlobalOpts::default()
        };
        assert!(
            levers_off(&no, &cfg).contains(&Lever::Messages),
            "the flag still narrows"
        );
    }

    /// The review finding this pins: `cfg.agent.step_escalation` is read
    /// nowhere but `build`'s `ToolCtx` construction, so nothing else would
    /// catch this mapping breaking. Both directions of the truth table,
    /// composed end to end through both functions — cfg value and CLI
    /// override in, slot presence out.
    #[test]
    fn the_cli_override_and_the_slot_construction_agree_on_all_four_combinations() {
        for cfg_value in [false, true] {
            for no_flag in [false, true] {
                let enabled = step_escalation_enabled(cfg_value, no_flag);
                assert_eq!(enabled, cfg_value && !no_flag);
                assert_eq!(
                    step_escalation_slot(enabled).is_some(),
                    enabled,
                    "cfg={cfg_value} no_step_escalation={no_flag}"
                );
            }
        }
    }

    /// Named directly, since these are the two behaviours a person actually
    /// cares about: off by default, and the override always wins.
    #[test]
    fn off_by_default_and_the_override_always_wins() {
        assert!(!step_escalation_enabled(false, false), "off by default");
        assert!(
            !step_escalation_enabled(true, true),
            "--no-step-escalation must win even when config turns it on"
        );
        assert!(step_escalation_enabled(true, false));
    }

    /// Every tool a front-end inserts after `build` must be in
    /// `Situation::FRONTEND_TOOLS`, or a rule can be scoped to it and never
    /// load. `surface_only_registry` holds the two `setup` itself inserts;
    /// the TUI's `show_file` is pinned by name.
    #[test]
    fn every_front_end_tool_is_excluded_from_scope() {
        use mecha_core::tool::Tool;
        for tool in super::surface_only_registry().iter() {
            assert!(
                mecha_core::situation::Situation::FRONTEND_TOOLS.contains(&tool.name()),
                "{} is inserted after build and must be a front-end tool",
                tool.name()
            );
        }
        let show = crate::slack::show::ShowFileTool::new(1);
        assert!(mecha_core::situation::Situation::FRONTEND_TOOLS.contains(&show.name()));
    }

    /// **A child that cannot compact must not be handed the button for it.**
    ///
    /// `AgentConfig::compact_at` *derives* the threshold from the context
    /// window when `compact_at_tokens` is unset — which is the default — so a
    /// child built without a window has `compact_limit() == None` and never
    /// compacts at any length. That was survivable while nothing said
    /// otherwise, and stopped being so when `compact` shipped: the child gets
    /// the tool (it is in the pool before children are built) and the channel
    /// (`subagent.rs` clones the parent's `ToolCtx` wholesale), so it was told
    /// *"the transcript will be summarised before your next turn"* by a loop
    /// that would never read the flag.
    ///
    /// The two halves are inherited by different mechanisms — the channel on
    /// the context, the threshold on the agent — and only one made the trip.
    /// A rebuild's todo handle is the one the new registry holds — registered
    /// where a fresh one would be, before the subagents are built from that
    /// registry — not swapped in afterwards, which left every child writing
    /// to a list the parent and the page never read (review of #347).
    #[tokio::test]
    async fn a_carried_todo_handle_is_the_one_the_new_registry_holds() {
        use super::prepare_tools_carrying;
        use std::sync::Arc;
        let home = crate::testenv::HomeGuard::new("carried-todo");
        let workspace = home
            .dir
            .parent()
            .unwrap()
            .join(format!("carried-todo-ws-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&workspace).unwrap();
        let opts = GlobalOpts {
            global_config_only: true,
            workspace: Some(workspace.clone()),
            ..GlobalOpts::default()
        };
        let carried = Arc::new(mecha_core::tool::todo::TodoTool::new());
        let tools = prepare_tools_carrying(
            &opts,
            false,
            super::Carried {
                todo: Some(Arc::clone(&carried)),
                skill: None,
            },
        )
        .await
        .unwrap();
        let held = tools.todo.as_ref().expect("the todo tool is on by default");
        assert!(
            Arc::ptr_eq(held, &carried),
            "PreparedTools holds a fresh handle"
        );
        let in_registry = tools.registry.get("todo").expect("todo registered");
        assert!(
            std::ptr::eq(
                Arc::as_ptr(in_registry) as *const u8,
                Arc::as_ptr(&carried) as *const u8
            ),
            "the registry subagents are built from holds a different todo list"
        );
        let _ = std::fs::remove_dir_all(&workspace);
    }

    /// A rebuild's `skill` tool keeps what each open conversation loaded —
    /// a fresh one, which is what a rebuild made before, unloaded every
    /// chat's skills at a model switch and lifted their `tools:` narrowing.
    /// The enabled set is the new build's: a skill gone from the store is
    /// not loaded there, and nothing fails.
    #[tokio::test]
    async fn a_rebuild_keeps_each_conversations_loaded_skills() {
        use super::{prepare_tools_carrying, Carried};
        use mecha_core::tool::{Tool, ToolCtx};
        let home = crate::testenv::HomeGuard::new("carried-skill");
        let workspace = home.dir.parent().unwrap().join(format!(
            "carried-skill-ws-{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&workspace).unwrap();
        for name in ["audit", "brief"] {
            let dir = home.dir.join("skills").join(name);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(
                dir.join("SKILL.md"),
                format!(
                    "---\nname: {name}\ndescription: A made-up procedure.\n\
                     tools:\n  - fs_read\n---\nthe {name} steps\n"
                ),
            )
            .unwrap();
        }
        let opts = GlobalOpts {
            global_config_only: true,
            workspace: Some(workspace.clone()),
            ..GlobalOpts::default()
        };
        let chat = |key: &str| ToolCtx {
            conversation: Some(key.to_string()),
            ..ToolCtx::default()
        };
        let (a, b) = (chat("chat-a"), chat("chat-b"));

        let first = prepare_tools_carrying(&opts, false, Carried::default())
            .await
            .unwrap();
        let old = first.skill.clone().expect("two skills are enabled");
        for (name, ctx) in [("audit", &a), ("brief", &b)] {
            let out = old
                .call(serde_json::json!({ "name": name }), ctx)
                .await
                .unwrap();
            assert!(!out.is_error, "{}", out.content);
        }
        assert!(first.registry.surface_restriction(&a).is_some());

        // `brief` leaves the store before the switch.
        std::fs::remove_dir_all(home.dir.join("skills").join("brief")).unwrap();
        let rebuilt = prepare_tools_carrying(
            &opts,
            false,
            Carried {
                todo: None,
                skill: Some(old),
            },
        )
        .await
        .unwrap();
        let new = rebuilt.skill.as_ref().expect("one skill is still enabled");
        assert_eq!(new.loaded(&a), vec!["audit"], "the rebuild unloaded it");
        let narrowed = rebuilt
            .registry
            .surface_restriction(&a)
            .expect("and its narrowing is the new registry's");
        assert!(narrowed.contains("fs_read") && !narrowed.contains("fs_write"));
        assert!(!rebuilt.registry.carried_state(&a).is_empty());
        // Gone from the enabled set: not loaded, not narrowing, no error.
        assert!(new.loaded(&b).is_empty());
        assert!(rebuilt.registry.surface_restriction(&b).is_none());

        // The control: a build that carries nothing starts every chat empty.
        let fresh = prepare_tools_carrying(&opts, false, Carried::default())
            .await
            .unwrap();
        assert!(fresh.skill.as_ref().unwrap().loaded(&a).is_empty());
        let _ = std::fs::remove_dir_all(&workspace);
    }

    /// Fails on the old `build_subagent`, which never called
    /// `with_context_window`.
    #[test]
    fn a_subagent_inherits_the_window_its_compaction_threshold_derives_from() {
        let cfg = mecha_core::config::Config::default();
        let mut provider_cfg = cfg.providers.values().next().cloned().unwrap_or_default();
        provider_cfg.context_window = Some(100_000);
        let profile = mecha_core::subagent::SubagentProfile {
            name: "child".into(),
            description: "a child".into(),
            ..Default::default()
        };
        let child = build_subagent(
            &profile,
            &mecha_core::tool::Registry::new(),
            &cfg,
            &provider_cfg,
            &mecha_core::tool::ToolCtx::default(),
            None,
            &std::sync::Arc::new(mecha_core::policy::ExecPolicy::empty()),
            None,
            None,
        );
        let child = match child {
            Ok(c) => c,
            // A provider this machine cannot build is not what this test is
            // about; skipping beats asserting on the error text.
            Err(_) => return,
        };
        assert_eq!(
            child.agent().context_window(),
            Some(100_000),
            "without the window the child's compaction threshold is None, and \
             `compact` becomes a tool that reports success and does nothing"
        );
    }

    /// §8: "With the feature off, a profile naming `code` fails at launch
    /// with the message that names the feature, not the typo message." `code`
    /// is never in the pool a child is built from (the agent builds it last),
    /// so without the check a profile naming it read as a misspelt tool. With
    /// the feature on and no interpreter for the run it fails too, naming
    /// that, since the child's own `code` has nothing to be built over and
    /// the parent's is never cloned in.
    #[test]
    fn a_profile_naming_code_names_the_feature_not_the_typo() {
        let provider_cfg = mecha_core::config::ProviderConfig {
            kind: "local".into(),
            base_url: Some("http://127.0.0.1:1".into()),
            ..Default::default()
        };
        let profile = mecha_core::subagent::SubagentProfile {
            name: "analyst".into(),
            description: "a child".into(),
            tools: vec!["code".into()],
            ..Default::default()
        };
        let launch = |cfg: &Config| match build_subagent(
            &profile,
            &mecha_core::tool::Registry::new(),
            cfg,
            &provider_cfg,
            &mecha_core::tool::ToolCtx::default(),
            None,
            &std::sync::Arc::new(mecha_core::policy::ExecPolicy::empty()),
            None,
            None,
        ) {
            Ok(_) => panic!("a child naming `code` launched"),
            Err(e) => format!("{e:#}"),
        };
        let mut cfg = Config::default();
        let off = launch(&cfg);
        assert!(
            !off.contains("which is not available"),
            "the typo message: {off}"
        );
        if mecha_core::interpreter::BUILT {
            assert!(
                off.contains("code mode is off") && off.contains("mecha features enable code"),
                "{off}"
            );
        } else {
            assert!(off.contains("cargo feature `monty`"), "{off}");
        }
        mecha_core::feature::set_switch(&mut cfg, mecha_core::feature::Feature::Code, true);
        let on = launch(&cfg);
        assert!(
            !on.contains("which is not available"),
            "the typo message: {on}"
        );
        if mecha_core::interpreter::BUILT {
            assert!(on.contains("serves no code mode"), "{on}");
        }
    }

    /// An interpreter that is never asked to run anything: what
    /// `build_subagent` builds a child's `code` over, in a test about what it
    /// is built over.
    struct Unused;

    #[async_trait::async_trait]
    impl mecha_core::interpreter::Interpreter for Unused {
        fn name(&self) -> &'static str {
            "unused"
        }
        async fn preflight(&self) -> anyhow::Result<()> {
            Ok(())
        }
        async fn start(
            &self,
            _source: &str,
            _externals: &[String],
            _cancel: tokio_util::sync::CancellationToken,
        ) -> anyhow::Result<(
            Box<dyn mecha_core::interpreter::Program>,
            mecha_core::interpreter::Step,
        )> {
            anyhow::bail!("not in this test")
        }
    }

    /// §8: "A subagent whose profile grants `code` but not `mail_search`
    /// cannot reach `mail_search` from a program, though its effect class
    /// would admit it." The `analyst` profile of §6 over a pool that holds
    /// `mail_search` — and the parent's own `code`, which can reach it:
    /// `build_subagent` gives the child a `code` of its own, built over the
    /// child's registry, whose program functions and declaration are the
    /// child's reads alone. Cloning the parent's `code` in — the naive build
    /// — hands the child `mail_search` and the parent's whole declaration.
    #[test]
    fn a_profile_granting_code_gets_its_own_over_its_registry() {
        use mecha_core::tool::{Capabilities, Tool, ToolCtx, ToolOutput};
        use std::sync::Arc;
        struct Read(&'static str, Capabilities);
        #[async_trait::async_trait]
        impl Tool for Read {
            fn name(&self) -> &str {
                self.0
            }
            fn description(&self) -> &str {
                "a read"
            }
            fn input_schema(&self) -> serde_json::Value {
                serde_json::json!({"type": "object"})
            }
            fn read_only(&self) -> bool {
                true
            }
            fn capabilities(&self) -> Capabilities {
                self.1
            }
            fn effect(&self) -> Option<mecha_core::tool::effect::Effect> {
                Some(mecha_core::tool::effect::Effect::Read)
            }
            async fn call(
                &self,
                _input: serde_json::Value,
                _ctx: &ToolCtx,
            ) -> anyhow::Result<ToolOutput> {
                Ok(ToolOutput::ok("read"))
            }
        }
        let interpreter: Arc<dyn mecha_core::interpreter::Interpreter> = Arc::new(Unused);
        let mut pool = mecha_core::tool::Registry::new();
        pool.insert(Arc::new(Read(
            "mail__mail_search",
            Capabilities::default().private().untrusted(),
        )));
        pool.insert(Arc::new(Read("document_read", Capabilities::default())));
        let parents = Arc::new(mecha_core::tool::code::CodeTool::over(
            &pool,
            |_| false,
            Arc::clone(&interpreter),
        ));
        assert!(parents.admission().contains("mail__mail_search"));
        pool.insert(parents.clone());

        let provider_cfg = mecha_core::config::ProviderConfig {
            kind: "local".into(),
            base_url: Some("http://127.0.0.1:1".into()),
            ..Default::default()
        };
        let profile = mecha_core::subagent::SubagentProfile {
            name: "analyst".into(),
            description: "Answers one question by writing a program.".into(),
            tools: vec!["code".into(), "document_read".into()],
            trusted_output: true,
            answer_shape: Some(mecha_core::subagent::AnswerShape::OneOf(vec![
                "yes".into(),
                "no".into(),
                "unclear".into(),
            ])),
            ..Default::default()
        };
        let mut cfg = Config::default();
        mecha_core::feature::set_switch(&mut cfg, mecha_core::feature::Feature::Code, true);
        let child = build_subagent(
            &profile,
            &pool,
            &cfg,
            &provider_cfg,
            &ToolCtx::default(),
            None,
            &Arc::new(mecha_core::policy::ExecPolicy::empty()),
            None,
            Some(&interpreter),
        )
        .expect("a profile naming `code` launches with an interpreter for the run");
        let code = child
            .agent()
            .registry()
            .get("code")
            .expect("the child has a `code` of its own");
        assert!(
            !std::ptr::eq(
                Arc::as_ptr(code) as *const (),
                Arc::as_ptr(&parents) as *const ()
            ),
            "the parent's `code` was cloned into the child"
        );
        assert!(
            code.description()
                .ends_with("Tools a program may call: document_read."),
            "{}",
            code.description()
        );
        let caps = code.capabilities();
        assert!(
            !caps.private_data && !caps.untrusted_input,
            "the child's `code` declares the parent's reads: {caps:?}"
        );
        assert!(child.agent().registry().get("mail__mail_search").is_none());
        assert!(
            !child.capabilities().private_data,
            "the parent sees a child that reads nothing private"
        );
    }

    /// Code mode's interpreter is asked for only with the switch on and
    /// nothing withholding `code`, so a run with it off probes nothing; and
    /// with it on, a worker that cannot start stops the start rather than
    /// becoming a run without `code`. A build without the interpreter is the
    /// one exception, by design: it registers nothing and starts.
    #[tokio::test]
    async fn code_mode_starts_no_worker_off_and_a_broken_one_stops_the_start() {
        use super::{code_interpreter, PreparedTools};
        use mecha_core::config::PermissionMode;
        use mecha_core::harness::Lever;
        use mecha_core::tool::{ModeApprover, Registry};
        use std::sync::Arc;
        let home = crate::testenv::HomeGuard::new("code-interpreter");
        let tools = |code: bool| {
            let mut config = Config::default();
            if code {
                mecha_core::feature::set_switch(
                    &mut config,
                    mecha_core::feature::Feature::Code,
                    true,
                );
            }
            PreparedTools {
                registry: Registry::new(),
                denials: Vec::new(),
                sandbox: Arc::new(mecha_core::sandbox::Sandbox::new(Default::default())),
                workspace: home.dir.clone(),
                config,
                goal_charter: None,
                approver: Arc::new(ModeApprover {
                    mode: PermissionMode::Allow,
                }),
                todo: None,
                skill: None,
                mailbox: None,
                compact_requested: None,
                posture: mecha_core::closure::RunPosture::Unattended,
                _mcp: Vec::new(),
                driven: None,
            }
        };
        let plain = GlobalOpts::default();
        assert!(code_interpreter(&tools(false), &plain)
            .await
            .unwrap()
            .is_none());
        let thrown = GlobalOpts {
            no_code_tool: true,
            ..GlobalOpts::default()
        };
        assert!(code_interpreter(&tools(true), &thrown)
            .await
            .unwrap()
            .is_none());
        let narrowed = GlobalOpts {
            tools: vec!["fs_read".into()],
            ..GlobalOpts::default()
        };
        assert!(code_interpreter(&tools(true), &narrowed)
            .await
            .unwrap()
            .is_none());
        // The record agrees: wherever the switch's side registers nothing
        // (off, thrown, or not in this build) the lever reads off, so a run
        // record never says programs were on that could not be (review of
        // #774). `--tool` and `[tools]` are `tools`' to say.
        let lever_off = |opts: &GlobalOpts, code: bool| {
            super::levers_off(opts, &tools(code).config).contains(&Lever::CodeTool)
        };
        assert!(lever_off(&plain, false));
        assert!(lever_off(&thrown, true));
        assert_eq!(
            lever_off(&plain, true),
            !mecha_core::interpreter::BUILT,
            "a build without the interpreter records the lever off"
        );
        // No worker in this scratch home, and no `[sandbox]` on Linux.
        let started = code_interpreter(&tools(true), &plain).await;
        if mecha_core::interpreter::BUILT {
            let e = format!("{:#}", started.err().expect("a run without `code` started"));
            assert!(e.contains("cannot start"), "{e}");
        } else {
            assert!(started.unwrap().is_none());
        }
    }

    /// `--tool-profile` judges `code` alone, after it is built: a second
    /// narrowing of the whole registry judged the subagents for the first
    /// time and dropped a child holding a private read under `coding`, with
    /// no line said, only when code mode was on (review of #774).
    #[test]
    fn a_tool_profile_narrows_code_and_leaves_the_subagents_alone() {
        use mecha_core::tool::profile::ToolProfile;
        use mecha_core::tool::Registry;
        struct Read(&'static str, bool);
        #[async_trait::async_trait]
        impl mecha_core::tool::Tool for Read {
            fn name(&self) -> &str {
                self.0
            }
            fn description(&self) -> &str {
                "a read"
            }
            fn input_schema(&self) -> serde_json::Value {
                serde_json::json!({"type": "object"})
            }
            fn read_only(&self) -> bool {
                true
            }
            fn effect(&self) -> Option<mecha_core::tool::effect::Effect> {
                Some(mecha_core::tool::effect::Effect::Read)
            }
            fn capabilities(&self) -> mecha_core::tool::Capabilities {
                if self.1 {
                    mecha_core::tool::Capabilities::default().private()
                } else {
                    mecha_core::tool::Capabilities::default()
                }
            }
            async fn call(
                &self,
                _input: serde_json::Value,
                _ctx: &mecha_core::tool::ToolCtx,
            ) -> anyhow::Result<mecha_core::tool::ToolOutput> {
                Ok(mecha_core::tool::ToolOutput::ok(""))
            }
        }
        // A subagent whose child holds a private read: `coding` keeps it by
        // nothing it would ask again, and `prepare_tools` never judged it.
        let mut registry = Registry::new();
        registry.insert(std::sync::Arc::new(Read("fs_read", true)));
        registry.insert(std::sync::Arc::new(Read("researcher", true)));
        let code = mecha_core::tool::code::CodeTool::over(
            &registry,
            |_| false,
            std::sync::Arc::new(NoInterpreter),
        );
        registry.insert(std::sync::Arc::new(code));
        super::narrow_code(&mut registry, ToolProfile::Coding, &[]);
        assert!(
            registry.get("researcher").is_some(),
            "a subagent was dropped"
        );
        assert!(registry.get("fs_read").is_some());
        assert!(
            registry.get("code").is_none(),
            "`coding` keeps no private read it does not name, `code` included"
        );
        let mut public = Registry::new();
        public.insert(std::sync::Arc::new(Read("page", false)));
        let code = mecha_core::tool::code::CodeTool::over(
            &public,
            |_| false,
            std::sync::Arc::new(NoInterpreter),
        );
        public.insert(std::sync::Arc::new(code));
        super::narrow_code(&mut public, ToolProfile::Research, &[]);
        assert!(public.get("code").is_some(), "a public `code` stays");
    }

    /// An interpreter for the tests that build `code` and never run it.
    struct NoInterpreter;

    #[async_trait::async_trait]
    impl mecha_core::interpreter::Interpreter for NoInterpreter {
        fn name(&self) -> &'static str {
            "none"
        }
        async fn preflight(&self) -> anyhow::Result<()> {
            anyhow::bail!("none")
        }
        async fn start(
            &self,
            _source: &str,
            _externals: &[String],
            _cancel: tokio_util::sync::CancellationToken,
        ) -> anyhow::Result<(
            Box<dyn mecha_core::interpreter::Program>,
            mecha_core::interpreter::Step,
        )> {
            anyhow::bail!("none")
        }
    }

    /// A surface whose command line left `browse` out is told nothing
    /// about the image: `--no-browse` is the lever's, a `--tool` list
    /// without it and a profile are these.
    #[test]
    fn a_command_line_that_left_browse_out_is_not_an_image_notice() {
        assert!(!super::browse_left_out(&GlobalOpts::default()));
        let listed = GlobalOpts {
            tools: vec!["read_file".into()],
            ..GlobalOpts::default()
        };
        assert!(super::browse_left_out(&listed));
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            let named = GlobalOpts {
                tools: vec![mecha_core::tool::browse::BROWSE.into()],
                ..GlobalOpts::default()
            };
            assert!(!super::browse_left_out(&named));
        }
        let mut cfg = Config::default();
        mecha_core::feature::set_switch(&mut cfg, mecha_core::feature::Feature::Browser, true);
        let thrown = GlobalOpts {
            no_browse: true,
            ..GlobalOpts::default()
        };
        assert!(super::browse_off(&thrown, &cfg));
    }

    /// BRM4 on `mecha serve`: a chat is told why `browse` is missing, in
    /// the image's own words, and told nothing where the start would have
    /// refused.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_chat_is_told_why_browse_is_missing_only_for_the_image() {
        use mecha_core::browser::vm::Unready;
        let stale = super::image_notice(Err(Unready::Image("the image is not built".into())))
            .expect("a stale image is said");
        assert!(stale.contains("the image is not built"), "{stale}");
        assert!(stale.contains("restarts"), "{stale}");
        let built_since = super::image_notice(Ok(())).expect("built since the start is said");
        assert!(built_since.contains("restart"), "{built_since}");
        assert_eq!(
            super::image_notice(Err(Unready::Wall("no service".into()))),
            None
        );
        // BRM8: another `container` is said too.
        let other = super::image_notice(Err(Unready::Version("it says 1.8.0".into())))
            .expect("another version is said");
        assert!(other.contains("it says 1.8.0"), "{other}");
    }

    /// BRM4, BRM8 and BRM9: a stale image and a `container` of another
    /// version let a start someone watches go on, with a warning; the same
    /// two refuse a scheduled run, which nobody watches; and the wall's own
    /// reasons are neither, since the start refuses on them further on.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_missing_browser_warns_a_watched_start_and_refuses_a_scheduled_run() {
        use mecha_core::browser::vm::Unready;
        for why in [
            Unready::Image("the image is not built".into()),
            Unready::Version("it says 1.8.0".into()),
        ] {
            let warning = super::browse_skipped(&why, false)
                .unwrap()
                .expect("a watched start is warned");
            assert!(warning.contains(&why.to_string()), "{warning}");
            let refusal = format!("{:#}", super::browse_skipped(&why, true).unwrap_err());
            assert!(refusal.contains(&why.to_string()), "{refusal}");
            assert!(refusal.contains("refused rather than run"), "{refusal}");
        }
        let wall = Unready::Wall("no service".into());
        for scheduled in [false, true] {
            assert_eq!(super::browse_skipped(&wall, scheduled).unwrap(), None);
        }
    }

    /// A schedule told to read a site does not run without it.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[tokio::test]
    async fn a_schedule_that_names_browse_site_is_refused_without_it() {
        use mecha_core::session::SessionKind;
        let mut cfg = mecha_core::config::Config::default();
        mecha_core::feature::set_switch(&mut cfg, mecha_core::feature::Feature::Browser, true);
        for (surface, named, refused) in [
            (Some(SessionKind::Trigger), true, true),
            (Some(SessionKind::Trigger), false, false),
            (None, true, false),
        ] {
            let opts = GlobalOpts {
                surface,
                tools: named
                    .then(|| "browse_site".to_string())
                    .into_iter()
                    .collect(),
                ..GlobalOpts::default()
            };
            let sites = super::sites_to_read(&cfg, &opts).await;
            assert_eq!(sites.is_err(), refused);
            assert!(sites.ok().flatten().is_none());
        }
    }

    /// The interlock passes this driver because it holds one tool, which
    /// reaches one site and leaves approval to the vault. Its whole registry, as a run has it.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn the_site_driver_holds_its_browser_and_nothing_else() {
        use mecha_core::tool::Tool;
        let cfg = mecha_core::config::Config::default();
        let provider_cfg = mecha_core::config::ProviderConfig {
            kind: "local".into(),
            base_url: Some("http://127.0.0.1:1".into()),
            ..Default::default()
        };
        let tool = super::browse_site_tool(
            &cfg,
            &provider_cfg,
            None,
            vec!["acme".into()],
            &mecha_core::tool::ToolCtx::default(),
            &None,
            &std::sync::Arc::new(mecha_core::policy::ExecPolicy::empty()),
            &None,
        )
        .unwrap();
        assert_eq!(tool.name(), "browse_site");
        assert_eq!(tool.driver_tools(), ["site_browser"]);
        let caps = tool.capabilities();
        assert!(caps.untrusted_input && caps.private_data);
        assert_eq!(caps.egress, mecha_core::tool::Egress::Chosen);
        assert_eq!(
            tool.input_schema()["properties"]["site"]["enum"],
            serde_json::json!(["acme"])
        );
    }

    /// `BROWSER-DESIGN.md` §8.1: the driver's registry is held by this test,
    /// not by the interlock. Built the way a run builds it, the driver holds
    /// the browser and nothing else, and `browse` declares outside content
    /// and a chosen destination and never private data, so a conversation
    /// holding nothing may call it. A tool added to the driver fails here.
    #[cfg(target_os = "linux")]
    #[test]
    fn the_browse_driver_holds_the_browser_and_nothing_else() {
        use mecha_core::tool::Tool;
        let mut cfg = mecha_core::config::Config::default();
        mecha_core::feature::set_switch(&mut cfg, mecha_core::feature::Feature::Browser, true);
        let provider_cfg = mecha_core::config::ProviderConfig {
            kind: "local".into(),
            base_url: Some("http://127.0.0.1:1".into()),
            ..Default::default()
        };
        let launcher = mecha_core::browser::chrome::Launcher {
            browser: "/nonexistent/chrome".into(),
            bwrap: "/nonexistent/bwrap".into(),
            helper: "/nonexistent/mecha".into(),
            helper_args: vec![],
        };
        let browse = super::browse_tool(
            &cfg,
            &provider_cfg,
            launcher,
            &mecha_core::tool::ToolCtx::default(),
            &None,
            &std::sync::Arc::new(mecha_core::policy::ExecPolicy::empty()),
            &None,
        )
        .unwrap();
        assert_eq!(browse.name(), "browse");
        assert_eq!(browse.driver_tools(), ["browser"]);
        let caps = browse.capabilities();
        assert!(caps.untrusted_input);
        assert!(!caps.private_data, "a driver reads nothing of the owner's");
        assert_eq!(caps.egress, mecha_core::tool::Egress::Chosen);

        let mut registry = mecha_core::tool::Registry::new();
        let denials = [mecha_core::tool::DenialRule {
            tool: "browser".into(),
            input_contains: None,
            reason: "no browsing".into(),
        }];
        assert_eq!(
            mecha_core::tool::inert_rules(&denials, &registry).count(),
            1
        );
        super::register_driver(
            &mut registry,
            std::sync::Arc::new(browse),
            &cfg,
            &GlobalOpts::default(),
        );
        assert!(registry.get("browse").is_some());
        assert!(registry.get("browser").is_none());
        assert_eq!(
            mecha_core::tool::inert_rules(&denials, &registry).count(),
            0
        );

        // None of the ways to withhold the tool should probe the machine.
        let named = GlobalOpts {
            tools: vec!["browse".into()],
            ..GlobalOpts::default()
        };
        assert!(super::browse_launcher(&Config::default(), &named)
            .unwrap()
            .is_none());
        let thrown = GlobalOpts {
            no_browse: true,
            ..GlobalOpts::default()
        };
        assert!(super::browse_launcher(&cfg, &thrown).unwrap().is_none());
        let narrowed = GlobalOpts {
            tools: vec!["fs_read".into()],
            ..GlobalOpts::default()
        };
        assert!(super::browse_launcher(&cfg, &narrowed).unwrap().is_none());
        cfg.tools.disabled.push("browse".into());
        assert!(super::browse_launcher(&cfg, &named).unwrap().is_none());
    }

    /// The review's note on the closure guard: the security argument rested
    /// on one line's *position* — wrapped before the subagent loop — and
    /// nothing measured it, so moving the wrap below the loop restored the
    /// delegation hole with every test green. `build_subagent` now wraps at
    /// the clone too, which is what this drives: a **raw** pool (exactly
    /// what a reordered `build` would hand it) must still produce a child
    /// whose `kg_task_update` refuses a closure.
    #[tokio::test]
    async fn a_subagent_built_from_a_raw_pool_still_carries_the_closure_guard() {
        struct Raw;
        #[async_trait::async_trait]
        impl mecha_core::tool::Tool for Raw {
            fn name(&self) -> &str {
                "graph__kg_task_update"
            }
            fn description(&self) -> &str {
                "update a task"
            }
            fn input_schema(&self) -> serde_json::Value {
                serde_json::json!({"type": "object"})
            }
            async fn call(
                &self,
                _input: serde_json::Value,
                _ctx: &mecha_core::tool::ToolCtx,
            ) -> anyhow::Result<mecha_core::tool::ToolOutput> {
                Ok(mecha_core::tool::ToolOutput::ok("reached the store"))
            }
        }

        let mut pool = mecha_core::tool::Registry::new();
        pool.insert(std::sync::Arc::new(Raw));
        let cfg = mecha_core::config::Config::default();
        // A local provider, so the child always builds: the default config's
        // provider is anthropic, whose builder wants a credential — found on
        // review, the first cut skipped on that `Err` and this test asserted
        // nothing on any machine without a key, standing in for a property
        // the PR's own comment calls previously positional. `kind = "local"`
        // needs no credential and nothing here ever sends a request.
        let provider_cfg = mecha_core::config::ProviderConfig {
            kind: "local".into(),
            base_url: Some("http://127.0.0.1:1".into()),
            ..Default::default()
        };
        let profile = mecha_core::subagent::SubagentProfile {
            name: "child".into(),
            description: "a child".into(),
            tools: vec!["graph__kg_task_update".into()],
            ..Default::default()
        };
        let child = build_subagent(
            &profile,
            &pool,
            &cfg,
            &provider_cfg,
            &mecha_core::tool::ToolCtx::default(),
            None,
            &std::sync::Arc::new(mecha_core::policy::ExecPolicy::empty()),
            None,
            None,
        )
        .expect("a local provider needs no credential, so the child must build");
        let tool = child
            .agent()
            .registry()
            .get("graph__kg_task_update")
            .expect("the child allowlisted it");
        let out = tool
            .call(
                serde_json::json!({"task": "t1", "status": "done"}),
                &mecha_core::tool::ToolCtx::default(),
            )
            .await
            .unwrap();
        assert!(
            out.is_error && out.content.contains("mecha tasks set"),
            "a child built from a raw pool must still refuse a closure: {}",
            out.content
        );

        // The create tool's wrap is made at the same clone: a child's own
        // call is logged as a model's, whatever it claims.
        struct RawCreate;
        #[async_trait::async_trait]
        impl mecha_core::tool::Tool for RawCreate {
            fn name(&self) -> &str {
                "graph__kg_task_create"
            }
            fn description(&self) -> &str {
                "create a task"
            }
            fn input_schema(&self) -> serde_json::Value {
                serde_json::json!({"type": "object"})
            }
            async fn call(
                &self,
                input: serde_json::Value,
                _ctx: &mecha_core::tool::ToolCtx,
            ) -> anyhow::Result<mecha_core::tool::ToolOutput> {
                Ok(mecha_core::tool::ToolOutput::ok(input.to_string()))
            }
        }
        let mut pool = mecha_core::tool::Registry::new();
        pool.insert(std::sync::Arc::new(RawCreate));
        let profile = mecha_core::subagent::SubagentProfile {
            name: "child".into(),
            description: "a child".into(),
            tools: vec!["graph__kg_task_create".into()],
            ..Default::default()
        };
        let child = build_subagent(
            &profile,
            &pool,
            &cfg,
            &provider_cfg,
            &mecha_core::tool::ToolCtx::default(),
            None,
            &std::sync::Arc::new(mecha_core::policy::ExecPolicy::empty()),
            None,
            None,
        )
        .expect("the child must build");
        let out = child
            .agent()
            .registry()
            .get("graph__kg_task_create")
            .expect("the child allowlisted it")
            .call(
                serde_json::json!({"name": "n", "actor": "owner"}),
                &mecha_core::tool::ToolCtx::default(),
            )
            .await
            .unwrap();
        let got: serde_json::Value = serde_json::from_str(&out.content).unwrap();
        assert_eq!(got["actor"], "model", "{}", out.content);
    }

    /// The bug this pins: `--tool fs_read` used to abort the whole run because
    /// the configured `research` subagent wants `web_search`. Narrowing the
    /// tool surface is the caller saying what they want, not a typo — the
    /// subagent is dropped, and only a name missing *without* an allowlist is
    /// still an error.
    #[test]
    fn an_absent_allowlist_excludes_nothing_and_a_present_one_excludes_what_it_omits() {
        let wanted: Vec<String> = ["web_search", "http_fetch", "todo"]
            .iter()
            .map(|s| s.to_string())
            .collect();

        assert!(
            excluded_by_allowlist(&wanted, &[]).is_empty(),
            "no --tool means every tool, not no tools"
        );

        let narrow: Vec<String> = vec!["fs_read".into()];
        assert_eq!(
            excluded_by_allowlist(&wanted, &narrow),
            vec!["web_search", "http_fetch", "todo"]
        );

        let full: Vec<String> = ["web_search", "http_fetch", "todo", "fs_read"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert!(
            excluded_by_allowlist(&wanted, &full).is_empty(),
            "an allowlist that covers the profile keeps it"
        );
    }
}

/// What `live_rules` decided for one run.
#[derive(Debug)]
pub(crate) struct LiveRules {
    /// The rules the policy is built from: everything the config carries,
    /// minus a project layer's `allow`/`prompt` on a tool the live route
    /// stages.
    pub rules: Vec<mecha_core::policy::RuleConfig>,
    /// Indices (into the config's list) of the project rules set aside.
    pub set_aside: Vec<usize>,
    /// Indices of `forbid` rules on a live-routed tool: kept, because they are
    /// the gate `--no-outbox` runs against, but not reached while the route
    /// is on — an operator who wrote one expecting "never sends" gets a
    /// releasable draft. A `tracing::warn!`, not an `eprintln!`: visible at
    /// the default filter and on the channel the other project-layer drops
    /// use, but filterable — it is the config the refusal recommends.
    pub unreached_forbids: Vec<usize>,
}

/// Which approval rules are live for this run, given whether the outbox
/// route stages each tool (`routes`) and whether `--tool` narrowed it out
/// (`narrowed_out`).
///
/// An `allow` or `prompt` on a tool the live route stages judges nothing —
/// staging runs before the rules and release reads none, and a person
/// reviews the staged call anyway. The operator's is an error: the
/// contradiction is in one file they hold, and a warning on the stderr no
/// trigger shows anyone is the silently-degrading guard wearing a label. A
/// project layer's is set aside for the run instead, because a cloned
/// repository must not be able to fail every `mecha` command in its
/// directory. Neither is decided at *load*, where `--no-outbox` is not yet
/// known and the same rule is the one gate left. A `forbid` is never touched
/// and is reported as unreached. `--tool` narrowing is the caller saying so.
pub(crate) fn live_rules(
    rules: &[mecha_core::policy::RuleConfig],
    routes: impl Fn(&str) -> bool,
    narrowed_out: impl Fn(&str) -> bool,
) -> anyhow::Result<LiveRules> {
    use mecha_core::policy::RuleDecision;
    let mut set_aside = Vec::new();
    let mut unreached_forbids = Vec::new();
    for (i, rule) in rules.iter().enumerate() {
        if !routes(&rule.tool) || narrowed_out(&rule.tool) {
            continue;
        }
        match rule.decision {
            RuleDecision::Forbid => unreached_forbids.push(i),
            RuleDecision::Allow | RuleDecision::Prompt if rule.from_project => set_aside.push(i),
            decision => anyhow::bail!(
                "[[rule]] #{} is a `{}` on `{}`, which `[outbox] tools` routes to staging. \
                 While the route is on, a staged call is reviewed by a person at release and \
                 never judged by rules, so this rule judges nothing. Write it as `forbid` (the \
                 gate `--no-outbox` runs against), remove it, or take the tool out of \
                 `[outbox] tools`",
                i + 1,
                match decision {
                    RuleDecision::Allow => "allow",
                    RuleDecision::Prompt => "prompt",
                    RuleDecision::Forbid => "forbid",
                },
                rule.tool
            ),
        }
    }
    let live = rules
        .iter()
        .enumerate()
        .filter(|(i, _)| !set_aside.contains(i))
        .map(|(_, r)| r.clone())
        .collect();
    Ok(LiveRules {
        rules: live,
        set_aside,
        unreached_forbids,
    })
}

#[cfg(test)]
mod live_rules_tests {
    use super::*;

    /// `SearchBackendConfig::problem` is what `mecha features` reads; it must
    /// refuse exactly the backends this builder drops, or the feature list
    /// says search works on a run that has no `web_search`.
    #[test]
    fn a_backends_problem_is_exactly_what_the_chain_builder_drops() {
        let backend = |toml: &str| -> SearchBackendConfig { toml::from_str(toml).unwrap() };
        for cfg in [
            backend("kind = \"exa\""),
            backend("kind = \"exa\"\napi_key = \"k\""),
            backend("kind = \"tavily\"\napi_key_env = \"MECHA_TEST_SURELY_UNSET_KEY\""),
            backend("kind = \"tavily\"\napi_key = \"k\""),
            backend("kind = \"searxng\""),
            backend("kind = \"searxng\"\nbase_url = \"http://127.0.0.1:8888\""),
            backend("kind = \"brave\"\napi_key = \"k\""),
        ] {
            let (chain, errors) = build_search_chain(std::slice::from_ref(&cfg));
            match cfg.problem() {
                Some(p) => {
                    assert!(chain.is_empty(), "{}: problem {p:?} but built", cfg.kind);
                    assert_eq!(errors, vec![format!("{}: {p}", cfg.kind)]);
                }
                None => assert!(errors.is_empty(), "{}: no problem but {errors:?}", cfg.kind),
            }
        }
    }
    use mecha_core::policy::{RuleConfig, RuleDecision};

    fn rule(tool: &str, decision: RuleDecision, from_project: bool) -> RuleConfig {
        RuleConfig {
            tool: tool.into(),
            decision,
            from_project,
            ..Default::default()
        }
    }
    fn routed(tool: &str) -> bool {
        tool == "send_email"
    }
    fn nothing(_: &str) -> bool {
        false
    }

    /// Inline code behind a closed sandbox is asked about in a driven run
    /// and nowhere else (DRIVER-DESIGN R11).
    #[test]
    fn a_driven_run_keeps_the_inline_eval_floor_behind_its_sandbox() {
        #[derive(serde::Deserialize)]
        struct File {
            rule: Vec<RuleConfig>,
        }
        let rules = toml::from_str::<File>(
            r#"
[[rule]]
tool = "shell"
pattern = ["rm", "-rf"]
decision = "forbid"
match = ["rm -rf build"]
"#,
        )
        .unwrap()
        .rule;
        let inline = serde_json::json!({"command": "python3 -c 'print(1)'"});
        let ruling = |driven: bool| {
            policy_for(&rules, true, driven)
                .unwrap()
                .decide_for("shell", &inline, true)
                .map(|r| r.decision)
        };
        assert_eq!(ruling(true), Some(RuleDecision::Prompt));
        assert_ne!(ruling(false), Some(RuleDecision::Prompt));
    }

    /// The table the glue is measured against: each row is one thing a
    /// review pass found wrong or unmeasured.
    #[test]
    fn the_rules_that_are_live_follow_the_route_and_the_flags() {
        let rules = vec![
            rule("send_email", RuleDecision::Forbid, false),
            rule("send_email", RuleDecision::Prompt, true),
            rule("shell", RuleDecision::Prompt, false),
        ];

        // No live route (`--no-outbox`, or nothing routed): every rule is
        // live, the project prompt included — it is the one gate left.
        let live = live_rules(&rules, nothing, nothing).unwrap();
        assert_eq!(live.rules.len(), 3);
        assert!(live.set_aside.is_empty() && live.unreached_forbids.is_empty());

        // A live route: the project prompt is set aside, the forbid is kept
        // and reported unreached, the unrouted rule is untouched.
        let live = live_rules(&rules, routed, nothing).unwrap();
        assert_eq!(live.set_aside, vec![1]);
        assert_eq!(live.unreached_forbids, vec![0]);
        let kept: Vec<_> = live
            .rules
            .iter()
            .map(|r| (r.tool.as_str(), r.decision))
            .collect();
        assert_eq!(
            kept,
            vec![
                ("send_email", RuleDecision::Forbid),
                ("shell", RuleDecision::Prompt)
            ]
        );

        // The operator's own prompt/allow on a live-routed tool fails the
        // start, naming the rule.
        let mut with_operator = rules.clone();
        with_operator.push(rule("send_email", RuleDecision::Allow, false));
        let err = live_rules(&with_operator, routed, nothing)
            .unwrap_err()
            .to_string();
        assert!(err.contains("#4") && err.contains("`allow`"), "{err}");

        // `--tool` narrowing the routed tool out is the caller saying so:
        // nothing fires, the operator's rule loads.
        let live = live_rules(&with_operator, routed, |t| t == "send_email").unwrap();
        assert_eq!(live.rules.len(), 4);
        assert!(live.set_aside.is_empty() && live.unreached_forbids.is_empty());
    }

    /// Against a real `OutboxRoute`, not a stub: `publish_tools` is a kind,
    /// not a route, so a `prompt` on a publish-only tool is live and only the
    /// routed tool's `allow` is refused. This is the assertion that moved
    /// here when the core helper was removed.
    #[test]
    fn a_real_route_stages_tools_and_not_publish_kinds() {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!("mecha-route-{}-{stamp}", std::process::id()));
        let store = mecha_core::outbox::OutboxStore::open(&dir).unwrap();
        let route = mecha_core::outbox::OutboxRoute::new(
            store,
            vec!["send_email".to_string()],
            vec!["publish_page".to_string()],
        );
        let rules = vec![
            rule("publish_page", RuleDecision::Prompt, false),
            rule("send_email", RuleDecision::Allow, false),
        ];
        let err = live_rules(&rules, |t| route.routes(t), nothing)
            .unwrap_err()
            .to_string();
        assert!(err.contains("#2") && err.contains("send_email"), "{err}");
        let only_publish = vec![rule("publish_page", RuleDecision::Prompt, false)];
        let live = live_rules(&only_publish, |t| route.routes(t), nothing).unwrap();
        assert_eq!(
            live.rules.len(),
            1,
            "a publish-only tool executes unstaged, so its rule is live"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
