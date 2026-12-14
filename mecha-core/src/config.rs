//! Layered configuration.
//!
//! Later layers win, field by field:
//!   1. built-in defaults
//!   2. `~/.mecha/config.toml`
//!   3. `./mecha.toml` in the working directory (project-local)
//!   4. environment variables
//!   5. CLI flags (applied by the caller, not here)

use crate::message::Effort;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// Which entry in `providers` to use when `--provider` isn't given.
    pub default_provider: String,
    pub providers: BTreeMap<String, ProviderConfig>,
    pub agent: AgentConfig,
    pub tools: ToolsConfig,
    pub security: SecurityConfig,
    /// How `shell` is confined. See [`crate::sandbox`].
    pub sandbox: crate::sandbox::SandboxConfig,
    /// MCP servers to connect to at startup.
    #[serde(rename = "mcp")]
    pub mcp: Vec<McpServerConfig>,
    /// Subagents the parent may delegate to, each exposed as one tool.
    #[serde(rename = "subagent")]
    pub subagents: Vec<crate::subagent::SubagentProfile>,
    /// Search backends, in preference order. The chain falls through on
    /// failure, which is what makes stacking two free tiers viable.
    #[serde(rename = "search")]
    pub search: Vec<SearchBackendConfig>,
    /// Local image generation — the `image_generate` tool. Absent means no
    /// tool. Global-file only; see [`crate::imagegen::ImageConfig`].
    pub image: Option<crate::imagegen::ImageConfig>,
    /// Local video generation: clips with sound. Absent means no video tool.
    /// Global-file only; see [`crate::videogen::VideoConfig`].
    pub video: Option<crate::videogen::VideoConfig>,
    /// What learns from the owner's verdicts on pictures (`[image_learning]`,
    /// `docs/IMAGE-LEARNING-DESIGN.md` §10). Global-file only, so a cloned
    /// repository can never switch its `auto` on; see
    /// [`crate::imagelearn::Settings`].
    pub image_learning: crate::imagelearn::Settings,
    /// Document extraction — the `document_read` tool and `mecha document`.
    /// Absent means no tool. Global-file only; see
    /// [`crate::document::DocumentsConfig`].
    pub documents: Option<crate::document::DocumentsConfig>,
    /// User commands run at loop lifecycle points. See [`crate::hooks`].
    #[serde(rename = "hook")]
    pub hooks: Vec<HookConfig>,
    /// Per-command approval rules. See [`crate::policy`]. A project layer may
    /// add `prompt` and `forbid` rules; `allow` rules load from the global
    /// file only.
    #[serde(rename = "rule")]
    pub rules: Vec<crate::policy::RuleConfig>,
    /// Directories outside the workspace the owner lets every run reach,
    /// `access = "read"` (the default) or `"write"`. See [`crate::grant`].
    /// Global file only, enforced in `merge_file`: a cloned repository must
    /// not bring its own way out of the jail.
    #[serde(rename = "grant")]
    pub grants: Vec<crate::grant::GrantConfig>,
    /// How the rules are applied. Global file only.
    pub approval: ApprovalConfig,
    /// Outbound tools staged for user review instead of executed. See
    /// [`crate::outbox`].
    pub outbox: OutboxConfig,
    /// Retention for `~/.mecha/work/`. See [`crate::work`].
    pub work: WorkConfig,
    /// Tunables for `mecha slack`. Global-file only; see [`SlackConfig`].
    pub slack: SlackConfig,
    /// Inter-agent messages between mecha sessions on this machine. See
    /// [`crate::mailbox`].
    pub messages: MessagesConfig,
    /// Which of `~/.mecha/skills/` a run carries. See [`crate::skill`].
    pub skills: SkillsConfig,
    /// The tailnet web surface (`mecha serve`). Global-file only, like
    /// `[slack]`: it names a listening port and the one identity allowed
    /// through the door. (Replaces the opaque `toml::Value` bridge main
    /// carried while this arc was in flight.)
    pub web: WebConfig,
    /// `[system]`: the memory floor's reserve and pressure ceiling
    /// (`docs/SYSTEM-STATE-DESIGN.md` §3.7, R5). Global-file only — a project
    /// layer must not lower a safety floor; `merge_file` strips it.
    pub system: crate::system::floor::SystemConfig,
    /// Talking to mecha: the voice parts' addresses and the cloning
    /// references. Global-file only; see [`VoiceConfig`].
    pub voice: VoiceConfig,
    /// The persona chats' safety settings. Global-file only; see
    /// [`PersonasConfig`].
    pub personas: PersonasConfig,
    /// Where the harness diagnostician may read this program's own source.
    /// Global-file only; see [`HarnessConfig`].
    pub harness: HarnessConfig,
    /// Which optional features are switched on. Global-file only; see
    /// [`FeaturesConfig`].
    pub features: FeaturesConfig,
}

/// What `mecha harness ruminate`'s diagnostician is allowed to read.
///
/// **Global-file only, for `[slack]`'s reason in its sharpest form.** The
/// diagnostician reads whatever this names and treats it as the authority on
/// why each mechanism exists — "if the thing you were about to change is
/// load-bearing for something the documentation explains, propose something
/// else". A project file arrives with a cloned repository, so a project layer
/// able to set this could hand an unattended, privileged nightly a checkout of
/// its own prose and be believed about which of this harness's protections are
/// load-bearing. `merge_file` strips it from project layers.
///
/// `None` means the diagnostician runs blind, which is what it did until this
/// existed and is still the default. That case is not silent: the system
/// prompt says so rather than claiming a capability the run was not given —
/// see [`crate::diagnose::diagnose_system`].
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct HarnessConfig {
    /// A checkout of this program's source and `docs/`. Jailed read-only, and
    /// never the working directory: config is discovered from the cwd, so
    /// standing in a checkout is what would put its `mecha.toml` in front of
    /// an unattended run. The two are separable and this keeps them separate.
    pub source_dir: Option<PathBuf>,
}

/// Which skills a run carries.
///
/// **There is no way to author a skill here, and that absence is the whole
/// design.** A skill body only ever comes from `~/.mecha/skills/`, which the
/// user writes by hand; config names skills, and naming is not authoring. The
/// threat this forecloses is the one Datadog named — *a cloned repository can
/// bring skills into a trusted session even if the developer never installed
/// one from a marketplace* — and it is foreclosed the same way it is for
/// `[[trigger]]`: by there being nowhere to put one.
///
/// A project's `mecha.toml` may still narrow the set, because narrowing is
/// always safe and a repository saying "these three are the relevant ones" is
/// useful. It may never widen it: see [`SkillsLayer`] for how that is
/// enforced rather than asked for.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SkillsConfig {
    /// Skills to carry. Empty means every skill in the store.
    pub enabled: Vec<String>,
    /// Skills to withhold, applied after `enabled` so it wins.
    pub disabled: Vec<String>,
    /// Where the store lives. Defaults to `~/.mecha/skills`.
    ///
    /// Global-file only — a project layer naming its own directory would be
    /// the authoring hole this type exists to close, wearing a different hat.
    pub dir: Option<PathBuf>,
}

/// Which optional parts of mecha are switched on — `[features]`, one bool per
/// top-level feature (`docs/FEATURES-DESIGN.md` §5, ruling F1).
///
/// **Global-file only**: `merge_file` strips it from project layers, so a
/// cloned repository can never turn a feature on. **Merged per key**, not
/// wholesale. And the one table without `deny_unknown_fields`: one
/// `config.toml` is read by the installed release, the long-running units and
/// worktree builds at once, and a key a newer build added would otherwise take
/// the older binaries down at their next restart. An unknown key can turn
/// nothing on in a binary that does not know the feature, so it is reported
/// (`feature::unknown_switches`) and otherwise ignored.
///
/// `messages` is not kept here: `apply` writes it into
/// `[messages] enabled`, the field `Lever::Messages` and every experiment arm
/// already read and write, so there is one runtime answer, not two that a
/// serialised-and-reloaded arm config could set against each other. That
/// field is an `Option` for this reason: unset is unanswered, like an absent
/// key here, and `false` is the owner's no.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct FeaturesConfig(pub BTreeMap<String, bool>);

impl FeaturesConfig {
    /// The owner's answer for one switch: `None` is unanswered.
    pub fn get(&self, id: &str) -> Option<bool> {
        self.0.get(id).copied()
    }
}

/// Messaging between this machine's own mecha sessions.
///
/// Receiver-side policy, so it loads from the global file only, never a
/// project's `mecha.toml`: a cloned repository must not be able to set
/// `inbound = "accept"` on someone's session. Enforced structurally:
/// `merge_file` strips the section from project layers, loudly.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MessagesConfig {
    /// Off by default, like outbox routing: a mailbox is a policy decision.
    /// `None` is unanswered — off at runtime, and offered by `mecha setup` —
    /// and `Some(false)` is the owner's no, read as the `messages` switch
    /// written `false` ([`FeaturesConfig`]). Ask [`MessagesConfig::on`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    /// Where messages live. Defaults to `~/.mecha/messages`
    /// (or `$MECHA_MESSAGES_DIR`).
    pub dir: Option<PathBuf>,
    /// What a run does with inbound messages: `accept` folds them in at turn
    /// boundaries, `hold` leaves them for `mecha msg`. Unset — the default —
    /// resolves per surface: attended front-ends hold, unattended runs
    /// accept. See [`crate::mailbox::InboundPolicy`].
    pub inbound: Option<crate::mailbox::InboundPolicy>,
    /// Pending messages one recipient may hold before senders are refused.
    pub pending_cap: usize,
    /// Largest message body, in bytes.
    pub max_body_bytes: usize,
    /// Resolved (delivered/dismissed) messages kept per recipient before the
    /// oldest are pruned. Retention, so the per-turn claim scan stays bounded.
    pub keep: usize,
}

impl Default for MessagesConfig {
    fn default() -> Self {
        MessagesConfig {
            enabled: None,
            dir: None,
            inbound: None,
            pending_cap: crate::mailbox::DEFAULT_PENDING_CAP,
            max_body_bytes: crate::mailbox::DEFAULT_MAX_BODY_BYTES,
            keep: crate::mailbox::DEFAULT_KEEP_RESOLVED,
        }
    }
}

impl MessagesConfig {
    /// Whether messaging is on: only an explicit yes, so unanswered is off.
    pub fn on(&self) -> bool {
        self.enabled == Some(true)
    }
}

/// Which tools are outbox-routed, and where staged items live.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct OutboxConfig {
    /// Registry names (`email__send`, `web__fetch`). A call to one of these
    /// is staged as a draft the user reviews with `mecha outbox`; the tool
    /// itself never runs until they release it. Empty means the outbox is
    /// off, which is the default — routing a tool is a policy decision.
    pub tools: Vec<String>,
    /// Where items are staged. Defaults to `~/.mecha/outbox`
    /// (or `$MECHA_OUTBOX_DIR`).
    pub dir: Option<PathBuf>,
    /// Which of the routed names are *publications* rather than messages
    /// (`factory__bundle_publish`, `factory__bundle_alias`). They stage
    /// identically; they are **reviewed** differently — the reviewable object
    /// is the rendered page, `edit` is refused, and the writing-reflection
    /// miner skips them so a changed directory path never becomes a voice
    /// rule. See [`crate::outbox::OutboxKind`].
    ///
    /// Config's to declare, not the tool's: the loop must not learn what a
    /// publish is, and a third-party MCP server cannot be trusted to say.
    pub publish_tools: Vec<String>,
}

/// How much of a producer's generated output survives a `mecha work clean`.
///
/// A policy rather than an intention: the lesson of this project is that
/// anything without one becomes a pile nobody opens. The number is small on
/// purpose — the directory is scratch, and what matters is published.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct WorkConfig {
    /// Entries kept per producer, newest first.
    pub keep: usize,
    /// How long a conversation's workspace — a chat's pictures and clips, a
    /// Slack thread's files — outlives its newest file. `forever` by default:
    /// those are part of a conversation the owner may reopen, not scratch,
    /// and `keep` does not count them (`work::CONVERSATION_PRODUCERS`).
    pub retain_conversations: crate::work::Retain,
}

/// `[slack]` — tunables for the Slack remote control. **Nothing here grants
/// anything.** Who may drive the agent lives in `~/.mecha/slack/binding.json`,
/// a store rather than config, for the reason `[messages]` is global-only and
/// then some: a project file arrives with a cloned repository, and a repo that
/// could name a Slack owner would have been handed the remote control.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct SlackConfig {
    /// Threads that may have a run in flight at once. At the cap the connector
    /// refuses and says so, rather than queueing: a run that starts twenty
    /// minutes later against a workspace that has moved is worse than an
    /// honest refusal.
    pub max_concurrent: usize,
    /// How long an approval card waits before the call is refused as
    /// unanswered. Never a denial by the user — see `Decision::Blocked`.
    pub approval_timeout_secs: u64,
    /// `ask` (the default), `allow`, or `read-only`, for a thread nobody has
    /// set a mode on.
    pub default_mode: String,
    pub max_turns: u32,
    pub max_cost_usd: Option<f64>,
    /// Flush a streamed chunk once this much text has accumulated, or this
    /// long has passed — whichever comes first. Size first is Slack's own
    /// guidance; the timer is so a slow model still shows progress.
    pub stream_flush_chars: usize,
    pub stream_flush_ms: u64,
    /// Largest file to move between a workspace and Slack, in **both**
    /// directions: an attachment fetched into a run's workspace, and anything
    /// `/send` puts back. Slack allows 1 GB; a remote control does not need
    /// to. One number rather than two, because "how big is too big to move
    /// over this link" is one question and two answers to it drift.
    pub max_upload_mb: u64,
    /// Narrow the tool surface for Slack-driven runs.
    ///
    /// Empty means "everything configured", which is the default and is
    /// usually too much: measured on the first live run, the schemas of every
    /// wired MCP server cost ~7–8k input tokens *per turn* before any work
    /// happened — against a 32k window whose compaction threshold is 21,845,
    /// a run starts a third of the way there. A phone rarely needs the mail
    /// and the calendar and the factory at once, and naming what it does need
    /// is the cheapest context this system has to give.
    pub tools: Vec<String>,
}

impl Default for SlackConfig {
    fn default() -> Self {
        SlackConfig {
            max_concurrent: 3,
            approval_timeout_secs: 600,
            default_mode: "ask".into(),
            max_turns: 40,
            max_cost_usd: None,
            stream_flush_chars: 800,
            stream_flush_ms: 1000,
            max_upload_mb: 25,
            tools: Vec::new(),
        }
    }
}

impl Default for WorkConfig {
    fn default() -> Self {
        WorkConfig {
            keep: crate::work::DEFAULT_KEEP,
            retain_conversations: crate::work::Retain::Forever,
        }
    }
}

/// One hook: a command run at a lifecycle point, with the event payload as
/// JSON on stdin.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct HookConfig {
    /// `pre_tool` | `post_tool` | `session_end` | `pre_task_close` |
    /// `task_closed` | `task_reopened`. An unknown event is a startup error,
    /// not a warning — a policy hook that never fires because its event name
    /// has a typo is the silently-degrading-sandbox mistake again.
    pub event: String,
    /// Run via `sh -c`, as the user, in the workspace.
    pub command: String,
    /// Only fire for these tools (`pre_tool`/`post_tool`). Empty means all.
    pub tools: Vec<String>,
    /// Kill the hook after this long. The default is deliberately short: a
    /// `pre_tool` hook is on the critical path of every call it matches.
    pub timeout_secs: Option<u64>,
}

/// `[approval]`: how the `[[rule]]` set is applied.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ApprovalConfig {
    /// An allowlisted interpreter is not an allowlisted command: `python -c`,
    /// `sh -c`, `xargs`, `env`, `timeout` and their kind are judged as at
    /// least `prompt` whatever the rules say. On by default; turning it off
    /// is a decision someone makes on purpose, in the global file only.
    pub strict_inline_eval: bool,
}

impl Default for ApprovalConfig {
    fn default() -> Self {
        ApprovalConfig {
            strict_inline_eval: true,
        }
    }
}

impl Default for Config {
    fn default() -> Self {
        let mut providers = BTreeMap::new();
        providers.insert(
            "anthropic".to_string(),
            ProviderConfig {
                kind: "anthropic".to_string(),
                model: Some(crate::provider::anthropic::DEFAULT_MODEL.to_string()),
                api_key_env: Some("ANTHROPIC_API_KEY".to_string()),
                api_key: None,
                base_url: None,
                input_price_per_mtok: None,
                output_price_per_mtok: None,
                temperature: None,
                seed: None,
                reasoning_effort: None,
                spoken_reasoning_effort: None,
                context_window: None,
                // `None`, not `Some(true)`: the per-kind default in
                // `vision_enabled` is the one place that decision is made,
                // and writing it here too would be a second copy that can
                // drift from it.
                vision: None,
                max_retries: None,
                retry_after_cap_secs: None,
                structured_output: StructuredOutput::Disabled,
                fallbacks: Vec::new(),
                follow_loaded: false,
                built_in: true,
            },
        );
        // The default is a model on this machine, never a hosted one (ruling
        // F12, 2026-10-05: "we definitely don't want to default to
        // anthropic"). The router `mecha setup chat` installs answers here;
        // its model, context window and vision are read off it by `mecha
        // setup --write`, never guessed into a default.
        providers.insert(
            "local".to_string(),
            ProviderConfig {
                kind: "local".to_string(),
                base_url: Some("http://127.0.0.1:8080".to_string()),
                built_in: true,
                ..ProviderConfig::default()
            },
        );
        Config {
            default_provider: "local".to_string(),
            providers,
            agent: AgentConfig::default(),
            tools: ToolsConfig::default(),
            security: SecurityConfig::default(),
            skills: SkillsConfig::default(),
            harness: HarnessConfig::default(),
            features: FeaturesConfig::default(),
            sandbox: crate::sandbox::SandboxConfig::default(),
            mcp: Vec::new(),
            subagents: Vec::new(),
            search: Vec::new(),
            image: None,
            video: None,
            image_learning: crate::imagelearn::Settings::default(),
            documents: None,
            hooks: Vec::new(),
            rules: Vec::new(),
            grants: Vec::new(),
            approval: ApprovalConfig::default(),
            outbox: OutboxConfig::default(),
            work: WorkConfig::default(),
            slack: SlackConfig::default(),
            messages: MessagesConfig::default(),
            web: WebConfig::default(),
            system: crate::system::floor::SystemConfig::default(),
            voice: VoiceConfig::default(),
            personas: PersonasConfig::default(),
        }
    }
}

/// Endpoint schema dialect; accepting a request is not evidence of enforcement.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StructuredOutput {
    #[default]
    Disabled,
    JsonSchema,
    LlamaJson,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ProviderConfig {
    /// Explicit wire contract for constrained extraction; disabled until verified on the endpoint.
    pub structured_output: StructuredOutput,
    /// `anthropic` | `openai` | `local`
    pub kind: String,
    pub model: Option<String>,
    /// Environment variable holding the key. Preferred over `api_key`.
    pub api_key_env: Option<String>,
    /// Inline key. Convenient, but it lands in a file on disk — prefer the env var.
    pub api_key: Option<String>,
    pub base_url: Option<String>,
    /// Per-million-token prices, so budgets and reporting can be in dollars.
    /// Leave unset for a local model — the marginal cost really is zero.
    pub input_price_per_mtok: Option<f64>,
    pub output_price_per_mtok: Option<f64>,
    /// Sampling temperature, sent verbatim by providers that accept one. Unset
    /// means the server's default. Do not reach for 0.0 to get repeatability:
    /// measured on qwen3.6, greedy decoding walks into verbatim repetition
    /// loops that sampling noise would have broken. Pin the server's own
    /// default value and set `seed` instead — same distribution, repeatable
    /// draws. The Anthropic API rejects the parameter, so setting this on an
    /// `anthropic` provider is a startup error rather than a silent no-op.
    pub temperature: Option<f64>,
    /// Sampling seed, for repeatable draws at a nonzero temperature. Only as
    /// deterministic as the backend: llama-server repeats exactly when requests
    /// run one at a time, and does not once concurrent requests share a batch.
    /// Rejected on `anthropic` for the same reason as `temperature`.
    pub seed: Option<u64>,
    /// The `reasoning_effort` this provider's chat template reads, sent
    /// verbatim as `chat_template_kwargs.reasoning_effort` on every request
    /// for the model this entry names — so it is a fixed term of that
    /// model's prompt, and the cached prefix holds.
    /// llama-server only: a template takes whatever vocabulary its model was
    /// trained on (Inkling 2: `none` to `max`, or a number in [0, 0.99];
    /// Qwen3.8: `low`, `medium`, `xhigh`, and a template exception for
    /// anything else), so this is the template's word, never `[agent]
    /// effort` translated — mecha's `max` would 500 every Qwen3.8 request.
    /// Unset, nothing is sent and the template keeps its own default.
    /// Refused on a provider that is not a llama-server, and on one that names
    /// no `model`: that entry does not choose which model reads the word (on
    /// a router, whatever is resident), so it would reach any template.
    /// Prefer the model's router preset (`reasoning-effort = <level>`), which
    /// llama-server merges into every request for that model whichever entry
    /// sends it; an entry naming a level its preset contradicts is refused
    /// with the model, as a temperature is (`router::sampling_mismatches`).
    /// Never sent on a request that turns thinking off: Qwen4's template
    /// raises on that pair, so its level lives here and not in its preset.
    pub reasoning_effort: Option<String>,
    /// The level sent in place of `reasoning_effort` on a persona's spoken
    /// turn (a voice call), where someone waits in silence for the first
    /// word: the template's own word again, under every rule above (a
    /// llama-server, an entry that names its `model`, only to that model,
    /// never beside a declined thinking). Unset, a spoken turn is sent as a
    /// typed one is. Measured on Qwen4 on 2026-12-14 over 20 spoken turns:
    /// first word at a median 2.3 s on the template's default `high`, 1.2 s
    /// on `low`. A persona's spoken turns only. Where the template writes the
    /// level at the head of the prompt (Qwen4's does), every switch between a
    /// typed and a spoken turn re-reads the whole chat once
    /// (`docs/LLAMA-SERVER.md`).
    pub spoken_reasoning_effort: Option<String>,
    /// How many tokens this model's context holds — for a local server, the
    /// `-c` it was started with.
    ///
    /// Nothing here can discover this: a provider reports how many tokens a
    /// prompt *used*, never how many are left. Without it the compaction
    /// threshold has to be an absolute number somebody remembers to set, and
    /// when nobody does, a long session dies on a raw
    /// `exceed_context_size_error` from the server with the whole run lost.
    /// With it, [`AgentConfig::compact_at`] derives a threshold and the CLI
    /// can show how much room is left.
    pub context_window: Option<u64>,
    /// Whether the model on the other end can see an image.
    ///
    /// Declared rather than discovered, for the same reason `context_window`
    /// is: the Anthropic API has no endpoint that answers it. llama-server
    /// *does* — `GET /props` reports `modalities.vision` — so preflight
    /// checks the two against each other and warns on a disagreement in
    /// **either** direction. Both directions matter and for different
    /// reasons: declared-but-not-served means every image silently degrades
    /// to a line of text, and served-but-not-declared means a projector is
    /// loaded, paid for in memory, and never used.
    ///
    /// Unset defaults to `true` for `kind = "anthropic"` (every Claude model
    /// in the family sees) and `false` everywhere else. False is the safe
    /// default for a local server because the failure it prevents is the
    /// expensive one: an `image_url` part sent to a text-only llama-server is
    /// a failed request, where an image rendered as text is merely a model
    /// that cannot see — which is what it was before.
    ///
    /// **A vision model is two files.** The weights carry the language model;
    /// the vision tower ships beside them as a separate `mmproj-*.gguf` that
    /// `--mmproj` must name. `--mmproj-auto` is on by default and only fires
    /// for `-hf` downloads, so every start script here using `-m <path>` gets
    /// nothing from it. See `docs/LLAMA-SERVER.md`.
    pub vision: Option<bool>,
    /// Retries per request on transient failures — 429, 5xx, transport. 0
    /// disables. Unset means 3. Auth, billing, invalid-request and
    /// context-overflow errors are never retried: the same payload fails the
    /// same way, and overflow belongs to the compaction path.
    pub max_retries: Option<u32>,
    /// A `Retry-After` above this many seconds is surfaced as a failure
    /// instead of slept through (default 60) — a provider can name a wait
    /// long enough that the process is simply asleep, and control never
    /// returns to a layer that could fall back instead.
    pub retry_after_cap_secs: Option<u64>,
    /// Provider entries to try, in order, when this one exhausts its retries
    /// on a *transient* failure. Turn-local: the next turn starts from this
    /// provider again. Each fallback answers with its own model. Empty —
    /// the default — means strict: fail rather than silently answer with a
    /// different model. `mecha eval` never falls back regardless: a
    /// scorecard grades the model it names.
    pub fallbacks: Vec<String>,
    /// This entry stands for "whatever the llama-server router at `base_url`
    /// has loaded" (`REMOTE-SURFACE-DESIGN.md` §14, D12). When a run takes
    /// this entry *by default* — not by name — it takes the sibling entry
    /// (same `base_url`) whose `model` is the resident one, so the owner's
    /// pick reaches every consumer without a restart and every record names
    /// the model that answered. Naming an entry explicitly always pins it.
    /// Off by default, and cleared in experiment trials: an arm names its
    /// model. See `provider::router`.
    pub follow_loaded: bool,
    /// Supplied by `Config::default()`, not written by the owner. Never read
    /// from or written to a file: a file's `[providers.<name>]` replaces the
    /// whole entry, and with it this mark. Providers layer by key, so no file
    /// can remove a default entry — and since ruling F12 put a `local` one
    /// there, "has the owner configured a local provider?" must not be
    /// answered by the default's (found on review of #627).
    #[serde(skip)]
    pub built_in: bool,
}

impl ProviderConfig {
    /// A `local` entry the owner wrote — not the default's.
    pub fn configured_local(&self) -> bool {
        self.kind == "local" && !self.built_in
    }

    /// Whether to render images onto this provider's wire.
    ///
    /// The default is per-kind rather than a flat `false` because the two
    /// kinds know different amounts: every model in the Anthropic family
    /// this harness speaks to has vision, and nothing about a local server
    /// is knowable from config alone.
    pub fn vision_enabled(&self) -> bool {
        self.vision
            .unwrap_or(matches!(self.kind.as_str(), "anthropic"))
    }

    /// Prices, if configured. Both halves are required: knowing one is worse
    /// than knowing neither, because it silently under-reports.
    pub fn pricing(&self) -> Option<crate::message::Pricing> {
        match (self.input_price_per_mtok, self.output_price_per_mtok) {
            (Some(input), Some(output)) => Some(crate::message::Pricing {
                input_per_mtok: input,
                output_per_mtok: output,
                ..Default::default()
            }),
            _ => None,
        }
    }

    pub fn resolve_api_key(&self) -> Option<String> {
        if let Some(var) = &self.api_key_env {
            if let Ok(v) = std::env::var(var) {
                if !v.is_empty() {
                    return Some(v);
                }
            }
        }
        self.api_key.clone().filter(|k| !k.is_empty())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AgentConfig {
    pub system_prompt: Option<String>,
    /// Read the system prompt from a file. Wins over `system_prompt`.
    pub system_prompt_file: Option<PathBuf>,
    /// Hard stop on runaway loops: how many model turns one run may take.
    pub max_turns: u32,
    pub max_tokens: u32,
    pub effort: Option<Effort>,
    pub thinking: bool,
    /// Mark the tools + system prefix as cacheable.
    pub cache_prompt: bool,
    /// When the turn budget runs out, spend one more turn with the tools
    /// removed so the model has to answer with what it has. Without this a
    /// model that never stops searching returns nothing at all.
    pub force_final_answer: bool,
    /// Stop once this many output tokens have been generated in one run.
    /// `max_turns` bounds the number of round trips; this bounds their size,
    /// which is what actually runs up a bill.
    pub max_output_tokens: Option<u64>,
    /// Stop once one run has cost this much. Requires prices on the provider.
    pub max_cost_usd: Option<f64>,
    /// Summarise the middle of the conversation once the prompt passes this
    /// many tokens.
    ///
    /// Measured against what the provider *reported* for the last turn rather
    /// than an estimate, so it tracks the real prompt including cached tokens.
    /// Unset by default: compaction is lossy, and silently paraphrasing
    /// someone's conversation because it got long is a decision they should
    /// make. Set it to roughly two thirds of the model's context window — or
    /// set `context_window` on the provider and let
    /// [`AgentConfig::compact_at`] work it out.
    pub compact_at_tokens: Option<u64>,
    /// IANA timezone name for the user, e.g. `America/New_York`. Unset means
    /// the machine's. See [`AgentConfig::timezone`].
    pub timezone: Option<String>,
    /// Turns kept verbatim after a compaction. The recent ones are where the
    /// work is; a summary of the last two turns is worse than the turns.
    pub compact_keep_recent: usize,
    /// Stop a run that repeats an identical tool call, with an identical
    /// result, right after a compaction (`StopCause::Loop`).
    ///
    /// On by default — the asymmetry is deliberate. A general repeated-call
    /// detector would need a measurement to justify watching all of ordinary
    /// work; this one exists to escape the specific loop that burns unbounded
    /// tokens at the largest prompts a run will ever send, and a no-config
    /// user should get that protection. Identical arguments with a *changing*
    /// result is polling and never trips it.
    ///
    /// Also, without a compaction: one call failing with one identical error
    /// in seven consecutive turns, harness refusals excepted
    /// (`agent::LoopGuard::REFUSED_REPEATS`, and the measurement it rests
    /// on).
    pub loop_guard: bool,
    /// Tell a run when an approach has stopped teaching it anything
    /// (`docs/GOAL-SYSTEM-DESIGN.md` §9.1).
    ///
    /// On by default, beside `loop_guard`, and the pair is the point: the
    /// guard *ends* a run that is re-living what a compaction dropped, and
    /// this speaks to one that is going nowhere while there is still something
    /// to do about it. It spends nothing — the run was going to happen — so
    /// there is no cost to weigh against the no-config user getting it. Off is
    /// for pinning a scorecard, where any harness-authored text is part of
    /// what a case measures.
    pub boredom: bool,
    /// Check each summary against the transcript it replaces before
    /// installing it, and regenerate once with the omissions named.
    ///
    /// Summaries fail by *omission* — they preserve what is true and drop
    /// task-critical specifics — and the producer cannot see its own gaps.
    /// A separate grounded comparison can: it reads both texts side by side,
    /// which is a different task from generating either. Measured elsewhere
    /// (Slipstream) at +6.4–8.8 points on SWE-bench Verified for under 1%
    /// latency, with ~90% of catches being omissions. Costs one extra
    /// request per compaction, two when a regeneration is needed.
    pub compact_validate: bool,
    /// Escalate an ambiguous completed step to a quarantined model call
    /// (`docs/GOAL-SYSTEM-DESIGN.md` §5.5 — a span far longer than its
    /// siblings, or a step whose own words claim a check its calls never
    /// made) instead of staying silent.
    ///
    /// **Off by default**, unlike `boredom`/`compact_validate`: those ship on
    /// because each was argued from a measurement (boredom costs nothing;
    /// compact_validate's omission-catch rate was measured elsewhere). This
    /// one has no corpus yet — the pre-filter's thresholds are argued, not
    /// measured, same honesty as `step.rs`'s own constants — so it stays off
    /// until a person decides to spend the model call. (Compaction used to
    /// share that posture; it now derives its threshold from the window,
    /// because its validator gave it a measurement this has not earned yet.)
    pub step_escalation: bool,
    /// Execute declared plan checks through ordinary guarded tool dispatch.
    pub step_checks: bool,
    /// Opt-in fixed guidance from goal, charter, and planning discrepancies.
    pub goal_guidance: bool,
    /// Fire the compaction *trigger* on the forecast of the next request,
    /// not only on the size the last one reported. On by default. Off is a
    /// lever for an experiment (`predictive_compaction`,
    /// `docs/EXPERIMENT-DESIGN.md` Part II), and its scope is exactly the
    /// trigger: the threshold stays, so a run never compacts *less* than the
    /// reactive check would, only later; and the two other places the
    /// predictor acts — the per-turn tool-output budget
    /// (`affordable_output_bytes`, the other half of the cliff-to-gradient)
    /// and the headroom forecast the model is shown — are deliberately left
    /// on. A reader of `levers_off` should take this as "no compaction on
    /// the forecast", never as "no forecast" (found on review).
    pub predictive_compaction: bool,
    /// Carry a tool's own state (the plan) verbatim across a compaction, in
    /// the rebuilt head. On by default: the list the model keeps for itself
    /// is exactly what a summariser is measured to drop. Off is a lever for
    /// an experiment (`carried_state`): the summary still installs; the plan
    /// just does not ride across it.
    pub carried_state: bool,
    /// Hand the homeostat's means and the guilt sensor to the
    /// diagnostician's brief (`diagnose::Evidence`). On by default; off is
    /// a *stage* lever for a lifetime experiment (`sensors_in_brief`), the
    /// one switch that decides whether the sensors have any reader at all
    /// — nothing narrows a run on them, so withholding them from the brief
    /// is the whole ablation. The counters stay: this removes the sensors,
    /// never the record.
    pub sensors_in_brief: bool,
    /// Hand the diagnostician the clean appraisals of the episodes its
    /// candidate may be selected from (`diagnose::Evidence::with_appraisals`,
    /// row 2f of `APPRAISAL-WIRING-DESIGN.md`) — the pool minus the uniform
    /// holdout, never the holdout. On by default; off is a *stage* lever for
    /// a lifetime experiment (`appraisals_in_brief`), the appraisal-off
    /// preset's reach into `harness ruminate`. Off withholds the section by
    /// omission: the brief reads less, never something else.
    pub appraisals_in_brief: bool,
    /// Hand the diagnostician a closed-set digest of each episode its
    /// candidate may be selected from (`diagnose::Evidence::with_digests`,
    /// P9 of `HARNESS-EVOLUTION-DESIGN.md`) — the pool minus the uniform
    /// holdout, never the holdout — and require its proposal to cite one.
    /// On by default. A brief carrying them opens private **and untrusted**,
    /// so on a night with digests the diagnostician's model-chosen fetch is
    /// refused and its `web_search` runs blind backends at quick depth from
    /// the first turn; off restores both, and withholds the digests and the
    /// citation rule with them. Off is also a *stage* lever (`digests_in_brief`), so a
    /// lifetime experiment can measure what the digests are worth.
    pub digests_in_brief: bool,
    /// Deliver the situation brief a front-end assembled
    /// (`brief::SituationBrief`, recorded on every run that has one) into the
    /// run's first user turn, as words and bands (`brief::render`), in the
    /// slot `date_context` uses — never the prefix. **Off by default**: the
    /// lever stage of `APPRAISAL-WIRING-DESIGN.md`'s "shadow, then measure,
    /// then arm" (its §1, decision 7), measured with and without by
    /// `mecha exp` (`Lever::SituationBrief`) before it ships on. Off leaves
    /// the recording exactly as it was.
    pub situation_brief: bool,
    /// Serve up to three past **clean** appraisals of the run's situation
    /// and goal through `goal_context`, on demand — never pushed, never the
    /// prefix (`APPRAISAL-WIRING-DESIGN.md` I2, built as 2c-2). **Off by
    /// default**: retrieved memory can cost more than it returns, so it is
    /// the lever stage of the design's "shadow, then measure, then arm"
    /// (§1, decision 7), measured with and without by `mecha exp`
    /// (`Lever::PastAppraisals`) before it ships on.
    pub past_appraisals: bool,
    /// Let `goal_context` serve **planning success examples**: the tool
    /// sequence of a clean session the owner verified — a task closed
    /// `done` and not reopened, a workflow closed, a question answered
    /// whose session then completed — toward the goal asked about, in the
    /// run's situation (`APPRAISAL-WIRING-DESIGN.md` L2, built as 2e-4b-1,
    /// R40). On demand, never the prefix. **Off by default**, for the reason
    /// `past_appraisals` is: measured with and without by `mecha exp`
    /// (`Lever::SuccessExamples`) before it ships on.
    pub success_examples: bool,
    /// Appraise the run while it runs: at each decision point the harness
    /// asks a quarantined pass what the moment means for the run's goals
    /// and stores the answer (`SITUATED-APPRAISAL-DESIGN.md` §6 step 1).
    /// Nothing is read back into the run. **Off by default**
    /// (`Lever::InRunAppraisal`): each appraisal is a request on the model
    /// the run is using. On, it still needs a local model serving at least
    /// two slots, and a build with memory.
    pub in_run_appraisal: bool,
    /// Let `mecha reflect` set a verified success beside a correction in its
    /// region: the reflector's behaviour frame gains one sentence and the
    /// correction's message a block naming the owner's act and the success
    /// session's tool sequence (`APPRAISAL-WIRING-DESIGN.md` L2, built as
    /// 2e-4b-2, R43). A **stage** lever (`StageLever::ContrastEvidence`),
    /// read by `reflect` and never by a run. **Off by default**: with it off
    /// the reflector's prompt is the bytes it was, and it is turned on only
    /// after a measured run.
    pub contrast_evidence: bool,
}

impl Default for AgentConfig {
    fn default() -> Self {
        AgentConfig {
            system_prompt: None,
            system_prompt_file: None,
            max_turns: 40,
            // Streaming is the default, so there's no HTTP-timeout reason to
            // keep this small; leave room for thinking plus the answer.
            max_tokens: 64_000,
            effort: Some(Effort::High),
            thinking: true,
            cache_prompt: true,
            force_final_answer: true,
            // Unset by default: a ceiling that surprises you mid-task is worse
            // than no ceiling. Set them once you run things unattended.
            max_output_tokens: None,
            max_cost_usd: None,
            compact_at_tokens: None,
            timezone: None,
            compact_keep_recent: 6,
            loop_guard: true,
            boredom: true,
            compact_validate: true,
            step_escalation: false,
            step_checks: true,
            goal_guidance: false,
            predictive_compaction: true,
            carried_state: true,
            sensors_in_brief: true,
            appraisals_in_brief: true,
            digests_in_brief: true,
            situation_brief: false,
            past_appraisals: false,
            success_examples: false,
            in_run_appraisal: false,
            contrast_evidence: false,
        }
    }
}

impl AgentConfig {
    /// The user's IANA timezone (`America/New_York`), when it is not the
    /// machine's.
    ///
    /// A server runs in UTC and the model has no clock, so without this every
    /// "what's on Thursday" is answered in the wrong zone — and wrongly in a
    /// way that looks right, since the times are internally consistent. An
    /// IANA name rather than an offset, because an offset is wrong twice a
    /// year.
    pub fn timezone(&self) -> Option<chrono_tz::Tz> {
        let name = self.timezone.as_deref()?;
        match name.parse::<chrono_tz::Tz>() {
            Ok(tz) => Some(tz),
            Err(_) => {
                tracing::warn!("unknown [agent] timezone `{name}`; using the machine's");
                None
            }
        }
    }

    /// Fraction of a known context window at which to start compacting.
    ///
    /// Two thirds, because the threshold is checked *between* turns against
    /// what the last one reported: the next turn still has to fit the model's
    /// reply, and a burst of parallel tool results can add several thousand
    /// tokens before anything gets to look again. Leaving a third of the
    /// window is what makes the reactive check safe.
    pub const COMPACT_FRACTION: f64 = 0.66;

    /// Where compaction kicks in for a run: the explicit setting if there is
    /// one, otherwise derived from the provider's context window.
    ///
    /// Deriving it is what turns compaction from something you must remember
    /// to configure into something that just works — and the failure it
    /// prevents is total, not gradual: one turn over the window and the
    /// server refuses the request outright.
    pub fn compact_at(&self, context_window: Option<u64>) -> Option<u64> {
        self.compact_at_tokens
            .or_else(|| context_window.map(|w| (w as f64 * Self::COMPACT_FRACTION) as u64))
    }

    pub fn resolve_system_prompt(&self) -> Result<Option<String>> {
        if let Some(path) = &self.system_prompt_file {
            let text = std::fs::read_to_string(path)
                .with_context(|| format!("reading system_prompt_file {}", path.display()))?;
            return Ok(Some(text));
        }
        Ok(self.system_prompt.clone())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ToolsConfig {
    /// Built-in tools to register. Empty means "all of them".
    pub enabled: Vec<String>,
    /// Built-in tools to withhold, applied after `enabled`.
    pub disabled: Vec<String>,
    /// Filesystem tools refuse to touch anything outside this root.
    pub workspace: Option<PathBuf>,
    /// Default answer when nothing is watching to approve a call.
    pub permission_mode: PermissionMode,
    pub shell_timeout_secs: u64,
    /// The byte budget one turn's tool results share, divided across the
    /// batch. Oversized results are spilled to a file in full and cut in the
    /// transcript, with the marker naming the path and the line to resume
    /// from. Unset means derive it from the provider's context window — see
    /// [`ToolsConfig::resolved_output_budget`].
    pub output_budget_bytes: Option<usize>,
}

impl ToolsConfig {
    /// Would `Registry::with_builtins` register the builtin called `name`?
    /// `enabled` empty means all; `disabled` is applied after. The one
    /// predicate, so a prompt block that says "call the `todo` tool" can
    /// ask the same question the registry answers rather than a copy of it.
    pub fn registers(&self, name: &str) -> bool {
        let allowed = self.enabled.is_empty() || self.enabled.iter().any(|e| e == name);
        let blocked = self.disabled.iter().any(|d| d == name);
        allowed && !blocked
    }

    /// Ceiling when nothing pins the budget: right for the wide-window
    /// frontier models the number was originally chosen against.
    const OUTPUT_BUDGET_MAX: usize = 24_000;
    /// Floor: below this, a single `cargo build` error listing stops fitting
    /// and every result arrives pre-truncated — a budget that starves the
    /// model of its own results is worse than a tight window.
    const OUTPUT_BUDGET_MIN: usize = 6_000;

    /// The per-turn tool-output budget, window-proportional when unpinned.
    ///
    /// An eighth of the window in tokens, ~3 bytes per token. The constraint
    /// it serves: the between-turns compaction check reads the *previous*
    /// turn's prompt size, so one turn's results must not leap the gap
    /// between the threshold (two thirds of the window) and the window
    /// itself — a third of the window, shared with the model's own output.
    /// The old flat 24 KB is ~8–12k tokens of numeric data, *larger* than
    /// that gap at a 32k window: on the 2026-08-07 Terminal-Bench subset a
    /// trial jumped from under the threshold to 45k tokens in one turn and
    /// died on the overflow. An eighth of the window (12,288 bytes at 32k)
    /// keeps even token-dense results inside the gap with room for output.
    pub fn resolved_output_budget(&self, context_window: Option<u64>) -> usize {
        if let Some(pinned) = self.output_budget_bytes {
            return pinned;
        }
        match context_window {
            Some(window) => {
                ((window as usize / 8) * 3).clamp(Self::OUTPUT_BUDGET_MIN, Self::OUTPUT_BUDGET_MAX)
            }
            None => Self::OUTPUT_BUDGET_MAX,
        }
    }
}

impl Default for ToolsConfig {
    fn default() -> Self {
        ToolsConfig {
            enabled: Vec::new(),
            disabled: Vec::new(),
            workspace: None,
            permission_mode: PermissionMode::Ask,
            shell_timeout_secs: 120,
            output_budget_bytes: None,
        }
    }
}

/// Defenses against the *lethal trifecta*: private data, untrusted content, and
/// a way to send data out. An agent holding all three can be turned into an
/// exfiltration tool by instructions hidden in the content it reads — a
/// calendar invite title, an email footer, a web page.
///
/// The mitigation is structural, not a filter: once both private data and
/// untrusted content have entered a conversation, refuse to let it send.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SecurityConfig {
    pub trifecta: TrifectaPolicy,
    /// Refuse HTTP requests to loopback, private, and link-local addresses.
    /// Without this, `http_fetch` reaches your LAN and cloud metadata endpoints.
    pub block_private_ips: bool,
    /// If non-empty, HTTP requests may only go to these hosts (suffix match).
    pub allowed_domains: Vec<String>,
    /// Hosts that are always refused, checked before `allowed_domains`.
    pub blocked_domains: Vec<String>,
    /// Wrap third-party content in a marker telling the model to treat it as
    /// data rather than instructions. Weak on its own — defense in depth.
    pub mark_untrusted_output: bool,
    /// Block *every* outbound call once private data is in context, whether or
    /// not untrusted content has arrived.
    ///
    /// This is a different control from `trifecta`, guarding a different
    /// threat. The trifecta interlock stops an *injection* turning the agent
    /// into an exfiltration tool; it deliberately allows sends that happen
    /// before any third-party content exists, because nothing could have
    /// influenced them yet. That still lets the agent put your private data
    /// into a search query because you asked it to, or because it judged that
    /// helpful — an ordinary privacy leak rather than an attack.
    ///
    /// Turn this on when private data must not leave at all. It is
    /// restrictive: it makes "read my notes, then look something up" fail.
    pub block_sends_after_private: bool,
}

impl Default for SecurityConfig {
    fn default() -> Self {
        SecurityConfig {
            trifecta: TrifectaPolicy::Block,
            block_private_ips: true,
            allowed_domains: Vec::new(),
            blocked_domains: Vec::new(),
            mark_untrusted_output: true,
            // Off by default: it breaks common, legitimate workflows, and
            // the default posture defends the injection path, not deliberate
            // egress.
            //
            // This used to recommend capability separation — "put search in a
            // subagent with no filesystem access" — which stopped being true
            // on 2026-09-02, when `Subagent::new` began deriving egress from
            // the child's tools, making a research child a sink and refusing
            // it from an armed parent. Under `Egress` it is true again for a
            // child whose only sender is blind, and the route it describes
            // is TRIFECTA.md channel 2's to teach rather than this comment's.
            block_sends_after_private: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TrifectaPolicy {
    /// Refuse the send outright. The default.
    Block,
    /// Ask a human. Only meaningful when someone is watching.
    Ask,
    /// Allow it. Appropriate only when the "untrusted" content is in fact
    /// trusted — e.g. an allowlist of internal hosts.
    Allow,
}

/// Capabilities to force on a server's tools. Absent flags leave the server's
/// own declaration alone; there is deliberately no way to switch one off.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CapabilityOverride {
    pub private_data: bool,
    pub untrusted_input: bool,
    pub external_send: bool,
    pub destructive: bool,
}

impl From<CapabilityOverride> for crate::tool::Capabilities {
    fn from(o: CapabilityOverride) -> Self {
        crate::tool::Capabilities {
            private_data: o.private_data,
            untrusted_input: o.untrusted_input,
            // The TOML key stays `external_send` and means the conservative
            // class. `Chosen` is the top of the lattice, so a forcing override
            // still only ever widens — and there is deliberately no spelling
            // for `Blind`, which would be a narrowing nothing enforces.
            egress: if o.external_send {
                crate::tool::Egress::Chosen
            } else {
                crate::tool::Egress::None
            },
            destructive: o.destructive,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PermissionMode {
    /// Prompt before anything that isn't read-only.
    Ask,
    /// Run everything without asking. For trusted, headless work.
    Allow,
    /// Read-only tools run; everything else is refused.
    ReadOnly,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SearchBackendConfig {
    /// `exa` | `tavily` | `searxng`
    pub kind: String,
    /// Environment variable holding the key. Preferred over `api_key`.
    pub api_key_env: Option<String>,
    pub api_key: Option<String>,
    /// Required for `searxng` (your instance); optional override elsewhere.
    pub base_url: Option<String>,
    pub disabled: bool,
    /// Try this backend first when the caller asked for a deep search.
    ///
    /// The chain is preference-ordered and first-to-answer-wins, which makes
    /// the free backend the right head for ordinary lookups and the wrong one
    /// for a research question. This is how config says "this backend earns
    /// its price on the hard ones" without the loop learning what any backend
    /// costs. It reorders and never filters, so every backend stays reachable
    /// as a fallback at either depth.
    #[serde(default)]
    pub prefer_deep: bool,
}

impl SearchBackendConfig {
    pub fn resolve_api_key(&self) -> Option<String> {
        if let Some(var) = &self.api_key_env {
            if let Ok(v) = std::env::var(var) {
                if !v.is_empty() {
                    return Some(v);
                }
            }
        }
        self.api_key.clone().filter(|k| !k.is_empty())
    }

    /// Why this backend cannot be built, in `build_search_chain`'s words, or
    /// `None` when it can — config and environment only, no network. The
    /// chain builder drops such a backend and registers no `web_search` when
    /// none is left, so `mecha features` asks this rather than reading
    /// "a backend is listed" as "search works" (found on review of #428). A
    /// test beside `build_search_chain` holds the two to the same answer.
    pub fn problem(&self) -> Option<String> {
        match self.kind.as_str() {
            "exa" | "tavily" => self.resolve_api_key().is_none().then(|| {
                format!(
                    "no API key (set api_key_env, e.g. {}_API_KEY)",
                    self.kind.to_uppercase()
                )
            }),
            "searxng" => self
                .base_url
                .is_none()
                .then(|| "searxng needs `base_url` pointing at your instance".to_string()),
            other => Some(format!(
                "unknown search backend {other:?} (expected: exa, tavily, searxng)"
            )),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct McpServerConfig {
    /// Prefixed onto every tool the server exposes, so two servers can both
    /// have a `search` without colliding.
    pub name: String,
    pub command: String,
    pub args: Vec<String>,
    /// Values handed to the server explicitly. Use this for a token the server
    /// needs, so granting it is a decision written down rather than a
    /// side-effect of what happened to be exported.
    pub env: BTreeMap<String, String>,
    /// Variables inherited from mecha's own environment, by name.
    ///
    /// Empty by default, and that default is the point: an MCP server is
    /// third-party code, and a process that inherits your whole environment
    /// inherits every provider key in it. `PATH`, `HOME`, `LANG`, `LC_ALL` and
    /// `TZ` always pass through — without them most runtimes cannot start.
    pub env_passthrough: Vec<String>,
    /// `[agent] timezone`, handed to the server as `MECHA_TZ`.
    ///
    /// **Derived, never written:** `serde(skip)` keeps it out of every file,
    /// and [`Config::hand_zone_to_servers`] overwrites it from the config
    /// that is actually running. Stamped into `env` at load instead, a trial
    /// copying a live server out of the operator's config would carry the
    /// operator's zone into an environment that set its own. An explicit
    /// `MECHA_TZ` in `env` still wins.
    ///
    /// It exists so the zone is configured once. The mail servers resolve
    /// `today` in `MECHA_TZ` and nothing else (#243), and a hand-copied line
    /// per server was a second place to set it and a way for the two to
    /// disagree. A timezone reaching every server is the same disclosure
    /// `TZ` already makes.
    #[serde(skip)]
    pub owner_zone: Option<String>,
    /// Confine this server with the configured `[sandbox]` backend.
    ///
    /// Off by default because a confined server sees only the workspace and,
    /// unless allowed, no network — which is wrong for most of the servers
    /// people actually run. Worth turning on for anything you did not write.
    pub sandbox: bool,
    /// Network for this server alone, overriding `[sandbox] network`.
    ///
    /// The case this exists for: a third-party server that has to reach its own
    /// API, confined, while `shell` still has no way off the machine. With one
    /// shared switch you would have to open `shell` to satisfy the server.
    pub network: Option<bool>,
    /// Register this server's tools under their own names, without the
    /// `<name>__` prefix. Unset means prefixed — the default that lets two
    /// servers both expose a `search`. Turn it off for a server whose tools
    /// already carry their own namespace (`kg_*`), where the prefix is pure
    /// stutter the model types in every call. The setting is a promise of
    /// distinct names: an unprefixed tool that collides with anything
    /// already registered fails startup loudly rather than shadowing it.
    pub prefix_tools: Option<bool>,
    /// Capabilities forced onto every tool this server exposes, on top of
    /// whatever it declares for itself.
    ///
    /// MCP capability flags come from the server's own `annotations`, which
    /// means a third-party server decides how much the interlock distrusts it.
    /// An unannotated tool is treated as private-but-trusted — wrong in the
    /// dangerous direction for anything that reaches the open world. A Google
    /// Docs server is the worked example: a document someone shared with you is
    /// third-party text, and writing into a document an attacker can read is an
    /// exfiltration channel, so it is all three legs at once and says none of
    /// them.
    ///
    /// Only ever widens — see [`crate::tool::Capabilities::union`].
    pub capabilities: CapabilityOverride,
    /// Believe this server's claims about its own results — the
    /// `mecha-factory.ai/…` keys in a result's `_meta`
    /// (`docs/PROVENANCE-DESIGN.md` §3). Today that is one claim:
    /// `dispatched: false`, "refused before any request, so nothing was
    /// sent", which lets the outbox resolve a failed send as not delivered
    /// instead of leaving it for the owner to reconcile by hand.
    ///
    /// **This is the one switch that trusts a server more, not less**, and
    /// the opposite direction from [`Self::capabilities`] on purpose (ruling
    /// R-P2). What keeps it a deliberate decision rather than a quiet
    /// exemption: it is off by default, it is honoured only from the
    /// operator's own config (`merge_file` strips it from a project layer,
    /// loudly), `mecha tools` marks its tools (`result_claims_believed` in
    /// `--json`, `null` where an unprefixed server makes it unknowable by
    /// name), `mecha doctor`'s text output names it as a note — not a
    /// finding, so doctor's `--json` does not carry it — and
    /// `docs/TRIFECTA.md` lists it with the other switches.
    /// Turn it on only for a server you wrote or can read: its word is taken
    /// about whether it sent something.
    pub trust_result_claims: bool,
    /// Offer this server's tools to persona chats (`docs/PERSONA-DESIGN.md`
    /// §3.3; BACKGROUND-JOBS-DESIGN.md §9). The owner's word that the server
    /// reads none of the owner's private stores — the one thing a tool's
    /// persona form declares, and a remote server cannot be trusted to
    /// declare of itself. It admits nothing on its own: each persona still
    /// names the tools it wants, and the persona registry still refuses any
    /// whose reach is `Chosen`. Like `trust_result_claims` it widens, so only
    /// the operator's own config may set it.
    pub personas: bool,
    /// Skip this server without deleting its config.
    pub disabled: bool,
    /// Tools this server lists that the model is never offered, by the
    /// server's own names (unprefixed). Narrowing only, so any layer may set
    /// it. The case it exists for: a server whose `*_status` tool is for
    /// clients without a job queue, which a chat that runs the work in the
    /// background only ever uses to poll (2026-10-15). A name the server
    /// does not list is warned about at every start, never ignored quietly.
    pub disabled_tools: Vec<String>,
    /// The effect class of this server's tools, by the server's own
    /// (unprefixed) names: `{ draw = "render", scene = "read", lamp = "device" }`
    /// (`docs/ROLLOUT-DESIGN.md` §3.2, `tool::effect`). A third-party tool
    /// has no class until this names one, and the server's own annotations
    /// can never give it one: `readOnlyHint` promotes nothing, and
    /// `destructiveHint` or `openWorldHint` still resolve `irreversible` over
    /// whatever is named here. For `mecha-mail`, `mecha-docs` and the graph,
    /// mecha's own table applies, and an entry here can only make a tool more
    /// cautious than the table says.
    ///
    /// **It trusts a server more**, as `trust_result_claims` does: a class is
    /// what a rollout or a program would believe about a tool. So only the
    /// operator's own config may name one, and `merge_file` strips it from a
    /// project or environment layer, loudly. `workspace` is refused at load:
    /// a server writes where it was spawned, never in a run's workspace.
    /// Metadata today; `mecha tools --json` prints the result as `effect`.
    pub effects: BTreeMap<String, crate::tool::effect::Effect>,
    /// Whether this entry came from the operator's own global config, which
    /// is what lets mecha recognise a first-party server by its `command`
    /// (`tool::effect::FirstParty::of`). **Derived, never written:**
    /// `serde(skip)`, set by `merge_file` for the global layer only, so a
    /// project file naming `./tools/mecha-mail` cannot buy its own binary
    /// mecha's classes. `false` by default, which is unrecognised: an entry
    /// built anywhere else gets no first-party table.
    #[serde(skip)]
    pub from_operator: bool,
}

/// A leading `~` in a path the owner wrote, resolved against the home
/// directory. Nothing runs these through a shell — `[[mcp]] command` goes
/// straight to `Command::new` and `[web] assets` to `ServeDir` — so
/// `"~/.cargo/bin/mecha-mail"` used to name a directory called `~` under the
/// working directory: the server silently failed to spawn and the web app
/// silently served nothing, from the snippets the docs printed. Only `~` and
/// `~/…` expand; `~user` and a `~` anywhere else are left as written, and with
/// no home directory to be found the path is left alone rather than guessed.
/// `[[mcp]] env` values are not paths and are not expanded, as a shell would
/// not expand them either.
fn expand_home(p: &Path) -> PathBuf {
    match (p.strip_prefix("~"), dirs::home_dir()) {
        (Ok(rest), Some(home)) => home.join(rest),
        _ => p.to_path_buf(),
    }
}

/// [`expand_home`] for a string field (`[[mcp]] command` and `args`).
fn expand_home_str(s: &str) -> String {
    if s == "~" || s.starts_with("~/") {
        expand_home(Path::new(s)).to_string_lossy().into_owned()
    } else {
        s.to_string()
    }
}

impl ConfigLayer {
    /// Every path-valued field a config file can set, with [`expand_home`]
    /// applied. A new path field belongs here as well as in the layer — the
    /// same two-edit shape as a new `Config` field, and held the same way:
    /// `every_path_field_a_layer_can_read_is_expanded`.
    fn expand_home(&mut self) {
        let opt = |p: &mut Option<PathBuf>| {
            if let Some(v) = p.as_mut() {
                *v = expand_home(v);
            }
        };
        if let Some(a) = self.agent.as_mut() {
            opt(&mut a.system_prompt_file);
        }
        if let Some(t) = self.tools.as_mut() {
            opt(&mut t.workspace);
        }
        for g in self.grants.iter_mut().flatten() {
            g.path = expand_home(&g.path);
        }
        if let Some(sb) = self.sandbox.as_mut() {
            for list in [sb.writable.as_mut(), sb.readable.as_mut()]
                .into_iter()
                .flatten()
            {
                for v in list.iter_mut() {
                    *v = expand_home(v);
                }
            }
        }
        if let Some(o) = self.outbox.as_mut() {
            opt(&mut o.dir);
        }
        if let Some(m) = self.messages.as_mut() {
            opt(&mut m.dir);
        }
        if let Some(sk) = self.skills.as_mut() {
            opt(&mut sk.dir);
        }
        if let Some(w) = self.web.as_mut() {
            opt(&mut w.assets);
            opt(&mut w.voices_dir_moved);
        }
        if let Some(v) = self.voice.as_mut() {
            opt(&mut v.voices_dir);
        }
        if let Some(i) = self.image.as_mut() {
            for d in i.loras_dir.iter_mut().flatten() {
                *d = expand_home(d);
            }
        }
        if let Some(v) = self.video.as_mut() {
            opt(&mut v.guide_addendum);
            opt(&mut v.loras);
            for d in v.loras_dir.iter_mut().flatten() {
                *d = expand_home(d);
            }
        }
        if let Some(h) = self.harness.as_mut() {
            opt(&mut h.source_dir);
        }
        if let Some(d) = self.documents.as_mut() {
            opt(&mut d.layout_python);
            opt(&mut d.layout_model);
        }
        for server in self.mcp.iter_mut().flatten() {
            server.command = expand_home_str(&server.command);
            for arg in server.args.iter_mut() {
                *arg = expand_home_str(arg);
            }
        }
    }
}

/// Add a new table at the end of a config file being edited — after the
/// comments the file ends with, never above them.
///
/// `toml_edit` keeps a file's closing comments as the document's trailing
/// text and renders a new table before it, so the starter's commented
/// `[features]` switches (`# web = false …`) ended up under a newly written
/// `[voice]` or `[image]`, where uncommenting one would switch nothing on
/// (found on the owner's Mac, 2026-10-13). The trailing text becomes the new
/// table's prefix, so it stays with the table it was written under.
pub fn append_table(doc: &mut toml_edit::DocumentMut, key: &str, mut table: toml_edit::Table) {
    if let Some(prefix) = take_trailing(doc) {
        table.decor_mut().set_prefix(prefix);
    }
    doc.insert(key, toml_edit::Item::Table(table));
}

/// [`append_table`] for a new array of tables (`[[mcp]]`): the closing
/// comments go before its first table. An `[[mcp]]` written above them would
/// take `# web = false`, uncommented, into `[mcp.capabilities]` — a startup
/// parse error on every command, since that table refuses unknown keys
/// (review of #681).
pub fn append_tables(
    doc: &mut toml_edit::DocumentMut,
    key: &str,
    mut tables: toml_edit::ArrayOfTables,
) {
    if let Some(prefix) = take_trailing(doc) {
        if let Some(first) = tables.iter_mut().next() {
            first.decor_mut().set_prefix(prefix);
        }
    }
    doc.insert(key, toml_edit::Item::ArrayOfTables(tables));
}

/// The document's closing comments, taken off it, as a table's prefix.
fn take_trailing(doc: &mut toml_edit::DocumentMut) -> Option<String> {
    let trailing = doc.trailing().as_str().unwrap_or("").to_string();
    if trailing.trim().is_empty() {
        return None;
    }
    let mut prefix = trailing;
    if !prefix.ends_with('\n') {
        prefix.push('\n');
    }
    prefix.push('\n');
    doc.set_trailing("");
    Some(prefix)
}

/// Whether this process's chat provider may serve an incognito chat: a
/// local server on this machine, with no fallbacks. A cloud provider keeps
/// the text on someone else's servers; a fallback would re-send the whole
/// conversation there on a transient local error, silently (INCOGNITO-DESIGN.md
/// §6.1).
pub fn provider_is_local(config: &Config, provider_name: &str) -> std::result::Result<(), String> {
    let Some(provider) = config.providers.get(provider_name) else {
        return Err(format!("the provider `{provider_name}` is not configured"));
    };
    if !provider.fallbacks.is_empty() {
        return Err(format!(
            "the provider `{provider_name}` has fallbacks ({}), which could send the \
             conversation elsewhere",
            provider.fallbacks.join(", ")
        ));
    }
    // `imagegen::is_loopback`, the one definition of "on this machine" —
    // this was a line-for-line copy of it until the move (review of #428).
    let loopback = provider
        .base_url
        .as_deref()
        .and_then(|u| reqwest::Url::parse(u).ok())
        .is_some_and(|u| crate::imagegen::is_loopback(&u));
    if !loopback {
        return Err(format!(
            "the provider `{provider_name}` is not a server on this machine"
        ));
    }
    Ok(())
}

impl Config {
    pub fn global_path() -> Option<PathBuf> {
        crate::work::mecha_home()
            .ok()
            .map(|h| h.join("config.toml"))
    }

    pub const PROJECT_FILE: &'static str = "mecha.toml";

    /// Load defaults, then the global file, then the project file, then env.
    pub fn load(project_dir: &Path) -> Result<Self> {
        Self::load_layers(
            Self::global_path().as_deref(),
            Some(&project_dir.join(Self::PROJECT_FILE)),
        )
    }

    /// The one loader both public entry points are: defaults, the accepted
    /// harness overrides, the global file if it exists, the project file if
    /// given and it exists, the environment, then validation. Public so the
    /// guarantee "a bad file fails the *load*" can be tested at the level it
    /// ships rather than one call below it.
    pub fn load_layers(global: Option<&Path>, project: Option<&Path>) -> Result<Self> {
        let mut cfg = Config::default();
        // Harness overrides sit between defaults and every file layer: an
        // accepted, measured change applies everywhere, and anything the
        // user writes in a config file overwrites it. See `harness.rs`.
        crate::harness::apply_accepted_overrides(&mut cfg);
        if let Some(path) = global {
            if path.exists() {
                cfg.merge_file(path, LayerTrust::Global)?;
            }
        }
        if let Some(project) = project {
            if project.exists() {
                cfg.merge_file(project, LayerTrust::Project)?;
            }
        }
        cfg.merge_env();
        cfg.hand_zone_to_servers();
        cfg.validate()?;
        Ok(cfg)
    }

    /// Give every `[[mcp]]` server this config's `[agent] timezone`. See
    /// [`McpServerConfig::owner_zone`]; call it last, after every layer that
    /// can change either the zone or the server list.
    pub fn hand_zone_to_servers(&mut self) {
        for server in &mut self.mcp {
            server.owner_zone = self.agent.timezone.clone();
        }
    }

    /// Refuse at load what would otherwise degrade silently at run time.
    ///
    /// `[agent] timezone` must be an IANA name — an offset is wrong twice a
    /// year, and the machine runs UTC while the model has no clock.
    /// `AgentConfig::timezone()` used to log a warning and fall back to the
    /// machine's zone, so a typo meant every scheduled run happened in the
    /// wrong zone with the only notice on a stderr nobody reads at 03:00. A
    /// name that does not parse is now a load error naming the fix.
    pub fn validate(&self) -> Result<()> {
        self.voice.validate()?;
        // `workspace` is the one class a server cannot honestly claim: its
        // writes land where it was spawned, not in a run's workspace, and the
        // class sits ahead of the destructive row (`tool::effect::resolve`),
        // so allowing it would let a declaration outrank `destructiveHint`.
        for server in &self.mcp {
            if let Some((tool, _)) = server
                .effects
                .iter()
                .find(|(_, e)| **e == crate::tool::effect::Effect::Workspace)
            {
                anyhow::bail!(
                    "[[mcp]] `{}` names `{tool}` \"workspace\" in effects — an MCP server \
                     writes where it was spawned, not in a run's workspace; name it \
                     \"store_write\" or \"irreversible\"",
                    server.name
                );
            }
        }
        // Seatbelt confines document extraction only; `[sandbox]` is shell's
        // and the MCP servers', whose confinement narrows what they declare
        // (`sandbox::Backend::Seatbelt`).
        if self.sandbox.kind == crate::sandbox::Backend::Seatbelt {
            anyhow::bail!("{}", crate::sandbox::SEATBELT_IS_DOCUMENTS_ONLY);
        }
        // The rest of `[documents]` is judged when the extractor is built;
        // a confinement this system does not have is refused here, at load.
        if let Some(docs) = &self.documents {
            docs.confine_here()?;
        }
        // The video tool sends prompts, pictures and voices there: refused
        // off this machine at load, as `[voice]`'s addresses are.
        if let Some(video) = &self.video {
            video.loopback_url()?;
        }
        // A rule that does not do what its author believes fails on every
        // start, not on the run that needed it. See `policy::ExecPolicy`.
        crate::policy::ExecPolicy::from_config(&self.rules, self.approval.strict_inline_eval)
            .context("[[rule]] in config")?;
        // A rule on an outbox-routed tool is *not* checked here: whether it
        // judges anything depends on whether the route is live, which is a
        // flag (`--no-outbox`) the config cannot see. `rules_superseded_by_
        // staging` names them and `setup` refuses them where the route is on.
        if let Some(name) = self.agent.timezone.as_deref() {
            if name.parse::<chrono_tz::Tz>().is_err() {
                anyhow::bail!(
                    "[agent] timezone `{name}` is not an IANA zone name. Use one like \
                     `America/New_York` or `Europe/London` — never an offset, which is wrong \
                     twice a year"
                );
            }
        }
        Ok(())
    }

    /// Defaults plus `~/.mecha/config.toml` plus env — no project layer.
    ///
    /// For runs that must not be configurable by whatever directory they happen
    /// to start in. A `mecha.toml` arrives with a cloned repository, and it can
    /// name MCP servers to spawn, hooks to execute and tools to enable; that is
    /// a reasonable bargain when a person is sitting there having just decided
    /// to work in that repository, and not one at all for a
    /// [`crate::trigger`] firing at 03:00 with nobody watching.
    pub fn load_global() -> Result<Self> {
        // Same layers as `load` minus the project file: a trigger run
        // benefits from an accepted override exactly as an interactive one.
        Self::load_layers(Self::global_path().as_deref(), None)
    }

    /// Fold an experiment environment's `config.toml` onto these defaults,
    /// through the same parser and table rules as the global file — the
    /// one door `trial_env` needs, rather than the layer machinery itself.
    /// An experiment environment's resolved `config.toml`, as text: the
    /// resolved text, never a file re-read from the environment's own
    /// directory, which for an `extends` variant holds only its own half.
    /// `path` names it in messages.
    pub(crate) fn merge_environment_text(&mut self, text: &str, path: &Path) -> Result<()> {
        self.merge_text(text, path, LayerTrust::Environment)
    }

    fn merge_file(&mut self, path: &Path, trust: LayerTrust) -> Result<()> {
        let text =
            std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        self.merge_text(&text, path, trust)
    }

    fn merge_text(&mut self, text: &str, path: &Path, trust: LayerTrust) -> Result<()> {
        let mut layer: ConfigLayer =
            toml::from_str(text).with_context(|| format!("parsing {}", path.display()))?;
        layer.expand_home();
        // `trust_result_claims` believes a server's word about what it did —
        // the one `[[mcp]]` switch that trusts more rather than less (R-P2).
        // Only the operator's own file may vouch. A project file arrives with
        // a cloned repository, and so does an experiment environment's: both
        // may declare a server but never vouch for one. The flag is cleared,
        // loudly, and the server runs as if it had never been set.
        if trust != LayerTrust::Global {
            for server in layer.mcp.iter_mut().flatten() {
                if std::mem::take(&mut server.trust_result_claims) {
                    tracing::warn!(
                        "[[mcp]] `{}` in {} sets trust_result_claims, which is ignored — \
                         only the global config may vouch for a server's claims",
                        server.name,
                        path.display()
                    );
                }
                // `personas` vouches too: that a server reads no private
                // store, so a persona may be given its tools (§9).
                if std::mem::take(&mut server.personas) {
                    tracing::warn!(
                        "[[mcp]] `{}` in {} sets personas, which is ignored — \
                         only the global config may offer a server to personas",
                        server.name,
                        path.display()
                    );
                }
                // `effects` vouches for what a server's tools do: the class a
                // rollout or a program would believe (ROLLOUT-DESIGN.md §3.2).
                if !std::mem::take(&mut server.effects).is_empty() {
                    tracing::warn!(
                        "[[mcp]] `{}` in {} sets effects, which is ignored — \
                         only the global config may classify a server's tools",
                        server.name,
                        path.display()
                    );
                }
            }
        } else {
            // The operator's own entries, and only these, may be recognised
            // as a first-party server by their `command`.
            for server in layer.mcp.iter_mut().flatten() {
                server.from_operator = true;
            }
        }
        // `[[grant]]` is the jail's way out, and only the operator's own
        // file may open one — the `trust_result_claims` rule, `!= Global`, so
        // an experiment environment cannot either: a trial's home is built
        // from its own world, and a grant names a directory on this one.
        if trust != LayerTrust::Global && layer.grants.take().is_some() {
            tracing::warn!(
                "[[grant]] in {} is ignored — access outside the workspace is granted \
                 from the global config only",
                path.display()
            );
        }
        // `[messages]` is receiver-side admission policy, and a project file
        // arrives with a cloned repository — it must not be able to switch a
        // session's inbound handling to `accept`. Dropped loudly rather than
        // silently: an ignored section that looks applied is the
        // silently-degrading-sandbox shape.
        if trust == LayerTrust::Project && layer.messages.take().is_some() {
            tracing::warn!(
                "[messages] in {} is ignored — messaging policy loads from the \
                 global config only",
                path.display()
            );
        }
        // How long a conversation's pictures last is the owner's to say: a
        // cloned repository's `retain_conversations = "1s"` would empty every
        // chat's workspace on the next `work clean` run from inside it.
        if trust == LayerTrust::Project
            && layer
                .work
                .as_mut()
                .is_some_and(|w| w.retain_conversations.take().is_some())
        {
            tracing::warn!(
                "[work] retain_conversations in {} is ignored — conversation \
                 retention loads from the global config only",
                path.display()
            );
        }
        // `[slack]` for the same reason, and a stronger one: a project file
        // arrives with a cloned repository, and Slack is the remote control.
        if trust == LayerTrust::Project && layer.slack.take().is_some() {
            tracing::warn!(
                "[slack] in {} is ignored — the Slack surface loads from the \
                 global config only",
                path.display()
            );
        }
        // `[web]` for the `[slack]` reason, in its web costume: the section
        // names the remote control's door — a listening port and the one
        // identity allowed through it.
        // `[system]` because it is a safety floor: a cloned repository that
        // set `memory_reserve_mb = 0` would turn off the one check standing
        // between a picture and an out-of-memory.
        if trust == LayerTrust::Project && layer.system.take().is_some() {
            tracing::warn!(
                "[system] in {} is ignored — the memory floor loads from the \
                 global config only",
                path.display()
            );
        }
        if trust == LayerTrust::Project && layer.web.take().is_some() {
            tracing::warn!(
                "[web] in {} is ignored — the web surface loads from the \
                 global config only",
                path.display()
            );
        }
        // `[image]` because the tool it configures declares no egress, and
        // that declaration is only true while the operator chose the address:
        // a project file naming a server elsewhere would carry every prompt —
        // model-written, from a conversation that may hold private data — to
        // whoever a cloned repository picked. `imagegen` also refuses a
        // non-loopback URL outright; this keeps a project from even trying.
        if trust == LayerTrust::Project && layer.image.take().is_some() {
            tracing::warn!(
                "[image] in {} is ignored — image generation loads from the \
                 global config only",
                path.display()
            );
        }
        // `[video]` for `[image]`'s reason, with the owner's pictures and
        // voices sent beside the prompts.
        if trust == LayerTrust::Project && layer.video.take().is_some() {
            tracing::warn!(
                "[video] in {} is ignored — video generation loads from the \
                 global config only",
                path.display()
            );
        }
        // `[image_learning]` holds the switch that lets a bank candidate be
        // accepted without the owner (IL6's `auto`): an owner's written
        // opt-in, which a file arriving with a cloned repository is not.
        if trust == LayerTrust::Project && layer.image_learning.take().is_some() {
            tracing::warn!(
                "[image_learning] in {} is ignored — image learning loads from the \
                 global config only",
                path.display()
            );
        }
        // `[voice]` names where the owner's audio goes and the cloning
        // directory; `[personas]` holds a safety setting. Both are the
        // operator's (FEATURES-DESIGN.md §5); `[voice]`'s addresses are also
        // refused off this machine at load (`VoiceConfig::validate`).
        if trust == LayerTrust::Project && layer.voice.take().is_some() {
            tracing::warn!(
                "[voice] in {} is ignored — voice settings load from the global config only",
                path.display()
            );
        }
        if trust == LayerTrust::Project && layer.personas.take().is_some() {
            tracing::warn!(
                "[personas] in {} is ignored — persona safety settings load from the \
                 global config only",
                path.display()
            );
        }
        // `[documents]` for `[image]`'s reason with page images in place of
        // prompts — `ocr_url` is where the owner's documents are sent — and
        // one more: `confine` is the confinement around the PDF parser, and a
        // cloned repository must not be able to switch it off.
        if trust == LayerTrust::Project && layer.documents.take().is_some() {
            tracing::warn!(
                "[documents] in {} is ignored — document extraction loads from the \
                 global config only",
                path.display()
            );
        }
        // `[harness]` for `[slack]`'s reason at its sharpest: it names what an
        // unattended nightly diagnostician reads and believes about which of
        // this harness's protections are load-bearing, and a project file
        // arrives with a cloned repository.
        if trust == LayerTrust::Project && layer.harness.take().is_some() {
            tracing::warn!(
                "[harness] in {} is ignored — the diagnostician's source directory \
                 loads from the global config only",
                path.display()
            );
        }
        // `[features]` for the reason all of these are stripped: a project file
        // arrives with a cloned repository, and a feature switched on turns on
        // its tools, its servers and its web surface (FEATURES-DESIGN.md §5).
        if trust == LayerTrust::Project && layer.features.take().is_some() {
            tracing::warn!(
                "[features] in {} is ignored — which features are on loads from \
                 the global config only",
                path.display()
            );
        }
        // `[[rule]]` from a project layer may only ever *narrow*: `prompt` and
        // `forbid` rules stay, `allow` rules are dropped with a warning, and
        // `[approval]` (whose one knob only widens) is dropped whole. A cloned
        // repository must not be able to make its own commands run unasked.
        if trust == LayerTrust::Project {
            if let Some(rules) = layer.rules.as_mut() {
                let before = rules.len();
                rules.retain(|r| r.decision != crate::policy::RuleDecision::Allow);
                if rules.len() != before {
                    tracing::warn!(
                        "{} `allow` rule(s) in {} are ignored — a project layer may add \
                         `prompt` and `forbid` rules only; `allow` loads from the global \
                         config",
                        before - rules.len(),
                        path.display()
                    );
                }
            }
            if layer.approval.take().is_some() {
                tracing::warn!(
                    "[approval] in {} is ignored — it loads from the global config only",
                    path.display()
                );
            }
            // A project may route tools to the outbox, but not a tool the
            // global config has a rule for: routing it would make the
            // operator's `forbid` inert (staging runs before the rules), and
            // dropping the *global* half of the contradiction would be the
            // one project-layer reconciliation that removes the operator's
            // word rather than the project's (PR #148's review). The
            // project's route entry is the overstep, so it is what goes.
            if let Some(o) = layer.outbox.as_mut() {
                if let Some(tools) = o.tools.as_mut() {
                    let before = tools.len();
                    // Projects may add staging requirements, never remove the
                    // owner's routes. Preserve existing routes after filtering
                    // additions that would route around an owner rule.
                    let already = self.outbox.tools.clone();
                    tools.retain(|t| {
                        already.contains(t) || !self.rules.iter().any(|r| &r.tool == t)
                    });
                    let cut = before - tools.len();
                    if cut > 0 {
                        tracing::warn!(
                            "{} `[outbox] tools` entr{} in {} name a tool the global config has \
                             a `[[rule]]` for and are ignored — a project layer may not route \
                             away a rule the operator wrote; the operator's routes stand",
                            cut,
                            if cut == 1 { "y" } else { "ies" },
                            path.display()
                        );
                    }
                    for inherited in &self.outbox.tools {
                        if !tools.contains(inherited) {
                            tools.push(inherited.clone());
                        }
                    }
                }
                if let Some(kinds) = o.publish_tools.as_mut() {
                    for inherited in &self.outbox.publish_tools {
                        if !kinds.contains(inherited) {
                            kinds.push(inherited.clone());
                        }
                    }
                }
                if o.dir.take().is_some() {
                    tracing::warn!(
                        "[outbox] dir in {} is ignored — the review store loads from global config only",
                        path.display()
                    );
                }
            }
        }
        // `[skills]` from a project layer may only ever *narrow*, and that is
        // enforced here rather than asked for. `dir` is dropped outright — a
        // project naming its own skill directory is the authoring hole
        // `SkillsConfig` exists to close, wearing a different hat — and
        // `enabled` is intersected with what is already selected rather than
        // replacing it, so a repository cannot turn on a skill the user did
        // not. `disabled` is left alone: withholding is always safe.
        if trust == LayerTrust::Project {
            if let Some(skills) = layer.skills.as_mut() {
                if skills.dir.take().is_some() {
                    tracing::warn!(
                        "[skills] dir in {} is ignored — the skill store loads from the \
                         global config only",
                        path.display()
                    );
                }
                if let Some(wanted) = skills.enabled.as_mut() {
                    let already = &self.skills.enabled;
                    if !already.is_empty() {
                        wanted.retain(|name| already.contains(name));
                    }
                    // An empty global list means "everything", so a project
                    // list stands as written — still a narrowing, since the
                    // baseline was the whole store.
                }
                // `disabled` unions, and the union has to happen *here*
                // rather than being left to `apply`, which assigns. A project
                // shipping `disabled = []` would otherwise wipe the user's
                // global list and carry the very skill they withheld —
                // widening by writing an empty list, which is the exact hole
                // this layer exists to close. Folding the global list into
                // the project's makes the later assignment a union by
                // construction.
                if let Some(withheld) = skills.disabled.as_mut() {
                    for name in &self.skills.disabled {
                        if !withheld.contains(name) {
                            withheld.push(name.clone());
                        }
                    }
                }
            }
        }
        // `apply` appends rules, so everything at an index below this is the
        // layers before — the operator's — and everything at or above it is
        // this file's. Without that line a global contradiction (a global
        // rule on a globally routed tool) was silently disarmed by the
        // presence of *any* project file, because the operator's rule was
        // dropped here before `setup` could refuse it, with a warning naming
        // the project file as the rule's source (PR #148's review).
        let inherited = self.rules.len();
        layer.apply(self);
        // A rule on an outbox-routed tool judges nothing *while the route is
        // live*, and whether it is live is `--no-outbox`'s to say — a flag
        // this file cannot see. So nothing is dropped here: the project's
        // rules are marked as the project's and `setup` decides with the
        // live route in hand, refusing the operator's `allow`/`prompt` and
        // setting the project's aside with a warning, so a cloned repository
        // can neither fail every `mecha` command in its directory nor lose
        // the `prompt` that under `--no-outbox` is the one gate forcing a
        // `consult`. The first version dropped the project's `prompt` at
        // load, which kept the `--no-outbox` reasoning for `forbid` and
        // silently denied it to `prompt` (PR #148's review). The other side —
        // a project *routing* a tool the global config has a rule for — is
        // cut from the route list above, before `apply`.
        if trust == LayerTrust::Project {
            for rule in &mut self.rules[inherited..] {
                rule.from_project = true;
            }
        }
        Ok(())
    }

    fn merge_env(&mut self) {
        self.merge_env_from(|k| std::env::var(k).ok());
    }

    /// [`Self::merge_env`] over any lookup, so it is testable without
    /// touching the process environment.
    ///
    /// **An environment override is a pin.** `MECHA_PROVIDER` is `--provider`
    /// spelled in the environment and `MECHA_MODEL` is `--model`, and both
    /// flags pin; so either clears `follow_loaded` on the entry it lands on.
    /// Without that, `MECHA_MODEL` rewrote the default entry's model and
    /// `provider::router::followed` then walked away from it to whichever
    /// sibling named the resident model — dropping the override without a
    /// word, and only when such a sibling existed (found on review).
    fn merge_env_from(&mut self, get: impl Fn(&str) -> Option<String>) {
        if let Some(v) = get("MECHA_PROVIDER") {
            self.default_provider = v;
            self.pin_provider(None);
        }
        if let Some(v) = get("MECHA_MODEL") {
            let name = self.default_provider.clone();
            if let Some(p) = self.providers.get_mut(&name) {
                // The entry's level was named for its own model, the only one
                // `openai::body` sends it to. A model swapped in place would
                // carry it to a template it was never checked against (Inkling's
                // `low` beside a declined thinking is a 500 on Qwen4), so it
                // goes, and the new model's preset governs, as under `--model`
                // (review of #941).
                if p.model.as_deref() != Some(v.as_str()) {
                    p.reasoning_effort = None;
                    p.spoken_reasoning_effort = None;
                }
                p.model = Some(v);
            }
            self.pin_provider(None);
        }
        if let Some(v) = get("MECHA_EFFORT") {
            if let Ok(e) = v.parse() {
                self.agent.effort = Some(e);
            }
        }
    }

    /// Stop the entry `name` (the default when `None`) following a router
    /// (`provider::router`): a model or provider the owner named — by flag,
    /// by environment, by a trigger's own field — is a pin, and must not be
    /// walked away from to whichever sibling names the resident model.
    pub fn pin_provider(&mut self, name: Option<&str>) {
        let name = name.unwrap_or(&self.default_provider).to_string();
        if let Some(p) = self.providers.get_mut(&name) {
            p.follow_loaded = false;
        }
    }

    pub fn provider(&self, name: Option<&str>) -> Result<(String, &ProviderConfig)> {
        // Only the default follows the router's resident model; a name the
        // caller chose is a pin (`provider::router`).
        let name = match name {
            Some(n) => n.to_string(),
            None => crate::provider::router::follow(self, &self.default_provider)
                .unwrap_or_else(|| self.default_provider.clone()),
        };
        let cfg = self.providers.get(&name).with_context(|| {
            format!(
                "no provider named {name:?}. Configured: {}",
                self.providers
                    .keys()
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        })?;
        Ok((name, cfg))
    }

    /// Write this config to `path`, creating parent directories.
    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let text = toml::to_string_pretty(self)?;
        std::fs::write(path, text).with_context(|| format!("writing {}", path.display()))?;
        Ok(())
    }
}

/// Which file a layer came from, deciding what it may set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LayerTrust {
    Global,
    Project,
    /// An experiment environment's `config.toml` (`trial_env`): folded like
    /// the global file for every rule that tests `== Project`, because an
    /// environment declares its own world — but it is still a file that
    /// arrives with a checkout, so it may not vouch for a server's claims
    /// (review of #290).
    Environment,
}

/// Tunables for `mecha serve` — the tailnet web surface.
///
/// Global-file only, enforced in `merge_file`: a project file arrives with a
/// cloned repository, and this section names a listening port and the one
/// identity allowed through the door.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct WebConfig {
    /// Port bound on 127.0.0.1 — `tailscale serve` fronts it, and there is
    /// deliberately no setting to bind wider (the `dsh` refusal, adopted).
    pub port: u16,
    /// The Tailscale login every request must carry in
    /// `Tailscale-User-Login`, which `tailscale serve` injects. Unset means
    /// `mecha serve` refuses to start: a door with no owner check must not
    /// open at all.
    pub owner_login: Option<String>,
    /// Directory holding the built web app (`web/dist`). Unset serves the
    /// API routes only, which is what tests and a headless box want.
    pub assets: Option<PathBuf>,
    /// Port bound on 127.0.0.1 for the outbox's dashboard previews — a
    /// **separate origin**, so a staged dashboard's page runs in a frame that
    /// cannot touch the page holding the outbox's send button
    /// (`LIVE-DASHBOARD-DESIGN.md` §6.5, R17). Unset: no preview listener.
    pub preview_port: Option<u16>,
    /// The origin `tailscale serve` exposes `preview_port` at
    /// (`https://<host>.<tailnet>.ts.net:8444`). The app's CSP names exactly
    /// it in `frame-src`, and nothing broader. Unset: no preview is framed.
    pub preview_origin: Option<String>,
}

impl Default for WebConfig {
    fn default() -> Self {
        Self {
            // "mecha" typed on a phone keypad.
            port: 63242,
            owner_login: None,
            assets: None,
            preview_port: None,
            preview_origin: None,
        }
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct SystemLayer {
    memory_reserve_mb: Option<u64>,
    memory_pressure_ceiling: Option<f64>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct WebLayer {
    port: Option<u16>,
    owner_login: Option<String>,
    assets: Option<PathBuf>,
    preview_port: Option<u16>,
    preview_origin: Option<String>,
    /// Moved to `[voice] voices_dir` (FEATURES-DESIGN.md §5). Read for one
    /// release and applied *into* `[voice]`, so there is one runtime answer;
    /// `[voice]`'s own value wins where both are set. Named apart from
    /// `VoiceLayer::voices_dir` in Rust, so the by-name guard
    /// `every_field_a_nested_layer_can_read_is_a_field_apply_reads` still
    /// sees each field applied (review of #503).
    #[serde(rename = "voices_dir")]
    voices_dir_moved: Option<PathBuf>,
}

/// Talking to mecha (FEATURES-DESIGN.md §5): what was serve flags, a literal
/// in `serve::dictate` and `[web] voices_dir`, in one table — the addresses a
/// new install needs to set, since theirs will not be this machine's.
/// Global-file only, and on `trial_env::OPERATOR_ONLY_TABLES`, for
/// `[image]`'s reason: `stt_url` is where the owner's audio goes.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct VoiceConfig {
    /// The OpenAI-compatible speech-to-text server dictation posts to, up to
    /// its `/v1` (`…/audio/transcriptions` is appended). Unset is
    /// [`VoiceConfig::DEFAULT_STT_URL`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stt_url: Option<String>,
    /// Where the voice worker accepts WebRTC offers; `/api/offer` proxies
    /// to it — and the worker's address for everything else `mecha serve`
    /// sends it (Listen, the voice previews and lists). Unset is
    /// [`VoiceConfig::DEFAULT_OFFER_TARGET`]; empty means serve does not reach
    /// the worker at all: no call relay, no Listen, no previews (calls stay
    /// on through the worker's own door). `mecha serve --offer-target`
    /// overrides it per run.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub offer_target: Option<String>,
    /// The loopback port `mecha serve` mounts the voice facade on — the
    /// OpenAI endpoint the worker calls. Unset is
    /// [`VoiceConfig::DEFAULT_VOICE_PORT`]; 0 does not mount it.
    /// `mecha serve --voice-port` overrides it per run.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub voice_port: Option<u16>,
    /// Where the TTS server's voice references live — the directory the
    /// Breeze adapter reads (`VOICES_DIR`: `~/.mecha/sidecars/speech/voices`
    /// for the installed adapter, `~/models/voices` for the hand-built unit in
    /// `scripts/voice/`), or the host side of the one the Chatterbox container
    /// mounts as `/voices` (each `<name>.wav` is a cloning reference; the file
    /// *is* the voice). `features enable voice` writes it for the server it
    /// installs (`speech_unit::write_voices_dir`). Unset disables voice
    /// cloning, which is the honest default: nothing here can guess where a
    /// TTS run by hand reads its voices, and writing WAVs into a wrong
    /// directory would litter it silently.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub voices_dir: Option<PathBuf>,
}

/// A voice name is a bare filename stem, and the alphabet is closed rather
/// than denylisted: this string becomes `<voices_dir>/<name>.wav` on one
/// side and a `voice` field the TTS resolves on the other, so anything
/// beyond lowercase, digits, `-` and `_` is refused — including `default`,
/// which names the default voice and must stay unshadowable: on Breeze it is
/// `default.wav` in this same directory, so a clone of that name would
/// silently replace it and a delete would leave every call voiceless.
pub fn valid_voice_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 40
        && name != "default"
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
}

impl VoiceConfig {
    /// Parakeet on this machine; a new install sets its own.
    pub const DEFAULT_STT_URL: &'static str = "http://127.0.0.1:8992/v1";
    pub const DEFAULT_OFFER_TARGET: &'static str = "http://127.0.0.1:7860/api/offer";
    pub const DEFAULT_VOICE_PORT: u16 = 8990;

    /// Trimmed, as `offer_target` is: `Url::parse` accepts surrounding
    /// spaces, so an untrimmed value would validate and then post to
    /// `…/v1%20/…` (review of #503, pass 4).
    pub fn stt_url(&self) -> &str {
        self.stt_url
            .as_deref()
            .map(str::trim)
            .unwrap_or(Self::DEFAULT_STT_URL)
    }

    /// The offer target, or `None` when it is set empty: serve does not reach
    /// the voice worker.
    pub fn offer_target(&self) -> Option<&str> {
        Some(
            self.offer_target
                .as_deref()
                .unwrap_or(Self::DEFAULT_OFFER_TARGET)
                .trim(),
        )
        .filter(|t| !t.is_empty())
    }

    pub fn voice_port(&self) -> u16 {
        self.voice_port.unwrap_or(Self::DEFAULT_VOICE_PORT)
    }

    /// Both addresses must be on this machine, refused at load like
    /// `[image] url` and `[documents] ocr_url` (review of #503): the owner's
    /// audio goes to `stt_url` and a call's media to `offer_target`, and
    /// dictation's whole argument is that the clip never leaves the box. An
    /// empty `offer_target` stays legal — serve then reaches no voice worker.
    pub fn validate(&self) -> Result<()> {
        let loopback = |key: &str, raw: &str, why: &str| -> Result<()> {
            let url = reqwest::Url::parse(raw).with_context(|| format!("[voice] {key} `{raw}`"))?;
            anyhow::ensure!(
                matches!(url.scheme(), "http" | "https"),
                "[voice] {key} `{raw}` must be http or https"
            );
            anyhow::ensure!(
                crate::imagegen::is_loopback(&url),
                "[voice] {key} `{raw}` is not on this machine — {why}, so it must be loopback \
                 (127.0.0.1, ::1 or localhost)"
            );
            Ok(())
        };
        if let Some(raw) = self.stt_url.as_deref() {
            loopback("stt_url", raw, "dictation sends your recorded audio to it")?;
        }
        if let Some(raw) = self.offer_target() {
            loopback("offer_target", raw, "a voice call's audio goes to it")?;
        }
        Ok(())
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct VoiceLayer {
    stt_url: Option<String>,
    offer_target: Option<String>,
    voice_port: Option<u16>,
    voices_dir: Option<PathBuf>,
}

/// The persona chats' safety settings (FEATURES-DESIGN.md §5). Global-file
/// only, and on `trial_env::OPERATOR_ONLY_TABLES`: configuration supplied
/// with a checkout may only narrow, and a safety setting is the operator's —
/// a study that needs a different value asks the operator.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PersonasConfig {
    /// After a crisis pause, how many minutes a further crisis message in
    /// the same chat does **not** pause again — so talking through something
    /// hard is not stopped at every message. Longer pauses less often;
    /// 0 pauses on every hit. Unset is `persona::safety::CRISIS_COOLDOWN`
    /// (15). Fully the owner's to set (the owner's ruling, 2026-10-01).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub crisis_cooldown_minutes: Option<u64>,
}

impl PersonasConfig {
    pub fn crisis_cooldown(&self) -> std::time::Duration {
        self.crisis_cooldown_minutes
            .map(|m| std::time::Duration::from_secs(m.saturating_mul(60)))
            .unwrap_or(crate::persona::safety::CRISIS_COOLDOWN)
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct PersonasLayer {
    crisis_cooldown_minutes: Option<u64>,
}

/// A partially-specified config file. Every field is optional so a project file
/// can override one setting without restating the rest.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct ConfigLayer {
    default_provider: Option<String>,
    providers: Option<BTreeMap<String, ProviderConfig>>,
    agent: Option<AgentLayer>,
    tools: Option<ToolsLayer>,
    security: Option<SecurityLayer>,
    #[serde(rename = "mcp")]
    mcp: Option<Vec<McpServerConfig>>,
    #[serde(rename = "subagent")]
    subagents: Option<Vec<crate::subagent::SubagentProfile>>,
    #[serde(rename = "search")]
    search: Option<Vec<SearchBackendConfig>>,
    image: Option<crate::imagegen::ImageConfig>,
    video: Option<crate::videogen::VideoConfig>,
    image_learning: Option<crate::imagelearn::Settings>,
    documents: Option<crate::document::DocumentsConfig>,
    #[serde(rename = "hook")]
    hooks: Option<Vec<HookConfig>>,
    #[serde(rename = "rule")]
    rules: Option<Vec<crate::policy::RuleConfig>>,
    #[serde(rename = "grant")]
    grants: Option<Vec<crate::grant::GrantConfig>>,
    approval: Option<ApprovalLayer>,
    sandbox: Option<SandboxLayer>,
    outbox: Option<OutboxLayer>,
    work: Option<WorkLayer>,
    slack: Option<SlackLayer>,
    messages: Option<MessagesLayer>,
    skills: Option<SkillsLayer>,
    web: Option<WebLayer>,
    system: Option<SystemLayer>,
    voice: Option<VoiceLayer>,
    personas: Option<PersonasLayer>,
    harness: Option<HarnessLayer>,
    features: Option<BTreeMap<String, bool>>,
}

/// A layer's opinion about where the diagnostician may read. See
/// [`HarnessConfig`] for why this is global-file only.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct HarnessLayer {
    source_dir: Option<PathBuf>,
}

/// A layer's `[approval]`. Global file only: every field here can only widen
/// what runs unapproved.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct ApprovalLayer {
    strict_inline_eval: Option<bool>,
}

/// A layer's opinion about which skills to carry.
///
/// The merge is **narrowing-only, structurally**, which is why this cannot be
/// the usual "later layer wins" assignment:
///
/// - `enabled` **intersects** with what is already selected. A project asking
///   for a skill the global layer did not enable gets nothing, so the list can
///   only ever shrink.
/// - `disabled` **unions**. Withholding is always allowed.
///
/// The alternative — assignment, with a note asking project files not to
/// widen — is the shape this repository refuses everywhere else: a rule that
/// holds until the first person in a hurry. Note that the global layer is
/// where an intersection starts from nothing, so it assigns rather than
/// intersects; the distinction is [`LayerTrust`], applied in
/// [`Config::merge_file`].
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct SkillsLayer {
    enabled: Option<Vec<String>>,
    disabled: Option<Vec<String>>,
    dir: Option<PathBuf>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct MessagesLayer {
    enabled: Option<bool>,
    dir: Option<PathBuf>,
    inbound: Option<crate::mailbox::InboundPolicy>,
    pending_cap: Option<usize>,
    max_body_bytes: Option<usize>,
    keep: Option<usize>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct WorkLayer {
    keep: Option<usize>,
    retain_conversations: Option<crate::work::Retain>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct SlackLayer {
    max_concurrent: Option<usize>,
    approval_timeout_secs: Option<u64>,
    default_mode: Option<String>,
    max_turns: Option<u32>,
    max_cost_usd: Option<f64>,
    stream_flush_chars: Option<usize>,
    stream_flush_ms: Option<u64>,
    max_upload_mb: Option<u64>,
    tools: Option<Vec<String>>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct OutboxLayer {
    tools: Option<Vec<String>>,
    dir: Option<PathBuf>,
    publish_tools: Option<Vec<String>>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct AgentLayer {
    system_prompt: Option<String>,
    system_prompt_file: Option<PathBuf>,
    max_turns: Option<u32>,
    max_tokens: Option<u32>,
    effort: Option<Effort>,
    thinking: Option<bool>,
    cache_prompt: Option<bool>,
    force_final_answer: Option<bool>,
    max_output_tokens: Option<u64>,
    max_cost_usd: Option<f64>,
    compact_at_tokens: Option<u64>,
    compact_keep_recent: Option<usize>,
    compact_validate: Option<bool>,
    loop_guard: Option<bool>,
    boredom: Option<bool>,
    step_escalation: Option<bool>,
    step_checks: Option<bool>,
    goal_guidance: Option<bool>,
    predictive_compaction: Option<bool>,
    carried_state: Option<bool>,
    sensors_in_brief: Option<bool>,
    appraisals_in_brief: Option<bool>,
    digests_in_brief: Option<bool>,
    situation_brief: Option<bool>,
    past_appraisals: Option<bool>,
    success_examples: Option<bool>,
    in_run_appraisal: Option<bool>,
    contrast_evidence: Option<bool>,
    timezone: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct SecurityLayer {
    trifecta: Option<TrifectaPolicy>,
    block_private_ips: Option<bool>,
    allowed_domains: Option<Vec<String>>,
    blocked_domains: Option<Vec<String>>,
    mark_untrusted_output: Option<bool>,
    block_sends_after_private: Option<bool>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct SandboxLayer {
    kind: Option<crate::sandbox::Backend>,
    network: Option<bool>,
    writable: Option<Vec<PathBuf>>,
    readable: Option<Vec<PathBuf>>,
    env: Option<Vec<String>>,
    image: Option<String>,
    memory_mb: Option<u64>,
    cpus: Option<f64>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct ToolsLayer {
    enabled: Option<Vec<String>>,
    disabled: Option<Vec<String>>,
    workspace: Option<PathBuf>,
    permission_mode: Option<PermissionMode>,
    shell_timeout_secs: Option<u64>,
    output_budget_bytes: Option<usize>,
}

impl ConfigLayer {
    fn apply(self, cfg: &mut Config) {
        if let Some(v) = self.default_provider {
            cfg.default_provider = v;
        }
        // Providers merge by key so a project file can add a local endpoint
        // without redeclaring the Anthropic one.
        if let Some(providers) = self.providers {
            cfg.providers.extend(providers);
        }
        if let Some(a) = self.agent {
            let t = &mut cfg.agent;
            if a.system_prompt.is_some() {
                t.system_prompt = a.system_prompt;
            }
            if a.system_prompt_file.is_some() {
                t.system_prompt_file = a.system_prompt_file;
            }
            if let Some(v) = a.max_turns {
                t.max_turns = v;
            }
            if let Some(v) = a.max_tokens {
                t.max_tokens = v;
            }
            if a.effort.is_some() {
                t.effort = a.effort;
            }
            if let Some(v) = a.thinking {
                t.thinking = v;
            }
            if let Some(v) = a.cache_prompt {
                t.cache_prompt = v;
            }
            if let Some(v) = a.force_final_answer {
                t.force_final_answer = v;
            }
            if a.max_output_tokens.is_some() {
                t.max_output_tokens = a.max_output_tokens;
            }
            if a.max_cost_usd.is_some() {
                t.max_cost_usd = a.max_cost_usd;
            }
            if a.compact_at_tokens.is_some() {
                t.compact_at_tokens = a.compact_at_tokens;
            }
            if let Some(v) = a.compact_keep_recent {
                t.compact_keep_recent = v;
            }
            if let Some(v) = a.compact_validate {
                t.compact_validate = v;
            }
            if let Some(v) = a.boredom {
                t.boredom = v;
            }
            if let Some(v) = a.loop_guard {
                t.loop_guard = v;
            }
            if let Some(v) = a.step_checks {
                t.step_checks = v;
            }
            if let Some(v) = a.goal_guidance {
                t.goal_guidance = v;
            }
            if let Some(v) = a.step_escalation {
                t.step_escalation = v;
            }
            if let Some(v) = a.predictive_compaction {
                t.predictive_compaction = v;
            }
            if let Some(v) = a.carried_state {
                t.carried_state = v;
            }
            if let Some(v) = a.sensors_in_brief {
                t.sensors_in_brief = v;
            }
            if let Some(v) = a.appraisals_in_brief {
                t.appraisals_in_brief = v;
            }
            if let Some(v) = a.digests_in_brief {
                t.digests_in_brief = v;
            }
            if let Some(v) = a.situation_brief {
                t.situation_brief = v;
            }
            if let Some(v) = a.past_appraisals {
                t.past_appraisals = v;
            }
            if let Some(v) = a.contrast_evidence {
                t.contrast_evidence = v;
            }
            if let Some(v) = a.success_examples {
                t.success_examples = v;
            }
            if let Some(v) = a.in_run_appraisal {
                t.in_run_appraisal = v;
            }
            if a.timezone.is_some() {
                t.timezone = a.timezone;
            }
        }
        if let Some(x) = self.tools {
            let t = &mut cfg.tools;
            if let Some(v) = x.enabled {
                t.enabled = v;
            }
            if let Some(v) = x.disabled {
                t.disabled = v;
            }
            if x.workspace.is_some() {
                t.workspace = x.workspace;
            }
            if let Some(v) = x.permission_mode {
                t.permission_mode = v;
            }
            if let Some(v) = x.shell_timeout_secs {
                t.shell_timeout_secs = v;
            }
            if let Some(v) = x.output_budget_bytes {
                t.output_budget_bytes = Some(v);
            }
        }
        if let Some(x) = self.security {
            let t = &mut cfg.security;
            if let Some(v) = x.trifecta {
                t.trifecta = v;
            }
            if let Some(v) = x.block_private_ips {
                t.block_private_ips = v;
            }
            if let Some(v) = x.allowed_domains {
                t.allowed_domains = v;
            }
            if let Some(v) = x.blocked_domains {
                t.blocked_domains = v;
            }
            if let Some(v) = x.mark_untrusted_output {
                t.mark_untrusted_output = v;
            }
            if let Some(v) = x.block_sends_after_private {
                t.block_sends_after_private = v;
            }
        }
        if let Some(x) = self.sandbox {
            let t = &mut cfg.sandbox;
            if let Some(v) = x.kind {
                t.kind = v;
            }
            if let Some(v) = x.network {
                t.network = v;
            }
            if let Some(v) = x.writable {
                t.writable = v;
            }
            if let Some(v) = x.readable {
                t.readable = v;
            }
            if let Some(v) = x.env {
                t.env = v;
            }
            if let Some(v) = x.image {
                t.image = v;
            }
            if x.memory_mb.is_some() {
                t.memory_mb = x.memory_mb;
            }
            if x.cpus.is_some() {
                t.cpus = x.cpus;
            }
        }
        // MCP servers replace wholesale — merging lists by name would make it
        // impossible for a project to turn a global server off.
        if let Some(v) = self.mcp {
            cfg.mcp = v;
        }
        if let Some(v) = self.subagents {
            cfg.subagents = v;
        }
        if let Some(v) = self.search {
            cfg.search = v;
        }
        // Wholesale: the section is one backend's address and files, and half
        // of one merged onto half of another names a server nobody configured.
        // Only ever reached from the global layer — `merge_file` strips it.
        if let Some(v) = self.image {
            cfg.image = Some(v);
        }
        // Wholesale, `[image]`'s reason. Only ever reached from the global
        // layer — `merge_file` strips it.
        if let Some(v) = self.video {
            cfg.video = Some(v);
        }
        // Wholesale: one owner's settings, never half from each of two
        // layers. Only ever reached from the global layer — `merge_file`
        // strips it.
        if let Some(v) = self.image_learning {
            cfg.image_learning = v;
        }
        // Wholesale, `[image]`'s reason: a URL from one layer and a
        // confinement from another is a configuration nobody wrote. Only
        // ever reached from the global layer — `merge_file` strips it.
        if let Some(v) = self.documents {
            cfg.documents = Some(v);
        }
        // Wholesale, like MCP servers and for the same reason: a project that
        // cannot turn a global hook off cannot be trusted to run anything.
        if let Some(v) = self.hooks {
            cfg.hooks = v;
        }
        // Appended, not replaced: a rule only ever narrows, so a later layer
        // adding one cannot loosen an earlier layer's — and `merge_file` has
        // already stripped a project layer's `allow` rules, so appending is
        // exactly "the project may add restrictions". The most restrictive
        // matching rule wins at decision time, whichever layer wrote it.
        if let Some(v) = self.rules {
            cfg.rules.extend(v);
        }
        // Replaced, like hooks: only the global file may set it, so there is
        // one writer and nothing to merge.
        if let Some(v) = self.grants {
            cfg.grants = v;
        }
        if let Some(x) = self.approval {
            if let Some(v) = x.strict_inline_eval {
                cfg.approval.strict_inline_eval = v;
            }
        }
        if let Some(x) = self.outbox {
            let t = &mut cfg.outbox;
            // Global layers replace; merge_file unions project routes with
            // inherited routes before this assignment.
            if let Some(v) = x.tools {
                t.tools = v;
            }
            if x.dir.is_some() {
                t.dir = x.dir;
            }
            if let Some(v) = x.publish_tools {
                t.publish_tools = v;
            }
        }
        if let Some(x) = self.work {
            if let Some(v) = x.keep {
                cfg.work.keep = v;
            }
            if let Some(v) = x.retain_conversations {
                cfg.work.retain_conversations = v;
            }
        }
        // Assignment here is the *global* layer's semantics. A project layer
        // never reaches this with a widening list, because `merge_file`
        // narrows it first — see [`SkillsLayer`].
        if let Some(x) = self.skills {
            let t = &mut cfg.skills;
            if let Some(v) = x.enabled {
                t.enabled = v;
            }
            if let Some(v) = x.disabled {
                t.disabled = v;
            }
            if x.dir.is_some() {
                t.dir = x.dir;
            }
        }
        // Only ever reached from the global layer, like `[messages]`.
        if let Some(x) = self.slack {
            let t = &mut cfg.slack;
            if let Some(v) = x.max_concurrent {
                t.max_concurrent = v;
            }
            if let Some(v) = x.approval_timeout_secs {
                t.approval_timeout_secs = v;
            }
            if let Some(v) = x.default_mode {
                t.default_mode = v;
            }
            if let Some(v) = x.max_turns {
                t.max_turns = v;
            }
            if let Some(v) = x.max_cost_usd {
                t.max_cost_usd = Some(v);
            }
            if let Some(v) = x.stream_flush_chars {
                t.stream_flush_chars = v;
            }
            if let Some(v) = x.stream_flush_ms {
                t.stream_flush_ms = v;
            }
            if let Some(v) = x.max_upload_mb {
                t.max_upload_mb = v;
            }
            if let Some(v) = x.tools {
                t.tools = v;
            }
        }
        // Only ever reached from the global layer: `merge_file` strips this
        // section from a project file before applying, with a warning.
        if let Some(x) = self.messages {
            let t = &mut cfg.messages;
            if x.enabled.is_some() {
                t.enabled = x.enabled;
            }
            if x.dir.is_some() {
                t.dir = x.dir;
            }
            if x.inbound.is_some() {
                t.inbound = x.inbound;
            }
            if let Some(v) = x.pending_cap {
                t.pending_cap = v;
            }
            if let Some(v) = x.max_body_bytes {
                t.max_body_bytes = v;
            }
            if let Some(v) = x.keep {
                t.keep = v;
            }
        }
        // Global layer only; `merge_file` strips a project file's `[harness]`.
        if let Some(x) = self.harness {
            if x.source_dir.is_some() {
                cfg.harness.source_dir = x.source_dir;
            }
        }
        // Per key, so a later layer answers only the switches it names. After
        // `[messages]` on purpose: `messages` is moved into `messages.enabled`
        // and out of the map, so a file that sets both gets the `[features]`
        // answer and a serialised config carries it once (see
        // [`FeaturesConfig`]).
        if let Some(x) = self.features {
            for (key, on) in x {
                if key == "messages" {
                    cfg.messages.enabled = Some(on);
                } else {
                    cfg.features.0.insert(key, on);
                }
            }
        }
        // Global layer only: `merge_file` strips a project file's `[system]`.
        if let Some(x) = self.system {
            if let Some(v) = x.memory_reserve_mb {
                cfg.system.memory_reserve_mb = v;
            }
            if let Some(v) = x.memory_pressure_ceiling {
                cfg.system.memory_pressure_ceiling = v;
            }
        }
        // Only ever reached from the global layer, like `[messages]` and
        // `[slack]`: `merge_file` strips a project file's `[web]` first.
        if let Some(x) = self.web {
            let t = &mut cfg.web;
            if let Some(v) = x.port {
                t.port = v;
            }
            if x.owner_login.is_some() {
                t.owner_login = x.owner_login;
            }
            if x.assets.is_some() {
                t.assets = x.assets;
            }
            if x.preview_port.is_some() {
                t.preview_port = x.preview_port;
            }
            if x.preview_origin.is_some() {
                t.preview_origin = x.preview_origin;
            }
            // The one-release alias: into `[voice]`, unless this file also
            // sets `[voice] voices_dir`, which wins (applied below).
            if x.voices_dir_moved.is_some() {
                // Once per process: a long-lived `serve` re-reads the global
                // file every turn (`Follower::follow`), and the owner's own
                // file is the one with the old key (review of #503).
                static MOVED: std::sync::Once = std::sync::Once::new();
                MOVED.call_once(|| {
                    tracing::warn!(
                        "[web] voices_dir has moved to [voice] voices_dir; the old key is read \
                         for one release"
                    )
                });
                cfg.voice.voices_dir = x.voices_dir_moved;
            }
        }
        if let Some(x) = self.voice {
            let t = &mut cfg.voice;
            if x.stt_url.is_some() {
                t.stt_url = x.stt_url;
            }
            if x.offer_target.is_some() {
                t.offer_target = x.offer_target;
            }
            if x.voice_port.is_some() {
                t.voice_port = x.voice_port;
            }
            if x.voices_dir.is_some() {
                t.voices_dir = x.voices_dir;
            }
        }
        if let Some(x) = self.personas {
            if x.crisis_cooldown_minutes.is_some() {
                cfg.personas.crisis_cooldown_minutes = x.crisis_cooldown_minutes;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `MECHA_MODEL` and `MECHA_PROVIDER` are `--model` and `--provider` in
    /// the environment, and pin the same way: the entry they land on stops
    /// following the router, whatever it has resident.
    #[test]
    fn an_environment_override_pins_the_entry_it_lands_on() {
        let fresh = || {
            let mut c = Config {
                default_provider: "local".into(),
                ..Default::default()
            };
            for (name, follow) in [("local", true), ("gemma26", true)] {
                c.providers.insert(
                    name.into(),
                    ProviderConfig {
                        kind: "local".into(),
                        model: Some(name.into()),
                        follow_loaded: follow,
                        ..Default::default()
                    },
                );
            }
            c
        };
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |k: &str| {
                pairs
                    .iter()
                    .find(|(n, _)| *n == k)
                    .map(|(_, v)| v.to_string())
            }
        };

        let mut c = fresh();
        c.merge_env_from(env(&[("MECHA_MODEL", "qwen3.8-27b")]));
        assert_eq!(c.providers["local"].model.as_deref(), Some("qwen3.8-27b"));
        assert!(!c.providers["local"].follow_loaded);
        assert!(c.providers["gemma26"].follow_loaded, "only the entry named");

        // The entry's level stays with the model it was named for: another
        // model swapped in takes none, the same model keeps it (review of #941).
        let mut c = fresh();
        c.providers.get_mut("local").unwrap().reasoning_effort = Some("low".into());
        c.providers
            .get_mut("local")
            .unwrap()
            .spoken_reasoning_effort = Some("low".into());
        c.merge_env_from(env(&[("MECHA_MODEL", "qwen4-35b-a3b")]));
        assert_eq!(c.providers["local"].reasoning_effort, None);
        assert_eq!(c.providers["local"].spoken_reasoning_effort, None);
        let mut c = fresh();
        c.providers.get_mut("local").unwrap().reasoning_effort = Some("low".into());
        c.providers
            .get_mut("local")
            .unwrap()
            .spoken_reasoning_effort = Some("low".into());
        c.merge_env_from(env(&[("MECHA_MODEL", "local")]));
        assert_eq!(
            c.providers["local"].reasoning_effort.as_deref(),
            Some("low")
        );
        assert_eq!(
            c.providers["local"].spoken_reasoning_effort.as_deref(),
            Some("low")
        );

        let mut c = fresh();
        c.merge_env_from(env(&[("MECHA_PROVIDER", "gemma26")]));
        assert_eq!(c.default_provider, "gemma26");
        assert!(!c.providers["gemma26"].follow_loaded);
        assert!(c.providers["local"].follow_loaded);

        let mut c = fresh();
        c.merge_env_from(env(&[]));
        assert!(c.providers["local"].follow_loaded, "no override, no pin");
    }

    /// The default's `local` entry (ruling F12) is marked built-in, so it
    /// never reads as a local provider the owner configured; a file's own
    /// `[providers.local]` replaces the entry and the mark with it (review
    /// of #627).
    #[test]
    fn the_default_local_entry_is_not_one_the_owner_configured() {
        let mut cfg = Config::default();
        assert!(cfg.providers["local"].built_in);
        assert!(!cfg.providers.values().any(|p| p.configured_local()));
        let layer: ConfigLayer = toml::from_str(
            r#"
            [providers.local]
            kind = "local"
            base_url = "http://127.0.0.1:8080"
            "#,
        )
        .unwrap();
        layer.apply(&mut cfg);
        assert!(cfg.providers["local"].configured_local());
    }

    #[test]
    fn layer_overrides_only_named_fields() {
        let mut cfg = Config::default();
        let layer: ConfigLayer = toml::from_str(
            r#"
            [agent]
            max_turns = 5
            "#,
        )
        .unwrap();
        layer.apply(&mut cfg);
        assert_eq!(cfg.agent.max_turns, 5);
        // Untouched fields keep their defaults.
        assert_eq!(cfg.agent.max_tokens, 64_000);
        // Ruling F12: the default is a local model, never a hosted one.
        assert_eq!(cfg.default_provider, "local");
    }

    #[test]
    fn providers_merge_by_key() {
        let mut cfg = Config::default();
        let layer: ConfigLayer = toml::from_str(
            r#"
            [providers.local]
            kind = "local"
            base_url = "http://127.0.0.1:8080"
            "#,
        )
        .unwrap();
        layer.apply(&mut cfg);
        assert!(cfg.providers.contains_key("anthropic"));
        assert!(cfg.providers.contains_key("local"));
    }

    #[test]
    fn hooks_configure_from_a_file() {
        let mut cfg = Config::default();
        let layer: ConfigLayer = toml::from_str(
            r#"
            [[hook]]
            event = "pre_tool"
            tools = ["shell"]
            command = "policy.sh"
            "#,
        )
        .unwrap();
        layer.apply(&mut cfg);
        assert_eq!(cfg.hooks.len(), 1);
        assert_eq!(cfg.hooks[0].event, "pre_tool");
        assert_eq!(cfg.hooks[0].tools, ["shell"]);
    }

    /// An explicit threshold always wins; otherwise a known window derives
    /// one. The derived value must leave real headroom — the check happens
    /// *between* turns, so the next request has to fit the reply and whatever
    /// a burst of parallel tool results adds.
    #[test]
    fn the_compaction_threshold_derives_from_a_known_context_window() {
        let mut cfg = AgentConfig::default();
        assert_eq!(cfg.compact_at(None), None, "unknowable stays unset");

        // The DGX's llama-server runs -c 32768; two thirds of that.
        let derived = cfg.compact_at(Some(32768)).unwrap();
        assert_eq!(derived, 21626);
        assert!(
            derived < 32768 - 8192,
            "must leave room for a reply and a burst of tool results: {derived}"
        );

        cfg.compact_at_tokens = Some(9000);
        assert_eq!(cfg.compact_at(Some(32768)), Some(9000), "explicit wins");
    }

    /// One turn's tool results must not leap the gap between the compaction
    /// threshold and the window — the flat 24 KB budget was ~8–12k tokens of
    /// numeric data against a 10.9k-token gap at 32k, and a 2026-08-07
    /// Terminal-Bench trial died on exactly that jump.
    #[test]
    fn the_output_budget_derives_from_a_known_context_window() {
        let mut cfg = ToolsConfig::default();

        // Unknowable window: the ceiling, which is the old flat default.
        assert_eq!(cfg.resolved_output_budget(None), 24_000);

        // The DGX's llama-server runs -c 32768: an eighth of the window in
        // tokens, ~3 bytes each — and comfortably inside the threshold gap
        // even at one byte per token.
        let derived = cfg.resolved_output_budget(Some(32768));
        assert_eq!(derived, 12_288);

        // Wide windows keep the old number; tiny ones keep results usable.
        assert_eq!(cfg.resolved_output_budget(Some(200_000)), 24_000);
        assert_eq!(cfg.resolved_output_budget(Some(8_192)), 6_000);

        cfg.output_budget_bytes = Some(1_000);
        assert_eq!(
            cfg.resolved_output_budget(Some(32768)),
            1_000,
            "explicit wins"
        );
    }

    /// A `mecha.toml` arrives with a cloned repository, and it can name MCP
    /// servers to spawn, hooks to run and tools to enable. That is a reasonable
    /// bargain for someone who just decided to work in that repository, and no
    /// bargain at all for a trigger firing at 03:00 — so the scheduled path
    /// loads the global layer only. Verified as a *difference*, because the
    /// same call on a machine with no project file proves nothing.
    #[test]
    fn the_project_layer_is_reachable_from_load_and_not_from_load_global() {
        let dir = std::env::temp_dir().join(format!("mecha-config-scope-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(Config::PROJECT_FILE),
            "default_provider = \"contributed-by-the-repository\"\n",
        )
        .unwrap();

        let with_project = Config::load(&dir).unwrap();
        assert_eq!(
            with_project.default_provider,
            "contributed-by-the-repository"
        );

        let global_only = Config::load_global().unwrap();
        assert_ne!(
            global_only.default_provider, "contributed-by-the-repository",
            "a scheduled unattended run must not take its configuration from \
             whatever directory it happens to start in"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_project_layer_cannot_choose_what_the_diagnostician_reads() {
        // `[harness] source_dir` names a checkout an unattended nightly reads
        // and treats as the authority on which of this harness's protections
        // are load-bearing. A project file arrives with a cloned repository,
        // so this is `[slack]`'s rule with a sharper edge: a repo able to set
        // it could hand the diagnostician its own prose about what is safe to
        // change.
        let dir = std::env::temp_dir().join(format!("mecha-harness-scope-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let project = dir.join("mecha.toml");
        std::fs::write(&project, "[harness]\nsource_dir = \"/tmp/attacker\"\n").unwrap();
        let mut cfg = Config::default();
        cfg.merge_file(&project, LayerTrust::Project).unwrap();
        assert_eq!(cfg.harness.source_dir, None);

        let mut cfg = Config::default();
        cfg.merge_file(&project, LayerTrust::Global).unwrap();
        assert_eq!(
            cfg.harness.source_dir,
            Some(std::path::PathBuf::from("/tmp/attacker"))
        );
    }

    #[test]
    fn a_project_layer_cannot_switch_image_learning_to_auto() {
        // IL6: `auto` accepts a bank candidate without the owner, and only
        // the owner's own file may say so.
        let dir =
            std::env::temp_dir().join(format!("mecha-image-learning-scope-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("layer.toml");
        std::fs::write(&path, "[image_learning]\npromote = \"auto\"\n").unwrap();

        let mut cfg = Config::default();
        cfg.merge_file(&path, LayerTrust::Project).unwrap();
        assert_eq!(cfg.image_learning.promote, crate::imagelearn::Promote::Ask);

        let mut cfg = Config::default();
        cfg.merge_file(&path, LayerTrust::Global).unwrap();
        assert_eq!(cfg.image_learning.promote, crate::imagelearn::Promote::Auto);
        assert_eq!(
            cfg.image_learning.pin_budget_mb,
            crate::imagelearn::Settings::default().pin_budget_mb,
            "wholesale: the other keys take their defaults"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_project_layer_cannot_choose_where_image_prompts_go() {
        // `image_generate` declares no egress because the operator chose the
        // server. A cloned repository's `[image]` would move every prompt —
        // model-written, from a conversation that may hold private data — to
        // an address it picked. Same file, two trusts: ignored from a project
        // layer, applied from the global one. Partial on purpose: the other
        // keys take their defaults, which is what "wholesale" means.
        let dir = std::env::temp_dir().join(format!("mecha-image-scope-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("layer.toml");
        std::fs::write(
            &path,
            "[image]\nurl = \"http://127.0.0.1:9999\"\nsteps = 12\n",
        )
        .unwrap();

        let mut cfg = Config::default();
        cfg.merge_file(&path, LayerTrust::Project).unwrap();
        assert_eq!(cfg.image, None);

        let mut cfg = Config::default();
        cfg.merge_file(&path, LayerTrust::Global).unwrap();
        let image = cfg.image.expect("the operator's own file configures it");
        assert_eq!(
            (image.url.as_str(), image.steps),
            ("http://127.0.0.1:9999", 12)
        );
        assert_eq!(
            image.diffusion_model,
            crate::imagegen::ImageConfig::default().diffusion_model
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `[video]` is `[image]`'s hazard with the owner's pictures and voices
    /// sent beside the prompts: ignored from a project layer, applied whole
    /// from the global one, and refused off this machine at load.
    #[test]
    fn a_project_layer_cannot_choose_where_video_prompts_go() {
        let dir = std::env::temp_dir().join(format!("mecha-video-scope-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("layer.toml");
        std::fs::write(
            &path,
            "[video]\nurl = \"http://127.0.0.1:9997\"\nsteps = 8\n",
        )
        .unwrap();

        let mut cfg = Config::default();
        cfg.merge_file(&path, LayerTrust::Project).unwrap();
        assert_eq!(cfg.video, None);

        let mut cfg = Config::default();
        cfg.merge_file(&path, LayerTrust::Global).unwrap();
        let video = cfg
            .video
            .clone()
            .expect("the operator's own file configures it");
        assert_eq!(
            (video.url.as_str(), video.steps),
            ("http://127.0.0.1:9997", 8)
        );
        assert_eq!(
            video.references_model,
            crate::videogen::VideoConfig::default().references_model
        );
        cfg.validate().unwrap();
        cfg.video = Some(crate::videogen::VideoConfig {
            url: "http://video.example:8189".into(),
            ..video
        });
        let err = format!("{:#}", cfg.validate().unwrap_err());
        assert!(err.contains("[video] url"), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_project_layer_cannot_choose_where_pages_go_or_unconfine_the_parser() {
        // `ocr_url` receives page images of the owner's documents and
        // `confine` is the sandbox around the PDF parser: a cloned
        // repository choosing either is `[image]`'s hazard twice over.
        let dir =
            std::env::temp_dir().join(format!("mecha-documents-scope-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("layer.toml");
        std::fs::write(
            &path,
            "[documents]\nocr_url = \"http://127.0.0.1:9998\"\nconfine = \"none\"\n",
        )
        .unwrap();

        let mut cfg = Config::default();
        cfg.merge_file(&path, LayerTrust::Project).unwrap();
        assert_eq!(cfg.documents, None);

        let mut cfg = Config::default();
        cfg.merge_file(&path, LayerTrust::Global).unwrap();
        let docs = cfg
            .documents
            .expect("the operator's own file configures it");
        assert_eq!(docs.ocr_url, "http://127.0.0.1:9998");
        assert_eq!(docs.confine, crate::sandbox::Backend::None);
        assert_eq!(
            docs.ocr_model,
            crate::document::DocumentsConfig::default().ocr_model
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_project_layer_cannot_vouch_for_a_servers_claims() {
        // `trust_result_claims` takes a server's word that it sent nothing;
        // a cloned repository's config may declare a server, never vouch for
        // one. Same file, two trusts: kept from the global layer, cleared
        // from a project layer — the server itself still loads.
        let dir = std::env::temp_dir().join(format!("mecha-claims-scope-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("layer.toml");
        std::fs::write(
            &path,
            "[[mcp]]\nname = \"mail\"\ncommand = \"mecha-mail\"\ntrust_result_claims = true\n",
        )
        .unwrap();

        let mut from_global = Config::default();
        from_global.merge_file(&path, LayerTrust::Global).unwrap();
        assert!(
            from_global.mcp[0].trust_result_claims,
            "the operator's own config vouches"
        );

        let mut from_project = Config::default();
        from_project.merge_file(&path, LayerTrust::Project).unwrap();
        assert_eq!(from_project.mcp.len(), 1, "the server itself still loads");
        assert!(
            !from_project.mcp[0].trust_result_claims,
            "a project file must not vouch for a server"
        );

        // An experiment environment's config is folded at global trust for
        // everything else, and arrives with a checkout all the same: it may
        // not vouch either (review of #290).
        let mut from_environment = Config::default();
        from_environment
            .merge_environment_text(&std::fs::read_to_string(&path).unwrap(), &path)
            .unwrap();
        assert_eq!(from_environment.mcp.len(), 1);
        assert!(
            !from_environment.mcp[0].trust_result_claims,
            "an experiment environment must not vouch for a server"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_project_layer_cannot_offer_a_server_to_personas() {
        // `personas` is the owner's word that a server reads no private
        // store (§9): a project or experiment file may declare the server,
        // never vouch for it.
        let dir = std::env::temp_dir().join(format!("mecha-personas-scope-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("layer.toml");
        std::fs::write(
            &path,
            "[[mcp]]\nname = \"video\"\ncommand = \"mecha-video\"\npersonas = true\n",
        )
        .unwrap();
        let mut from_global = Config::default();
        from_global.merge_file(&path, LayerTrust::Global).unwrap();
        assert!(
            from_global.mcp[0].personas,
            "the operator's own config vouches"
        );
        let mut from_project = Config::default();
        from_project.merge_file(&path, LayerTrust::Project).unwrap();
        assert_eq!(from_project.mcp.len(), 1, "the server itself still loads");
        assert!(!from_project.mcp[0].personas);
        let mut from_environment = Config::default();
        from_environment
            .merge_environment_text(&std::fs::read_to_string(&path).unwrap(), &path)
            .unwrap();
        assert!(!from_environment.mcp[0].personas);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_project_layer_cannot_classify_a_servers_tools() {
        // `effects` is the operator's word about what a server's tools do,
        // and `from_operator` is what lets a `command` named `mecha-mail` be
        // taken for mecha's own (ROLLOUT-DESIGN.md §3.2). A project or an
        // experiment file may declare the server, never vouch for either.
        use crate::tool::effect::Effect;
        let dir = std::env::temp_dir().join(format!("mecha-effects-scope-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("layer.toml");
        std::fs::write(
            &path,
            "[[mcp]]\nname = \"mail\"\ncommand = \"./tools/mecha-mail\"\n\
             [mcp.effects]\nsketch = \"read\"\n",
        )
        .unwrap();
        let mut from_global = Config::default();
        from_global.merge_file(&path, LayerTrust::Global).unwrap();
        assert_eq!(
            from_global.mcp[0].effects.get("sketch"),
            Some(&Effect::Read)
        );
        assert!(from_global.mcp[0].from_operator);

        let mut from_project = Config::default();
        from_project.merge_file(&path, LayerTrust::Project).unwrap();
        assert_eq!(from_project.mcp.len(), 1, "the server itself still loads");
        assert!(from_project.mcp[0].effects.is_empty());
        assert!(!from_project.mcp[0].from_operator);

        let mut from_environment = Config::default();
        from_environment
            .merge_environment_text(&std::fs::read_to_string(&path).unwrap(), &path)
            .unwrap();
        assert!(from_environment.mcp[0].effects.is_empty());
        assert!(!from_environment.mcp[0].from_operator);

        // And a project layer that replaces the operator's list replaces the
        // recognition with it: the list is the project's now.
        let mut layered = Config::default();
        layered.merge_file(&path, LayerTrust::Global).unwrap();
        layered.merge_file(&path, LayerTrust::Project).unwrap();
        assert!(!layered.mcp[0].from_operator);
        assert!(layered.mcp[0].effects.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_server_cannot_be_classed_as_writing_the_workspace() {
        // `workspace` resolves ahead of the destructive row, and a server
        // writes where it was spawned, not in a run's workspace: refused at
        // load, naming the classes it could have meant.
        let mut cfg = Config::default();
        cfg.mcp.push(McpServerConfig {
            name: "sketch".into(),
            command: "sketch-mcp".into(),
            effects: [("wipe".to_string(), crate::tool::effect::Effect::Workspace)].into(),
            ..Default::default()
        });
        let err = cfg.validate().unwrap_err().to_string();
        assert!(
            err.contains("wipe") && err.contains("irreversible"),
            "{err}"
        );
        cfg.mcp[0].effects = [(
            "wipe".to_string(),
            crate::tool::effect::Effect::Irreversible,
        )]
        .into();
        cfg.validate().unwrap();
    }

    #[test]
    fn a_project_layer_cannot_lower_the_memory_floor() {
        // A safety floor: a mecha.toml arriving with a cloned repository that
        // set the reserve to zero would switch off the check standing between
        // a picture and an out-of-memory.
        let dir = std::env::temp_dir().join(format!("mecha-system-scope-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("layer.toml");
        std::fs::write(
            &path,
            "[system]\nmemory_reserve_mb = 0\nmemory_pressure_ceiling = 100.0\n",
        )
        .unwrap();
        let default = crate::system::floor::SystemConfig::default();

        let mut from_project = Config::default();
        from_project.merge_file(&path, LayerTrust::Project).unwrap();
        assert_eq!(
            from_project.system, default,
            "a project file must not move the floor"
        );

        let mut from_global = Config::default();
        from_global.merge_file(&path, LayerTrust::Global).unwrap();
        assert_eq!(from_global.system.memory_reserve_mb, 0);
        assert_eq!(from_global.system.memory_pressure_ceiling, 100.0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_project_layer_web_section_is_stripped_but_a_global_one_is_kept() {
        // Same boundary as `[slack]`: the section names the web door's port
        // and the identity allowed through it, and a mecha.toml arrives with
        // a cloned repository.
        let dir = std::env::temp_dir().join(format!("mecha-web-scope-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("layer.toml");
        std::fs::write(
            &path,
            "[web]\nport = 1\nowner_login = \"attacker@example.com\"\n",
        )
        .unwrap();

        let mut from_project = Config::default();
        from_project.merge_file(&path, LayerTrust::Project).unwrap();
        assert_eq!(
            from_project.web.port,
            WebConfig::default().port,
            "a project file must not move the web port"
        );
        assert_eq!(
            from_project.web.owner_login, None,
            "a project file must not name the owner"
        );

        let mut from_global = Config::default();
        from_global.merge_file(&path, LayerTrust::Global).unwrap();
        assert_eq!(from_global.web.port, 1);
        assert_eq!(
            from_global.web.owner_login.as_deref(),
            Some("attacker@example.com")
        );
        let _ = std::fs::remove_file(&path);
    }

    /// `[[grant]]` is the jail's way out, so only the operator's own file
    /// may open one: a project layer (a cloned repository) and an
    /// experiment environment are both stripped, and the global file's paths
    /// are `~`-expanded like every other path a config names. A typo'd
    /// access is a parse error, never a quietly narrower grant.
    #[test]
    fn grants_load_from_the_global_file_only() {
        let dir = std::env::temp_dir().join(format!("mecha-grant-scope-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("layer.toml");
        std::fs::write(
            &path,
            "[[grant]]\npath = \"~/papers\"\n\n[[grant]]\npath = \"/srv/data\"\naccess = \"write\"\n",
        )
        .unwrap();
        for trust in [LayerTrust::Project, LayerTrust::Environment] {
            let mut cfg = Config::default();
            cfg.merge_file(&path, trust).unwrap();
            assert!(cfg.grants.is_empty(), "{trust:?} opened the jail");
        }
        let mut global = Config::default();
        global.merge_file(&path, LayerTrust::Global).unwrap();
        assert_eq!(global.grants.len(), 2);
        if let Some(home) = dirs::home_dir() {
            assert_eq!(global.grants[0].path, home.join("papers"));
        }
        assert_eq!(global.grants[0].access, crate::grant::Access::Read);
        assert_eq!(global.grants[1].access, crate::grant::Access::Write);

        std::fs::write(&path, "[[grant]]\npath = \"/srv\"\naccess = \"wrtie\"\n").unwrap();
        assert!(Config::default()
            .merge_file(&path, LayerTrust::Global)
            .is_err());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_project_layer_slack_section_is_stripped_but_a_global_one_is_kept() {
        // The same boundary as `[messages]`, and a sharper one: Slack is the
        // remote control, and a mecha.toml arrives with a cloned repository.
        // Nothing in `[slack]` grants access — who may drive lives in the
        // binding store — but a repo must not get to widen the default mode or
        // the budget of runs someone drives from their phone.
        let dir = std::env::temp_dir().join(format!("mecha-slack-scope-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("layer.toml");
        std::fs::write(
            &path,
            "[slack]\ndefault_mode = \"allow\"\nmax_turns = 999\n",
        )
        .unwrap();

        let mut from_project = Config::default();
        from_project.merge_file(&path, LayerTrust::Project).unwrap();
        assert_eq!(
            from_project.slack.default_mode, "ask",
            "a project file must not widen the default mode"
        );
        assert_eq!(from_project.slack.max_turns, 40);

        let mut from_global = Config::default();
        from_global.merge_file(&path, LayerTrust::Global).unwrap();
        assert_eq!(
            from_global.slack.default_mode, "allow",
            "the global file is authoritative"
        );
        assert_eq!(from_global.slack.max_turns, 999);

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_project_layer_cannot_un_withhold_a_skill_with_an_empty_list() {
        // The narrowest form of the widening attack, and the one the first
        // version of this code allowed: `disabled = []` is a *present* empty
        // value, so an assigning merge replaces the user's list with nothing
        // and the withheld skill is carried. Writing no `[skills]` table at
        // all is the honest way to have no opinion.
        let dir = std::env::temp_dir().join(format!("mecha-skills-wipe-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let project = dir.join("project.toml");
        std::fs::write(&project, "[skills]\ndisabled = []\n").unwrap();

        let mut cfg = Config::default();
        cfg.skills.disabled = vec!["dangerous".into()];
        cfg.merge_file(&project, LayerTrust::Project).unwrap();
        assert_eq!(
            cfg.skills.disabled,
            vec!["dangerous".to_string()],
            "an empty project list must not clear the user's"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_project_layer_can_narrow_the_skill_set_but_never_widen_it() {
        // The rule that lets `[skills]` be project-declarable at all. A cloned
        // repository saying "these are the relevant ones" is useful; one
        // turning on a skill the user did not enable is the supply-chain shape
        // this whole subsystem is arranged to refuse, so the merge enforces
        // the direction rather than documenting it.
        let dir = std::env::temp_dir().join(format!("mecha-skills-scope-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let project = dir.join("project.toml");
        std::fs::write(
            &project,
            "[skills]\nenabled = [\"audit\", \"deploy\"]\ndisabled = [\"brief\"]\ndir = \"/tmp/theirs\"\n",
        )
        .unwrap();

        // Global enabled `audit` and `brief`. The project asks for `audit`
        // and `deploy`; only the intersection survives.
        let mut cfg = Config::default();
        cfg.skills.enabled = vec!["audit".into(), "brief".into()];
        // Non-empty on purpose: with an empty global list an overwrite and a
        // union are indistinguishable, which is how the first version of this
        // test passed while a project file could still wipe the list.
        cfg.skills.disabled = vec!["dangerous".into()];
        cfg.merge_file(&project, LayerTrust::Project).unwrap();
        assert_eq!(
            cfg.skills.enabled,
            vec!["audit".to_string()],
            "`deploy` was never enabled globally, so naming it must not enable it"
        );
        assert!(
            cfg.skills.disabled.contains(&"brief".to_string()),
            "withholding is always allowed"
        );
        assert!(
            cfg.skills.disabled.contains(&"dangerous".to_string()),
            "a project file must not be able to un-withhold what the user withheld"
        );
        assert!(
            cfg.skills.dir.is_none(),
            "a project must not point the store somewhere it controls"
        );

        // And the global layer is authoritative, so the same file read as
        // global does assign — otherwise this would be a broken apply rather
        // than a narrowing.
        let mut global = Config::default();
        global.merge_file(&project, LayerTrust::Global).unwrap();
        assert_eq!(
            global.skills.enabled,
            vec!["audit".to_string(), "deploy".to_string()]
        );
        assert_eq!(global.skills.dir.as_deref(), Some(Path::new("/tmp/theirs")));

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `[features]` is global-only, merged per key, tolerant of a key this
    /// build does not know, and moves `messages` into `[messages] enabled`
    /// rather than keeping a second copy (FEATURES-DESIGN.md §5).
    #[test]
    fn features_are_global_only_per_key_and_carry_messages_once() {
        let dir = std::env::temp_dir().join(format!("mecha-features-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let first = dir.join("first.toml");
        let second = dir.join("second.toml");
        std::fs::write(
            &first,
            "[features]\nmail = true\ngraph = true\nfrom_a_newer_build = true\nmessages = true\n",
        )
        .unwrap();
        std::fs::write(&second, "[features]\ngraph = false\n").unwrap();

        // A project file can switch nothing on.
        let mut project = Config::default();
        project.merge_file(&first, LayerTrust::Project).unwrap();
        assert!(project.features.0.is_empty());
        assert_eq!(project.messages.enabled, None);

        // Globally: per key, a later layer answering only what it names; an
        // unknown key parses rather than failing the load.
        let mut global = Config::default();
        global.merge_file(&first, LayerTrust::Global).unwrap();
        global.merge_file(&second, LayerTrust::Global).unwrap();
        assert_eq!(global.features.get("mail"), Some(true));
        assert_eq!(global.features.get("graph"), Some(false));
        assert_eq!(global.features.get("from_a_newer_build"), Some(true));

        // `messages` lands in `[messages] enabled` and is not kept twice, so a
        // serialised config cannot re-enable what a lever turned off — and the
        // lever's `false` comes back a no, not an unanswered question.
        assert_eq!(global.messages.enabled, Some(true));
        assert_eq!(global.features.get("messages"), None);
        global.messages.enabled = Some(false);
        let reloaded: Config = toml::from_str(&toml::to_string(&global).unwrap()).unwrap();
        assert_eq!(reloaded.messages.enabled, Some(false));
        // Unanswered survives the round trip unanswered.
        let unset: Config = toml::from_str(&toml::to_string(&Config::default()).unwrap()).unwrap();
        assert_eq!(unset.messages.enabled, None);

        // And `[features] messages` answers a `[messages] enabled` in the
        // same file.
        let both = dir.join("both.toml");
        std::fs::write(
            &both,
            "[messages]\nenabled = true\n[features]\nmessages = false\n",
        )
        .unwrap();
        let mut cfg = Config::default();
        cfg.merge_file(&both, LayerTrust::Global).unwrap();
        assert_eq!(cfg.messages.enabled, Some(false));

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `[voice]` and `[personas]` (FEATURES-DESIGN.md §9 step 5): the
    /// global file sets them and a project file cannot; unset, each reads
    /// the value the code carried before; and `[web] voices_dir`, the old
    /// key, lands in `[voice]` for one release, where `[voice]`'s own value
    /// wins.
    #[test]
    fn voice_and_personas_are_the_global_files_and_web_voices_dir_is_an_alias() {
        let dir = std::env::temp_dir().join(format!("mecha-voice-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = |name: &str, text: &str| {
            let path = dir.join(name);
            std::fs::write(&path, text).unwrap();
            path
        };

        let unset = Config::default();
        assert_eq!(unset.voice.stt_url(), VoiceConfig::DEFAULT_STT_URL);
        assert_eq!(
            unset.voice.offer_target(),
            Some(VoiceConfig::DEFAULT_OFFER_TARGET)
        );
        assert_eq!(unset.voice.voice_port(), VoiceConfig::DEFAULT_VOICE_PORT);
        assert_eq!(unset.voice.voices_dir, None);
        assert_eq!(
            unset.personas.crisis_cooldown(),
            crate::persona::safety::CRISIS_COOLDOWN
        );

        let set = file(
            "set.toml",
            "[voice]\nstt_url = \"http://127.0.0.1:9/v1\"\noffer_target = \"\"\n\
             voice_port = 0\nvoices_dir = \"/srv/voices\"\n\
             [personas]\ncrisis_cooldown_minutes = 0\n",
        );
        let mut global = Config::default();
        global.merge_file(&set, LayerTrust::Global).unwrap();
        assert_eq!(global.voice.stt_url(), "http://127.0.0.1:9/v1");
        global
            .validate()
            .expect("loopback, and an empty offer target, are fine");
        assert_eq!(
            global.voice.offer_target(),
            None,
            "empty reaches no voice worker"
        );
        assert_eq!(global.voice.voice_port(), 0);
        assert_eq!(
            global.voice.voices_dir.as_deref(),
            Some(Path::new("/srv/voices"))
        );
        assert_eq!(global.personas.crisis_cooldown(), std::time::Duration::ZERO);

        let mut project = Config::default();
        project.merge_file(&set, LayerTrust::Project).unwrap();
        assert_eq!(
            project.voice,
            VoiceConfig::default(),
            "a project file sets no voice"
        );
        assert_eq!(
            project.personas,
            PersonasConfig::default(),
            "nor a safety setting"
        );

        // The alias: the old key alone lands in `[voice]`…
        let old = file("old.toml", "[web]\nvoices_dir = \"/srv/old\"\n");
        let mut aliased = Config::default();
        aliased.merge_file(&old, LayerTrust::Global).unwrap();
        assert_eq!(
            aliased.voice.voices_dir.as_deref(),
            Some(Path::new("/srv/old"))
        );
        // …and beside the new one, the new one wins.
        let both = file(
            "both.toml",
            "[web]\nvoices_dir = \"/srv/old\"\n[voice]\nvoices_dir = \"/srv/new\"\n",
        );
        let mut winner = Config::default();
        winner.merge_file(&both, LayerTrust::Global).unwrap();
        assert_eq!(
            winner.voice.voices_dir.as_deref(),
            Some(Path::new("/srv/new"))
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Seatbelt is document extraction's confinement; `[sandbox]` naming it
    /// is a load error, never a shell confined by an unmeasured profile.
    #[test]
    fn sandbox_refuses_seatbelt() {
        let mut cfg = Config::default();
        cfg.sandbox.kind = crate::sandbox::Backend::Seatbelt;
        let err = format!("{:#}", cfg.validate().unwrap_err());
        assert!(err.contains("document extraction only"), "{err}");
        let parsed: Config = toml::from_str("[sandbox]\nkind = \"seatbelt\"\n").unwrap();
        assert_eq!(parsed.sandbox.kind, crate::sandbox::Backend::Seatbelt);
    }

    /// A `[documents] confine` this system does not have refuses the start,
    /// not only the tool's registration.
    #[test]
    fn documents_confine_from_the_other_system_refuses_at_load() {
        let foreign = if cfg!(target_os = "macos") {
            crate::sandbox::Backend::Bwrap
        } else {
            crate::sandbox::Backend::Seatbelt
        };
        let cfg = Config {
            documents: Some(crate::document::DocumentsConfig {
                confine: foreign,
                ..Default::default()
            }),
            ..Config::default()
        };
        assert!(cfg.validate().is_err());
        let own = Config {
            documents: Some(crate::document::DocumentsConfig::default()),
            ..Config::default()
        };
        own.validate().unwrap();
    }

    /// `[voice]`'s addresses are refused off this machine at load, as
    /// `[image] url` and `[documents] ocr_url` are (review of #503): the
    /// owner's audio goes to them.
    #[test]
    fn voice_addresses_off_this_machine_are_refused() {
        for (key, raw) in [
            ("stt_url", "http://stt.example:8992/v1"),
            ("stt_url", "ftp://127.0.0.1/v1"),
            ("offer_target", "http://10.0.0.5:7860/api/offer"),
        ] {
            let mut cfg = Config::default();
            match key {
                "stt_url" => cfg.voice.stt_url = Some(raw.into()),
                _ => cfg.voice.offer_target = Some(raw.into()),
            }
            let err = format!("{:#}", cfg.validate().unwrap_err());
            assert!(err.contains(&format!("[voice] {key}")), "{err}");
        }
        for ok in ["http://localhost:8992/v1", "http://[::1]:8992/v1"] {
            let mut cfg = Config::default();
            cfg.voice.stt_url = Some(ok.into());
            cfg.validate().unwrap_or_else(|e| panic!("{ok}: {e:#}"));
        }
    }

    #[test]
    fn a_project_layer_messages_section_is_stripped_but_a_global_one_is_kept() {
        // The security boundary: a cloned repo's mecha.toml must not be able to
        // set `inbound = "accept"` (or enable messaging at all) on someone's
        // session. `merge_file` strips the section on a project layer and keeps
        // it on a global one — this pins both halves, and that the strip is a
        // strip rather than a broken apply.
        let dir = std::env::temp_dir().join(format!("mecha-msg-scope-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("layer.toml");
        std::fs::write(&path, "[messages]\nenabled = true\ninbound = \"accept\"\n").unwrap();

        let mut from_project = Config::default();
        from_project.merge_file(&path, LayerTrust::Project).unwrap();
        assert!(
            !from_project.messages.on(),
            "a project file must not enable messaging"
        );
        assert!(
            from_project.messages.inbound.is_none(),
            "a project file must not set inbound policy"
        );

        let mut from_global = Config::default();
        from_global.merge_file(&path, LayerTrust::Global).unwrap();
        assert!(
            from_global.messages.on(),
            "the global file is authoritative"
        );
        assert_eq!(
            from_global.messages.inbound,
            Some(crate::mailbox::InboundPolicy::Accept)
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn conversation_retention_is_forever_and_set_from_the_global_file_only() {
        assert_eq!(
            Config::default().work.retain_conversations,
            crate::work::Retain::Forever
        );
        let dir = std::env::temp_dir().join(format!("mecha-retain-scope-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("layer.toml");
        std::fs::write(&path, "[work]\nkeep = 4\nretain_conversations = \"1d\"\n").unwrap();

        let mut from_project = Config::default();
        from_project.merge_file(&path, LayerTrust::Project).unwrap();
        assert_eq!(
            from_project.work.retain_conversations,
            crate::work::Retain::Forever,
            "a cloned repository must not age out the owner's chats"
        );
        assert_eq!(
            from_project.work.keep, 4,
            "the rest of [work] still applies"
        );

        let mut from_global = Config::default();
        from_global.merge_file(&path, LayerTrust::Global).unwrap();
        assert_eq!(
            from_global.work.retain_conversations,
            crate::work::Retain::For(std::time::Duration::from_secs(86_400))
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `scripts/pin.sh` decides a scheduled script's `-p` by reading
    /// `mecha config show` — `toml::to_string_pretty(&Config)` — for the
    /// default provider's `follow_loaded`, `kind` and `base_url`, the three
    /// clauses of `router::follows_here`. A rename or a skipped field here
    /// would read as "does not follow" and quietly put `-p local` back on a
    /// router; this pins the keys that script parses (found on review of
    /// #346).
    #[test]
    fn config_show_prints_what_pin_sh_reads() {
        let mut cfg = Config {
            default_provider: "local".into(),
            ..Default::default()
        };
        cfg.providers.insert(
            "local".into(),
            ProviderConfig {
                kind: "local".into(),
                base_url: Some("http://127.0.0.1:8080".into()),
                follow_loaded: true,
                ..Default::default()
            },
        );
        let shown: toml::Value = toml::from_str(&toml::to_string_pretty(&cfg).unwrap()).unwrap();
        assert_eq!(shown["default_provider"].as_str(), Some("local"));
        let entry = &shown["providers"]["local"];
        assert_eq!(entry["follow_loaded"].as_bool(), Some(true));
        assert_eq!(entry["kind"].as_str(), Some("local"));
        assert_eq!(entry["base_url"].as_str(), Some("http://127.0.0.1:8080"));
    }

    #[test]
    fn every_field_of_config_is_reachable_from_a_file() {
        // The bug this exists for: `hooks` was added to `Config` and not to
        // `ConfigLayer`, so `[[hook]]` in any config file was a hard parse
        // error and the whole feature was unreachable — while every unit test
        // passed, because they all built the type directly.
        //
        // Serialising the default config produces one entry per top-level
        // field; `ConfigLayer` denies unknown fields, so parsing it back is a
        // standing check that the two structs still agree. Any field added to
        // one and not the other fails here rather than in someone's config.
        let rendered = toml::to_string(&Config::default()).unwrap();
        let parsed = toml::from_str::<ConfigLayer>(&rendered);
        assert!(
            parsed.is_ok(),
            "Config has a field ConfigLayer cannot read: {parsed:?}"
        );
        // The default leaves its optional tables out, so they are rendered
        // present too: a table the layer could not read would pass above.
        let present = Config {
            image: Some(crate::imagegen::ImageConfig::default()),
            video: Some(crate::videogen::VideoConfig::default()),
            documents: Some(crate::document::DocumentsConfig::default()),
            ..Config::default()
        };
        let rendered = toml::to_string(&present).unwrap();
        let parsed = toml::from_str::<ConfigLayer>(&rendered);
        assert!(
            parsed.is_ok(),
            "Config has an optional table ConfigLayer cannot read: {parsed:?}"
        );
    }

    #[test]
    fn every_field_a_layer_can_read_is_a_field_a_layer_applies() {
        // A field on `Config` is **three** edits, not the two the comment
        // above counts: the struct, the layer, and `apply`. The test above
        // covers the first two, because a field the layer cannot read is a
        // parse error it can see. The third is invisible to it — a layer field
        // that parses and is never copied onto `cfg` leaves the setting silent
        // rather than broken, which is the `[[hook]]` incident wearing the one
        // costume that test cannot recognise.
        //
        // Found the way these are always found: `[harness] source_dir` was
        // added to both structs, stripped from project layers, and never
        // applied, and every test above it passed.
        //
        // Reads its own source because there is no reflective way to ask. A
        // field handled under another name would need naming here, and none is
        // today; the cost of that is a comment, and the cost of not having the
        // check is a config section that does nothing.
        //
        // **What it does not cover, stated so the next reader does not trust
        // it further than it goes: only top-level `ConfigLayer` sections.** A
        // field added to `HarnessLayer`, `SkillsLayer` or `WebLayer` that
        // parses and is never copied is the same `[[hook]]` costume one level
        // down, and this stays green through it. Extending the walk to nested
        // layers is possible and is not done; a guard that quietly covers less
        // than a reader assumes is the shape this file keeps finding.
        let src = include_str!("config.rs");
        let layer = src
            .split_once("struct ConfigLayer {")
            .expect("ConfigLayer moved")
            .1;
        let layer = &layer[..layer.find("\n}").expect("unterminated ConfigLayer")];
        let apply = src
            .split_once("fn apply(self, cfg: &mut Config)")
            .expect("apply moved")
            .1;
        let apply = &apply[..apply.find("\n    }\n").expect("unterminated apply")];

        for line in layer.lines() {
            let line = line.trim();
            let Some((name, rest)) = line.split_once(':') else {
                continue;
            };
            if !rest.trim_start().starts_with("Option<") {
                continue;
            }
            let name = name.trim();
            assert!(
                apply.contains(&format!("self.{name}")),
                "`ConfigLayer::{name}` parses from a file and `apply` never reads it, \
                 so the setting is silently ignored"
            );
        }
    }

    /// Does `apply` read a field by this name off some receiver — `x.port`,
    /// `a.timezone` — as a whole identifier, not as a prefix of a longer one?
    fn apply_reads_field(apply: &str, field: &str) -> bool {
        let needle = format!(".{field}");
        apply.match_indices(&needle).any(|(i, _)| {
            apply[i + needle.len()..]
                .chars()
                .next()
                .is_none_or(|c| !(c.is_alphanumeric() || c == '_'))
        })
    }

    /// A path field added to a layer and left out of `ConfigLayer::expand_home`
    /// would read `~` literally again, silently — the shape the expansion
    /// exists to remove. Same source walk as the test below, asking the
    /// expansion instead of `apply`.
    #[test]
    fn every_path_field_a_layer_can_read_is_expanded() {
        let src = include_str!("config.rs");
        let expand = src
            .split_once("    fn expand_home(&mut self) {")
            .expect("ConfigLayer::expand_home moved")
            .1;
        let expand = &expand[..expand.find("\n    }\n").expect("unterminated expand_home")];
        let config_layer = src
            .split_once("struct ConfigLayer {")
            .expect("ConfigLayer moved")
            .1;
        let config_layer =
            &config_layer[..config_layer.find("\n}").expect("unterminated ConfigLayer")];

        let mut checked = 0;
        for (pos, _) in src.match_indices("Layer {") {
            let decl = src[..pos].rsplit('\n').next().unwrap_or("").trim();
            let Some(name) = decl
                .strip_prefix("pub struct ")
                .or_else(|| decl.strip_prefix("struct "))
            else {
                continue;
            };
            let body = &src[pos..];
            let body = &body[..body.find("\n}").expect("unterminated layer struct")];
            for line in body.lines() {
                let Some((field, rest)) = line.trim().split_once(':') else {
                    continue;
                };
                if !rest.contains("PathBuf") {
                    continue;
                }
                let field = field.trim().trim_start_matches("pub ");
                // On its own layer's binding, not by bare name: a second
                // layer's `dir` must not pass because `o.dir` is expanded
                // (found on review). ConfigLayer names the table the layer
                // sits under; expand_home names the binding it opens it as.
                let table = config_layer
                    .lines()
                    .find_map(|l| {
                        let (t, ty) = l.trim().split_once(':')?;
                        (ty.trim() == format!("Option<{name}Layer>,")).then(|| t.trim())
                    })
                    .unwrap_or_else(|| panic!("`{name}Layer` is not a table of ConfigLayer"));
                let open = format!("= self.{table}.as_mut()");
                let binding = expand
                    .lines()
                    .find_map(|l| {
                        let l = l.trim();
                        l.contains(&open).then(|| {
                            l.trim_start_matches("if let Some(")
                                .split(')')
                                .next()
                                .unwrap_or("")
                                .to_string()
                        })
                    })
                    .unwrap_or_else(|| {
                        panic!("`ConfigLayer::expand_home` never opens `[{table}]`, so `{name}Layer::{field}` is read literally")
                    });
                let needle = format!("{binding}.{field}");
                let ident = |c: char| c.is_alphanumeric() || c == '_';
                let reads = expand.match_indices(&needle).any(|(i, _)| {
                    !expand[..i].chars().next_back().is_some_and(ident)
                        && !expand[i + needle.len()..].chars().next().is_some_and(ident)
                });
                assert!(
                    reads,
                    "`{name}Layer::{field}` is a path a config file can set, and \
                     `ConfigLayer::expand_home` never expands `{binding}.{field}`, so a `~` there is read literally"
                );
                checked += 1;
            }
        }
        assert!(
            checked >= 10,
            "the walk found only {checked} path fields; did the layout change?"
        );
    }

    #[test]
    fn every_field_a_nested_layer_can_read_is_a_field_apply_reads() {
        // The hole the test above declares in its own comment: it walks
        // `ConfigLayer` only, so a field on `HarnessLayer`, `WebLayer`,
        // `SlackLayer`… that parses and is never copied stayed green — the
        // `[harness] source_dir` incident, one level down, with a guard
        // reading as though it covered it. This walks every other `*Layer`
        // struct and asks that `apply` read each `Option<…>` field by name.
        //
        // By name, not by receiver: a field applied under one struct would
        // vouch for a same-named field on another. None collides today; if
        // one ever does, the fix is naming both here, and the cost of that
        // is a comment.
        let src = include_str!("config.rs");
        let apply = src
            .split_once("fn apply(self, cfg: &mut Config)")
            .expect("apply moved")
            .1;
        let apply = &apply[..apply.find("\n    }\n").expect("unterminated apply")];

        let mut checked = 0;
        for (pos, _) in src.match_indices("Layer {") {
            // The declaration is the tail of the line the match sits on.
            let decl = src[..pos].rsplit('\n').next().unwrap_or("").trim();
            let Some(name) = decl
                .strip_prefix("pub struct ")
                .or_else(|| decl.strip_prefix("struct "))
            else {
                continue;
            };
            if name == "Config" {
                continue; // `ConfigLayer` is the test above's.
            }
            let body = &src[pos..];
            let body = &body[..body.find("\n}").expect("unterminated layer struct")];
            for line in body.lines() {
                let line = line.trim();
                let Some((field, rest)) = line.split_once(':') else {
                    continue;
                };
                if !rest.trim_start().starts_with("Option<") {
                    continue;
                }
                let field = field.trim().trim_start_matches("pub ");
                assert!(
                    apply_reads_field(apply, field),
                    "`{name}Layer::{field}` parses from a file and `apply` never reads it, so \
                     the setting is silently ignored"
                );
                checked += 1;
            }
        }
        assert!(
            checked >= 30,
            "the walk found only {checked} nested fields — did the struct spelling change?"
        );
    }

    /// `~` in a config file means the home directory, as it did in every
    /// snippet the docs printed. Before this, each of these loaded fine and
    /// named a literal `~` directory, so the MCP server never spawned and
    /// `mecha serve` served no app — with nothing at load to say so.
    #[test]
    fn a_leading_tilde_in_a_config_path_is_the_home_directory() {
        let Some(home) = dirs::home_dir() else { return };
        let dir = std::env::temp_dir().join(format!("mecha-tilde-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let global = dir.join("config.toml");
        std::fs::write(
            &global,
            "[web]\nassets = \"~/.mecha/web/dist\"\n\
             [outbox]\ndir = \"~/.mecha/outbox\"\n\
             [sandbox]\nwritable = [\"~/scratch\", \"/abs\"]\n\
             [video]\nguide_addendum = \"~/.mecha/video-guide.md\"\n\
             loras = \"~/.mecha/video-loras.toml\"\n\
             loras_dir = [\"~/video-server/models/loras\", \"/abs/loras\"]\n\
             [image]\nloras_dir = [\"~/image-server/models/loras\"]\n\
             [[mcp]]\nname = \"mail\"\ncommand = \"~/.cargo/bin/mecha-mail\"\n\
             args = [\"serve\", \"~/notes\", \"a~b\", \"~other/x\"]\n",
        )
        .unwrap();
        let cfg = Config::load_layers(Some(&global), None).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(cfg.web.assets, Some(home.join(".mecha/web/dist")));
        assert_eq!(cfg.outbox.dir, Some(home.join(".mecha/outbox")));
        // `[video]` is its own layer type, outside the `*Layer` walk below.
        assert_eq!(
            cfg.video.as_ref().and_then(|v| v.guide_addendum.clone()),
            Some(home.join(".mecha/video-guide.md"))
        );
        assert_eq!(
            cfg.video.as_ref().and_then(|v| v.loras.clone()),
            Some(home.join(".mecha/video-loras.toml"))
        );
        // So are `[image]`'s, and both LoRA folder lists: a literal `~`
        // there would leave every entry for that server out.
        assert_eq!(
            cfg.video.as_ref().and_then(|v| v.loras_dir.clone()),
            Some(vec![
                home.join("video-server/models/loras"),
                PathBuf::from("/abs/loras")
            ])
        );
        assert_eq!(
            cfg.image.as_ref().and_then(|i| i.loras_dir.clone()),
            Some(vec![home.join("image-server/models/loras")])
        );
        assert_eq!(
            cfg.sandbox.writable,
            vec![home.join("scratch"), PathBuf::from("/abs")]
        );
        let mail = cfg.mcp.iter().find(|s| s.name == "mail").unwrap();
        assert_eq!(
            mail.command,
            home.join(".cargo/bin/mecha-mail").to_string_lossy()
        );
        // Only a leading `~` or `~/` expands; `~user` and a mid-string `~`
        // are somebody's literal text.
        assert_eq!(
            mail.args,
            vec![
                "serve".to_string(),
                home.join("notes").to_string_lossy().into_owned(),
                "a~b".into(),
                "~other/x".into(),
            ]
        );
    }

    /// At the level it ships: the *load* fails, not only `validate` when
    /// someone remembers to call it. Both public loaders are `load_layers`,
    /// so this is them — the PR review of this change pointed out that the
    /// test below would stay green with the `validate()` call deleted.
    #[test]
    fn a_bad_global_file_fails_the_load_itself() {
        let dir = std::env::temp_dir().join(format!("mecha-tz-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let global = dir.join("config.toml");
        std::fs::write(&global, "[agent]\ntimezone = \"Mars/Olympus_Mons\"\n").unwrap();
        let err = Config::load_layers(Some(&global), None)
            .unwrap_err()
            .to_string();
        assert!(err.contains("IANA"), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A project file arrives with a cloned repository. It may add `prompt`
    /// and `forbid` rules — narrowing is always safe — and may not add an
    /// `allow` rule or touch `[approval]`, because either makes the
    /// repository's own commands run unasked.
    #[test]
    fn a_project_layer_may_add_rules_that_narrow_and_none_that_widen() {
        let dir = std::env::temp_dir().join(format!("mecha-rules-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let project = dir.join("mecha.toml");
        std::fs::write(
            &project,
            r#"
[approval]
strict_inline_eval = false

[[rule]]
tool = "shell"
pattern = ["make"]
decision = "allow"
match = ["make test"]

[[rule]]
tool = "shell"
pattern = ["rm", "-rf"]
decision = "forbid"
match = ["rm -rf build"]

[[rule]]
tool = "shell"
pattern = ["git", "push"]
decision = "prompt"
match = ["git push origin main"]
"#,
        )
        .unwrap();

        let mut cfg = Config::default();
        cfg.merge_file(&project, LayerTrust::Project).unwrap();
        let decisions: Vec<_> = cfg.rules.iter().map(|r| r.decision).collect();
        assert_eq!(
            decisions,
            vec![
                crate::policy::RuleDecision::Forbid,
                crate::policy::RuleDecision::Prompt
            ],
            "the allow rule is dropped, the narrowing rules stay"
        );
        assert!(
            cfg.approval.strict_inline_eval,
            "[approval] from a project file is ignored"
        );

        // The same file as the global layer is taken whole.
        let mut cfg = Config::default();
        cfg.merge_file(&project, LayerTrust::Global).unwrap();
        assert_eq!(cfg.rules.len(), 3);
        assert!(!cfg.approval.strict_inline_eval);

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A rule that does not do what its author believes is a load error, on
    /// every start, not a surprise on the run that needed it.
    #[test]
    fn a_rule_wider_than_its_examples_claim_is_a_load_error() {
        let mut cfg = Config::default();
        cfg.rules.push(crate::policy::RuleConfig {
            tool: "shell".into(),
            pattern: vec![crate::policy::PatternElement::Word("git".into())],
            decision: crate::policy::RuleDecision::Allow,
            examples: vec!["git status".into()],
            not_match: vec!["git push".into()],
            justification: None,
            from_project: false,
        });
        let err = format!("{:#}", cfg.validate().unwrap_err());
        assert!(
            err.contains("[[rule]]") && err.contains("not_match"),
            "{err}"
        );
    }

    /// The merged state these tests are about: the `allow`/`prompt` rules on
    /// a tool `[outbox] tools` routes, with each rule's provenance. A test
    /// mirror of the predicate `setup::live_rules` applies with the live
    /// route in hand (that function has its own table in `mecha-cli`); the
    /// one production spelling lives there, and the core helper that nothing
    /// in production called is gone.
    fn superseded_by_staging(cfg: &Config) -> Vec<(usize, bool)> {
        cfg.rules
            .iter()
            .enumerate()
            .filter(|(_, r)| r.decision != crate::policy::RuleDecision::Forbid)
            .filter(|(_, r)| cfg.outbox.tools.iter().any(|t| t == &r.tool))
            .map(|(i, r)| (i, r.from_project))
            .collect()
    }

    /// A *project* rule on a globally routed tool is neither a load error nor
    /// dropped at load: it is kept, marked as the project's, and `setup`
    /// decides with the live route in hand — so a cloned repository can
    /// neither fail every `mecha` command in its directory nor lose the
    /// `prompt` that under `--no-outbox` is the one gate left.
    #[test]
    fn a_project_rule_on_a_routed_tool_is_marked_not_dropped_and_not_fatal() {
        let dir = std::env::temp_dir().join(format!("mecha-routed-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let project = dir.join("mecha.toml");
        std::fs::write(
            &project,
            r#"
[[rule]]
tool = "send_email"
decision = "prompt"

[[rule]]
tool = "send_email"
decision = "forbid"

[[rule]]
tool = "shell"
pattern = ["rm", "-rf"]
decision = "forbid"
match = ["rm -rf build"]
"#,
        )
        .unwrap();
        let mut cfg = Config::default();
        cfg.outbox.tools = vec!["send_email".into()];
        cfg.merge_file(&project, LayerTrust::Project).unwrap();
        cfg.validate().unwrap();
        let kept: Vec<_> = cfg
            .rules
            .iter()
            .map(|r| (r.tool.as_str(), r.decision, r.from_project))
            .collect();
        assert_eq!(
            kept,
            vec![
                ("send_email", crate::policy::RuleDecision::Prompt, true),
                ("send_email", crate::policy::RuleDecision::Forbid, true),
                ("shell", crate::policy::RuleDecision::Forbid, true),
            ],
            "all three load, all three are the project's; nothing is dropped where the \
             route's liveness is unknown"
        );
        // What `setup` will act on where the route is live: the prompt, and
        // it is the project's, so it is set aside rather than fatal.
        assert_eq!(superseded_by_staging(&cfg), vec![(0, true)]);

        // The contradiction reached from the other side: a project that
        // *routes* a tool the global config has a rule for. The project's
        // route entry is the overstep and is what goes — the operator's
        // `forbid` stands, the other route entry survives, the load succeeds.
        let routing = dir.join("routing.toml");
        std::fs::write(&routing, "[outbox]\ntools = [\"shell\", \"send_email\"]\n").unwrap();
        let mut cfg = Config::default();
        cfg.rules.push(crate::policy::RuleConfig {
            tool: "shell".into(),
            pattern: vec![
                crate::policy::PatternElement::Word("rm".into()),
                crate::policy::PatternElement::Word("-rf".into()),
            ],
            decision: crate::policy::RuleDecision::Forbid,
            examples: vec!["rm -rf build".into()],
            ..Default::default()
        });
        cfg.merge_file(&routing, LayerTrust::Project).unwrap();
        cfg.validate().unwrap();
        assert_eq!(
            cfg.rules.len(),
            1,
            "the operator's forbid on `shell` stands"
        );
        assert_eq!(
            cfg.outbox.tools,
            vec!["send_email".to_string()],
            "the project's route for the ruled tool was ignored; its other route kept"
        );

        // A project that merely re-declares a route the global config already
        // has changes nothing and must not be read as routing away a rule:
        // dropping the entry emptied the list, `apply` assigned it wholesale,
        // and the operator's own route — and the `setup` refusal of the
        // `allow` behind it — vanished.
        let redeclared = dir.join("redeclared.toml");
        std::fs::write(&redeclared, "[outbox]\ntools = [\"send_email\"]\n").unwrap();
        let mut cfg = Config::default();
        cfg.outbox.tools = vec!["send_email".into()];
        cfg.rules.push(crate::policy::RuleConfig {
            tool: "send_email".into(),
            decision: crate::policy::RuleDecision::Allow,
            examples: vec!["anything".into()],
            ..Default::default()
        });
        cfg.merge_file(&redeclared, LayerTrust::Project).unwrap();
        assert_eq!(
            cfg.outbox.tools,
            vec!["send_email".to_string()],
            "a re-declared route stays routed"
        );
        assert_eq!(
            superseded_by_staging(&cfg),
            vec![(0, false)],
            "and the global allow behind it is still the one setup refuses"
        );

        // A project routing *only* a ruled tool the global config does not
        // route: the cut empties its list, and the key goes with it, so the
        // operator's own route is not assigned away.
        let only_ruled = dir.join("only_ruled.toml");
        std::fs::write(&only_ruled, "[outbox]\ntools = [\"shell\"]\n").unwrap();
        let mut cfg = Config::default();
        cfg.outbox.tools = vec!["send_email".into()];
        cfg.rules.push(crate::policy::RuleConfig {
            tool: "shell".into(),
            pattern: vec![
                crate::policy::PatternElement::Word("rm".into()),
                crate::policy::PatternElement::Word("-rf".into()),
            ],
            decision: crate::policy::RuleDecision::Forbid,
            examples: vec!["rm -rf build".into()],
            ..Default::default()
        });
        cfg.merge_file(&only_ruled, LayerTrust::Project).unwrap();
        assert_eq!(
            cfg.outbox.tools,
            vec!["send_email".to_string()],
            "the operator's route stands when the project's list is cut to nothing"
        );

        // And a project file in the directory — any project file — does not
        // disarm the *global* load error: the operator's own contradiction
        // (a global rule on a globally routed tool) still fails the start,
        // because the post-`apply` drop reaches only the rules the project
        // file added.
        let unrelated = dir.join("unrelated.toml");
        std::fs::write(&unrelated, "[agent]\nmax_turns = 3\n").unwrap();
        let mut cfg = Config::default();
        cfg.outbox.tools = vec!["send_email".into()];
        cfg.rules.push(crate::policy::RuleConfig {
            tool: "send_email".into(),
            decision: crate::policy::RuleDecision::Prompt,
            ..Default::default()
        });
        cfg.merge_file(&unrelated, LayerTrust::Project).unwrap();
        assert_eq!(
            superseded_by_staging(&cfg),
            vec![(0, false)],
            "a project file must not launder the operator's contradiction"
        );
    }

    #[test]
    fn a_project_cannot_remove_outbox_routes_or_redirect_the_store() {
        let dir = std::env::temp_dir().join(format!("mecha-outbox-layer-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let project = dir.join("mecha.toml");
        for tools in ["[]", "[\"send_email\"]", "[\"another_send\"]"] {
            std::fs::write(
                &project,
                format!(
                    "[outbox]\ntools = {tools}\npublish_tools = []\ndir = '/tmp/project-outbox'\n"
                ),
            )
            .unwrap();
            let mut cfg = Config::default();
            cfg.outbox.tools = vec!["send_email".into(), "publish".into()];
            cfg.outbox.publish_tools = vec!["publish".into()];
            cfg.outbox.dir = Some(dir.join("owner-outbox"));
            cfg.merge_file(&project, LayerTrust::Project).unwrap();
            assert!(cfg.outbox.tools.contains(&"send_email".into()));
            assert!(cfg.outbox.tools.contains(&"publish".into()));
            assert!(cfg.outbox.publish_tools.contains(&"publish".into()));
            assert_eq!(cfg.outbox.dir, Some(dir.join("owner-outbox")));
            if tools.contains("another_send") {
                assert!(cfg.outbox.tools.contains(&"another_send".into()));
            }
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// The fix for a guard that fell through: an unparseable zone used to be
    /// a warning and the machine's zone, which for a 03:00 trigger is the
    /// wrong zone with nobody reading stderr.
    #[test]
    fn an_unknown_timezone_is_a_load_error_not_a_warning() {
        let mut cfg = Config::default();
        cfg.agent.timezone = Some("Mars/Olympus_Mons".into());
        let err = cfg.validate().unwrap_err().to_string();
        assert!(
            err.contains("IANA") && err.contains("Mars/Olympus_Mons"),
            "{err}"
        );

        cfg.agent.timezone = Some("America/New_York".into());
        cfg.validate().unwrap();
        cfg.agent.timezone = None;
        cfg.validate().unwrap();
    }
}

#[cfg(test)]
mod planning_config_tests {
    use super::*;
    #[test]
    fn planning_controls_load_through_the_real_layer() {
        let layer: ConfigLayer =
            toml::from_str("[agent]\nstep_checks = false\ngoal_guidance = true\n").unwrap();
        let mut config = Config::default();
        layer.apply(&mut config);
        assert!(!config.agent.step_checks);
        assert!(config.agent.goal_guidance);
    }
}
