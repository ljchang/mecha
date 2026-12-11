//! An experiment's environment: the world a trial home is built from.
//!
//! **A trial home used to be a copy of the operator's.** Its config was the
//! operator's file with keys scrubbed, and its learning store, skills and
//! charter were copied from the real home — so every `[[mcp]]` server and
//! every `[[hook]]` rode in too. On 2026-09-23 that put eleven synthetic
//! sessions into the owner's live knowledge graph: a `session_end` hook ran
//! `mecha distill` inside each trial home, and that home's `graph` server was
//! the owner's. Nothing about the run said so.
//!
//! So the world is now the experiment's own, from a directory the manifest
//! names (`[environment] dir`, default [`DEFAULT_DIR`]):
//!
//! - `config.toml` — the harness: `[agent]`, `[[mcp]]`, `[[hook]]`,
//!   `[outbox]`, skills, subagents. It may not name a **machine fact**
//!   ([`MACHINE_TABLES`]): the providers and their keys, the sandbox, the
//!   security switches, the approval rules and the search backends describe
//!   this machine and the owner's standing word, so they come from the
//!   operator's config and nowhere else — an environment cannot lift a
//!   `forbid` any more than an arm can.
//! - `charter.toml`, `skills/`, `learning/`, `appraisals/` — seeded into each home once
//!   (`experiment::seed_home`, from here), in place of the real home's.
//! - `stores/<server>/` and `stores/<server>.calls.jsonl` — a server's
//!   starting state. A server in the environment's config that names
//!   [`STORE_TOKEN`] in an `env` value or an argument gets its own store
//!   directory under the home; the token becomes that path. The store is
//!   built once per experiment — the directory copied, then every call in
//!   the `.calls.jsonl` replayed through the server's own tools — and copied
//!   into each home from there. The graph is the case this exists for: the
//!   real `mecha-graph-mcp`, every tool, reads and writes, on
//!   `${STORE}/graph.db`.
//!
//! An operator's own server reaches a trial only by name, in
//! `live_servers`, and the names are part of the condition hash, as the
//! environment directory's whole content is: an arm that ran against the
//! live world and one that did not are different conditions, and a world
//! edited between two runs is a different world.

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

use crate::config::{Config, McpServerConfig};

/// The environment a manifest that names none runs in, relative to the
/// checkout `mecha exp` runs from.
pub const DEFAULT_DIR: &str = "eval/envs/default";

/// Stands for a server's store directory under the trial home.
pub const STORE_TOKEN: &str = "${STORE}";

/// The top-level keys an environment's config may not set: this machine's
/// facts and the owner's standing word, taken from the operator's config.
/// The rule tables' TOML names are `rule` and `search`.
pub const MACHINE_TABLES: [&str; 7] = [
    "default_provider",
    "providers",
    "security",
    "sandbox",
    "rule",
    "approval",
    "search",
];

/// Tables a checked-out file may never set: the eleven a project layer is
/// stripped of (`Config::merge_file`), for the reason given there — a file
/// that arrives with a cloned repository must not name the Slack surface,
/// the web surface, the mailbox, the image or video server model-written
/// prompts go to, the OCR server the owner's documents go to or the PDF parser's
/// confinement (`[documents]`: its `ocr_url` and `confine`, missing from this
/// list while `merge_file` stripped it — FEATURES-DESIGN.md §5.1),
/// `[harness] source_dir`, the authority a `ruminate` stage's
/// diagnostician reads on which protections are load-bearing, the speech
/// server the owner's audio goes to (`[voice]`), or a persona safety
/// setting (`[personas]`: configuration supplied with a checkout may only
/// narrow, and a safety setting is the operator's — FEATURES-DESIGN.md §9
/// step 5), or the memory floor (`[system]`: a reserve of zero would switch
/// off the check standing between a picture and an out-of-memory —
/// SYSTEM-STATE-DESIGN.md §3.7), or the owner's opt-in to accepting a
/// reference picture unasked (`[image_learning] promote = "auto"`,
/// IMAGE-LEARNING-DESIGN.md IL6). An environment directory is resolved against a checkout,
/// so it is refused them outright rather than stripped with a warning
/// (found on review).
pub const OPERATOR_ONLY_TABLES: [&str; 11] = [
    "documents",
    "harness",
    "image",
    "image_learning",
    "messages",
    "personas",
    "slack",
    "system",
    "video",
    "voice",
    "web",
];

/// Marks a finished store build, so a crash mid-build is a rebuild, not a
/// half-seeded world.
const BUILT: &str = ".built-by-mecha-exp";

/// The manifest's `[environment]` table.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Environment {
    /// The environment directory, relative to the checkout.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dir: Option<PathBuf>,
    /// Operator `[[mcp]]` servers, by name, a trial may reach — the owner's
    /// live world, opted into. Empty by default.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub live_servers: Vec<String>,
}

impl Environment {
    /// The environment directory, resolved against the checkout.
    pub fn dir(&self, base: &Path) -> PathBuf {
        base.join(
            self.dir
                .as_deref()
                .unwrap_or_else(|| Path::new(DEFAULT_DIR)),
        )
    }

    /// The harness a trial home starts from: the environment's config, with
    /// the machine facts taken from the operator's and the named live
    /// servers carried over. Relative paths the child would otherwise read
    /// from its workspace — the system prompt, a server's command and file
    /// arguments — are resolved against the checkout.
    pub fn base_config(&self, real: &Config, base: &Path) -> Result<Config> {
        let dir = self.dir(base);
        anyhow::ensure!(
            !dir.join(ENV_MANIFEST).exists(),
            "{} extends another environment; it is prepared (`Environment::prepare`), never \
             read in place",
            dir.display()
        );
        refuse_operator_home(&dir, &crate::work::mecha_home()?)?;
        self.config_at(&dir, real, base)
    }

    /// Resolve the environment (its `extends` chain, files overlaid,
    /// `config.toml` merged), build it under `cache/<digest>/tree` once,
    /// and read its config there. What every trial of an arm runs in: the
    /// digest is over the *resolved* files, so it names exactly what ran.
    pub fn prepare(&self, real: &Config, base: &Path, cache: &Path) -> Result<World> {
        let (files, requires) = self.resolve_with_requires(base)?;
        let digest = self.digest_of(&files);
        let dir = cache.join(&digest).join("tree");
        materialize(&files, &dir)?;
        let config = self.config_at(&dir, real, base)?;
        refuse_missing_requires(&requires, &config, &self.dir(base))?;
        Ok(World {
            digest,
            dir,
            config,
        })
    }

    /// Every file the environment resolves to, by relative path: its
    /// `extends` chain from the root down, each directory's files replacing
    /// the one beneath at the same path, except `config.toml`, whose tables
    /// merge key by key (a scalar or an array replaces; a table recurses).
    /// `environment.toml` itself is consumed, never a file of the result.
    pub fn resolve(&self, base: &Path) -> Result<std::collections::BTreeMap<String, Vec<u8>>> {
        Ok(self.resolve_with_requires(base)?.0)
    }

    /// [`Environment::resolve`], and the features the chain `requires`.
    fn resolve_with_requires(&self, base: &Path) -> Result<(Files, Vec<crate::feature::Feature>)> {
        let home = crate::work::mecha_home()?;
        let mut requires = Vec::new();
        let files = resolve_dir(&self.dir(base), base, &home, &mut Vec::new(), &mut requires)?;
        Ok((files, requires))
    }

    fn digest_of(&self, files: &std::collections::BTreeMap<String, Vec<u8>>) -> String {
        let mut bytes = Vec::new();
        for (rel, content) in files {
            bytes.extend_from_slice(rel.as_bytes());
            bytes.push(0);
            bytes.extend_from_slice(content);
            bytes.push(0);
        }
        let mut live = self.live_servers.clone();
        live.sort();
        bytes.extend_from_slice(format!("live={}", live.join(",")).as_bytes());
        crate::experiment::fnv64(&bytes)
    }

    /// The config of an environment directory already on disk — the
    /// declared one, or a built tree. Not guarded against the home here:
    /// a built tree lives in the experiment store, which *is* under the
    /// home, and every authored directory it was built from was guarded by
    /// `resolve` (found live: the first cut refused its own build).
    fn config_at(&self, dir: &Path, real: &Config, base: &Path) -> Result<Config> {
        let path = dir.join("config.toml");
        let text = std::fs::read_to_string(&path).with_context(|| {
            format!(
                "reading the experiment environment's config {} (a manifest with no \
                 [environment] runs in {DEFAULT_DIR}, relative to the checkout)",
                path.display()
            )
        })?;
        self.config_from(&text, &path, dir, real, base)
    }

    /// The features a trial of this environment runs with switched on
    /// (`feature::switches_on`), from the resolved files and nothing built on
    /// disk: a term of every row's condition hash, so it must be computable
    /// wherever a plan is — `status` and `report` included. The config is
    /// the one `prepare` builds, from the same text, so the set is the one
    /// the trial's session records **before its arm's levers are applied**:
    /// a lever that is also a switch (`Lever::Messages` writes
    /// `[messages] enabled`) moves the recorded set per arm, and is carried
    /// in the hash by its own `levers_off` / `forced_on` term (review of
    /// #472).
    pub fn features_on(&self, real: &Config, base: &Path) -> Result<Vec<crate::feature::Feature>> {
        let files = self.resolve(base)?;
        let dir = self.dir(base);
        let text = files
            .get("config.toml")
            .map(|b| String::from_utf8_lossy(b).into_owned())
            .with_context(|| {
                format!(
                    "the experiment environment {} has no config.toml (a manifest with no \
                     [environment] runs in {DEFAULT_DIR}, relative to the checkout)",
                    dir.display()
                )
            })?;
        let cfg = self.config_from(&text, &dir.join("config.toml"), &dir, real, base)?;
        Ok(crate::feature::switches_on(&cfg))
    }

    /// [`Environment::config_at`] over text already read: `path` and `dir`
    /// name it in errors only.
    fn config_from(
        &self,
        text: &str,
        path: &Path,
        dir: &Path,
        real: &Config,
        base: &Path,
    ) -> Result<Config> {
        let table: toml::Table =
            toml::from_str(text).with_context(|| format!("parsing {}", path.display()))?;
        for key in MACHINE_TABLES {
            anyhow::ensure!(
                !table.contains_key(key),
                "{}: `{key}` is a machine fact — providers, sandbox, security, approval rules \
                 and search come from your own config, never from an experiment environment",
                path.display()
            );
        }
        // Neither a machine fact the trial is handed nor an operator table it
        // is denied a copy of: a grant names a directory on this machine the
        // owner opened for their own runs, and a trial home gets none —
        // from the environment or from the operator (`merge_file` strips it
        // too; this refuses rather than warns, the #441 rule).
        anyhow::ensure!(
            !table.contains_key("grant"),
            "{}: `[[grant]]` opens a directory outside the workspace, which an experiment \
             environment may not do — a trial reaches only its own world",
            path.display()
        );
        for key in OPERATOR_ONLY_TABLES {
            anyhow::ensure!(
                !table.contains_key(key),
                "{}: `[{key}]` may not be set by a file that arrives with a checkout, and an \
                 experiment environment is one",
                path.display()
            );
        }
        // `[features]` is the one table checked per key: an environment may
        // turn any feature off — that is how a trial is made light — but on
        // only what it could configure itself (`Feature::
        // switchable_from_environment`, FEATURES-DESIGN.md §5.1). Refused,
        // never dropped: a warning would let the arm run without the feature
        // it asked for and be scored anyway. An unknown key is refused too:
        // here a typo changes a trial, not a machine several builds share.
        if let Some(features) = table.get("features") {
            let features = features.as_table().with_context(|| {
                format!("{}: `features` must be a table of bools", path.display())
            })?;
            for (key, value) in features {
                // A switch this binary retired (`incognito`, now part of
                // `web`) is no typo: `false` — an environment written for
                // the previous build, made light — turns nothing on and is
                // allowed; `true` could turn nothing on either, and is
                // refused rather than read as a request this build ignores
                // (review of #695).
                if crate::feature::RETIRED_SWITCHES.contains(&key.as_str()) {
                    anyhow::ensure!(
                        value.as_bool() == Some(false),
                        "{}: `[features] {key}` is no longer a switch — it is part of another \
                         feature now; remove the line",
                        path.display()
                    );
                    continue;
                }
                let f = crate::feature::Feature::parse(key)
                    .filter(|f| f.has_switch())
                    .with_context(|| {
                        format!(
                            "{}: `[features] {key}` is not a feature with a switch — \
                             `mecha features` lists them",
                            path.display()
                        )
                    })?;
                let on = value.as_bool().with_context(|| {
                    format!(
                        "{}: `[features] {key}` must be true or false",
                        path.display()
                    )
                })?;
                anyhow::ensure!(
                    !on || f.switchable_from_environment(),
                    "{}: `[features] {key} = true` may not come from an experiment \
                     environment — its settings or credentials are the operator's; an \
                     environment may only turn it off",
                    path.display()
                );
            }
        }
        // A stored server's name is a directory under the home and a
        // `remove_dir_all` target on every fresh trial: one plain
        // component, as `Fixtures::validate` requires of a fixture server
        // (where `..` once resolved to the home itself).
        if let Some(servers) = table.get("mcp").and_then(|v| v.as_array()) {
            for server in servers {
                if let Some(name) = server.get("name").and_then(|v| v.as_str()) {
                    anyhow::ensure!(
                        !name.is_empty()
                            && Path::new(name).components().count() == 1
                            && !matches!(name, "." | "..")
                            && !name.contains(['/', '\\'])
                            && !name.contains("__"),
                        "{}: server name `{name}` must be one plain path component \
                         (no `/`, `.`, `..` or `__`) — it names a store directory",
                        path.display()
                    );
                }
            }
        }
        let mut cfg = Config::default();
        cfg.merge_environment_text(text, path)?;
        cfg.default_provider = real.default_provider.clone();
        cfg.providers = real.providers.clone();
        // A trial runs the model its arm names. Following whatever the owner
        // last loaded would change an arm's model mid-experiment, silently in
        // the comparison even though each record would name it.
        for p in cfg.providers.values_mut() {
            p.follow_loaded = false;
        }
        cfg.security = real.security.clone();
        cfg.sandbox = real.sandbox.clone();
        cfg.rules = real.rules.clone();
        cfg.approval = real.approval.clone();
        cfg.search = real.search.clone();
        // The memory floor is a machine fact: a trial allocates from the
        // operator's one pool, and an out-of-memory mid-experiment destroys
        // the comparison it ran for. An environment may not set it
        // (`OPERATOR_ONLY_TABLES`), so it is handed the operator's own.
        cfg.system = real.system.clone();
        if let Some(prompt) = &cfg.agent.system_prompt_file {
            if prompt.is_relative() {
                cfg.agent.system_prompt_file = Some(base.join(prompt));
            }
        }
        for server in cfg.mcp.iter_mut() {
            let mut argv = vec![server.command.clone()];
            argv.extend(server.args.iter().cloned());
            crate::experiment::resolve_file_args(&mut argv, base);
            server.command = argv.remove(0);
            server.args = argv;
        }
        for name in &self.live_servers {
            anyhow::ensure!(
                !cfg.mcp.iter().any(|s| &s.name == name),
                "live server `{name}` has the same name as one of the environment's own"
            );
            let live = real.mcp.iter().find(|s| &s.name == name).with_context(|| {
                format!(
                    "live_servers names `{name}`, which is not an [[mcp]] server in your config"
                )
            })?;
            cfg.mcp.push(live.clone());
        }
        // A trial's switches, where the environment left them unanswered
        // (FEATURES-DESIGN.md §5.1). The rule is that step 1b, which gates
        // servers and tools on the switch, changes nothing an existing
        // experiment connects: a feature whose server this trial carries —
        // declared by the environment, or brought in by the manifest's
        // `live_servers`, the operator's explicit opt-in — is on; `search`
        // follows the operator's own switch, as its `[[search]]` backends
        // are copied from the operator above. An environment's own answer
        // stands (it may say `false` to anything — the light trial); the
        // refusal above already kept it from saying `true` to what it could
        // not configure.
        use crate::feature::{self, Feature};
        let carried: Vec<Feature> = cfg
            .mcp
            .iter()
            .filter(|s| !s.disabled)
            .filter_map(feature::server_feature)
            .map(Feature::switch_owner)
            // `graph` (§5.1) and, since the front door is gated whole
            // (step 3b), `frontdoor` for a carried `factory-publish` — the one
            // feature `switchable_from_environment` allows, so the default
            // asserts nothing the environment could not (review of #452:
            // gating the publishing server otherwise dropped it from a trial
            // that declared it). Mail and docs run on credentials that are
            // the operator's wherever the entry was declared (the mail
            // crate's stores sit under the real home whatever `$MECHA_HOME`
            // says), which is exactly what `switchable_from_environment`
            // refuses; defaulting them here would assert on the environment's
            // behalf what it may not (found on review of #445).
            // Two named rulings, not a predicate: "may the environment set
            // it" is not "may the harness default it", and a future feature
            // with both would otherwise be defaulted on silently (review of
            // #452).
            .filter(|f| DEFAULTED_FROM_SERVERS.contains(f))
            .collect();
        for f in carried {
            cfg.features.0.entry(f.id().to_string()).or_insert(true);
        }
        for f in FOLLOW_THE_OPERATOR {
            if feature::switch(real, f) == Some(feature::Switch::On) {
                cfg.features.0.entry(f.id().to_string()).or_insert(true);
            }
        }
        // After the live servers: a copied one carries the operator's zone
        // and must answer in the environment's.
        cfg.hand_zone_to_servers();
        cfg.validate()
            .with_context(|| format!("the experiment environment {}", dir.display()))?;
        Ok(cfg)
    }

    /// A digest of everything the environment is: every file under its
    /// directory, by relative path and content, plus the live servers it
    /// opens. A term of every row's condition hash.
    pub fn digest(&self, base: &Path) -> Result<String> {
        // `resolve` guards every directory of the chain before reading it:
        // `ExperimentStore::plan` digests first, and `status` never reaches
        // `config_at`, so a `dir` inside the home would otherwise be read
        // whole before the refusal (found on review).
        Ok(self.digest_of(&self.resolve(base)?))
    }
}

/// An environment is authored data, never a part of the operator's home:
/// refused if it is the real mecha home, contains it, or lies inside it.
/// Canonical rather than lexical, unlike `refuse_unsafe_home`: an
/// environment must already exist, so a symlink can be seen through. Until
/// this check, `dir = "~/.mecha"` was stopped only because the operator's
/// config happens to name a machine table (found on review).
pub fn refuse_operator_home(dir: &Path, real: &Path) -> Result<()> {
    let env = dir.canonicalize().with_context(|| {
        format!(
            "the experiment environment {} does not exist (a manifest with no \
             [environment] runs in {DEFAULT_DIR}, relative to the checkout)",
            dir.display()
        )
    })?;
    // A home not created yet is resolved as far as it exists: absolute,
    // its nearest existing ancestor canonical, the rest appended. Compared
    // as written it waved everything through when relative, and missed a
    // symlinked ancestor (macOS's /var → /private/var) (found on review).
    let real = resolve_existing_prefix(real)?;
    anyhow::ensure!(
        !env.starts_with(&real) && !real.starts_with(&env),
        "the experiment environment {} is, contains or lies inside your mecha home {} — an \
         environment is authored data, never your home",
        env.display(),
        real.display()
    );
    Ok(())
}

/// A path in the form `canonicalize` would give, for a path that may not
/// exist yet: made absolute, `.`/`..` resolved, the longest existing prefix
/// canonicalized (through any symlink) and the remainder appended.
fn resolve_existing_prefix(p: &Path) -> Result<PathBuf> {
    let absolute = if p.is_absolute() {
        p.to_path_buf()
    } else {
        std::env::current_dir()
            .context("cannot determine the working directory")?
            .join(p)
    };
    let mut lexical = PathBuf::new();
    for c in absolute.components() {
        match c {
            std::path::Component::ParentDir => {
                lexical.pop();
            }
            std::path::Component::CurDir => {}
            other => lexical.push(other.as_os_str()),
        }
    }
    let mut existing = lexical.as_path();
    let mut rest = Vec::new();
    loop {
        if let Ok(canonical) = existing.canonicalize() {
            let mut out = canonical;
            for part in rest.iter().rev() {
                out.push(part);
            }
            return Ok(out);
        }
        match (existing.parent(), existing.file_name()) {
            (Some(parent), Some(name)) => {
                rest.push(name.to_os_string());
                existing = parent;
            }
            _ => return Ok(lexical),
        }
    }
}

/// Refuse a trial home that lacks a feature its environment `requires`
/// (FEATURES-DESIGN.md §5.1): off or blocked there, a task needing it could
/// not be attempted, and running anyway would record that as a result.
/// A check of the **switches**, as §5.1 specifies: a switched-on feature's
/// own `Off` reads `Unready` and passes, so `search` on with no backend, or
/// the front door on with no `factory-publish`, is not caught here; nor is
/// an arm's `levers_off`, applied per arm after this per-environment check.
/// Off and blocked need no store, so it cannot fail open on one it could
/// not read. Refused before any trial starts, as `prepare_worlds` runs ahead
/// of the dry run.
fn refuse_missing_requires(
    requires: &[crate::feature::Feature],
    config: &Config,
    env: &Path,
) -> Result<()> {
    // The binaries are the machine's, which a trial shares, so they are read;
    // left at their default they would assert `false`, and a part's refusal
    // would name the wrong fix (review of #466). The stores stay unread.
    use crate::onboarding::find_program;
    let facts = crate::feature::Facts {
        has_mail_binary: find_program("mecha-mail").is_some(),
        has_docs_binary: find_program("mecha-docs").is_some(),
        has_graph_binary: find_program("mecha-graph-mcp").is_some(),
        has_factory_binary: find_program("factory-publish").is_some(),
        config: config.clone(),
        ..Default::default()
    };
    let missing: Vec<String> = requires
        .iter()
        .filter_map(|&f| {
            let state = crate::feature::state(&facts, f);
            (!state.shown()).then(|| {
                let why = match &state {
                    crate::feature::State::Blocked { on } => format!("needs `{}`", on.id()),
                    crate::feature::State::Off { reason, .. } => reason.clone(),
                    other => other.word().to_string(),
                };
                format!("`{}` ({why}; {})", f.id(), how_a_trial_gets(f))
            })
        })
        .collect();
    anyhow::ensure!(
        missing.is_empty(),
        "experiment environment {} requires {}, off in its trial home — a trial would be \
         scored on tasks it could not attempt",
        env.display(),
        missing.join(", ")
    );
    Ok(())
}

/// A resolved environment: each file's path inside it, and its bytes.
type Files = std::collections::BTreeMap<String, Vec<u8>>;

/// The switches `config_at` turns on, where the environment left them
/// unanswered, for a server the trial carries (`feature::server_feature`).
/// Two named rulings, not a predicate — see `config_at`.
const DEFAULTED_FROM_SERVERS: [crate::feature::Feature; 2] = [
    crate::feature::Feature::Graph,
    crate::feature::Feature::Frontdoor,
];

/// The switches a trial copies from the operator's own, as it does the
/// backends behind them.
const FOLLOW_THE_OPERATOR: [crate::feature::Feature; 1] = [crate::feature::Feature::Search];

/// Whether a trial home can have `f` on from its environment and the
/// operator — before an arm's levers, which can switch on more
/// (`experiment::lever_that_switches_on`): its switch is one an
/// environment may set, or one `config_at` defaults — from the
/// [`DEFAULTED_FROM_SERVERS`] lists or [`FOLLOW_THE_OPERATOR`] — and so is
/// every switch it `requires`. Everything else is the operator's alone
/// (FEATURES-DESIGN.md §5.1), so a `requires` naming it can never be met.
pub fn can_be_on_in_a_trial(f: crate::feature::Feature) -> bool {
    // A part is on only if its parent is, link by link with each link's
    // own needs — the walk `feature::switched_on` takes through `needs()`
    // (review of #474).
    if let Some(parent) = f.part_of() {
        return can_be_on_in_a_trial(parent)
            && f.requires().iter().all(|&g| can_be_on_in_a_trial(g));
    }
    (f.switchable_from_environment()
        || DEFAULTED_FROM_SERVERS.contains(&f)
        || FOLLOW_THE_OPERATOR.contains(&f))
        && f.requires().iter().all(|&g| can_be_on_in_a_trial(g))
}

/// The ids [`can_be_on_in_a_trial`] allows, as a message lists them — from
/// the predicate, so the sentence moves with the rule.
fn trial_reachable_ids() -> String {
    crate::feature::Feature::ALL
        .iter()
        .filter(|f| can_be_on_in_a_trial(**f))
        .map(|f| format!("`{}`", f.id()))
        .collect::<Vec<_>>()
        .join(", ")
}

/// How a trial home gets `f` on, from the same lists `config_at` reads: what
/// a refusal says beside the feature it names, so the reader is told which
/// mechanism to look at rather than which features exist.
fn how_a_trial_gets(f: crate::feature::Feature) -> String {
    let top = f.switch_owner();
    let mut ways = Vec::new();
    if DEFAULTED_FROM_SERVERS.contains(&top) {
        ways.push("the environment carries its server".to_string());
    }
    if top.switchable_from_environment() {
        ways.push(format!("the environment sets `{} = true`", top.id()));
    }
    if FOLLOW_THE_OPERATOR.contains(&top) {
        ways.push(format!("your own `{}` switch is on", top.id()));
    }
    format!(
        "on in a trial when {}, unless the environment's `[features]` sets `{} = false`",
        ways.join(" or "),
        top.id()
    )
}

/// An environment directory's own manifest: what it extends.
pub const ENV_MANIFEST: &str = "environment.toml";

/// How deep an `extends` chain may go.
const MAX_EXTENDS: usize = 8;

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct EnvManifest {
    /// The environment this one overlays, relative to the checkout.
    #[serde(default)]
    extends: Option<PathBuf>,
    /// The features its tasks need, by id (FEATURES-DESIGN.md §5.1). A trial
    /// whose home has one off or blocked would be scored on a task it could
    /// not attempt, so the run refuses to start and says which. Inherited
    /// down an `extends` chain — a variant needs what its base needs.
    #[serde(default)]
    requires: Vec<String>,
}

/// What an arm's trials run in: the resolved environment, built on disk,
/// and the harness config read from it.
#[derive(Debug, Clone)]
pub struct World {
    pub digest: String,
    pub dir: PathBuf,
    pub config: Config,
}

fn resolve_dir(
    dir: &Path,
    base: &Path,
    home: &Path,
    chain: &mut Vec<PathBuf>,
    requires: &mut Vec<crate::feature::Feature>,
) -> Result<std::collections::BTreeMap<String, Vec<u8>>> {
    refuse_operator_home(dir, home)?;
    let canonical = dir.canonicalize()?;
    anyhow::ensure!(
        !chain.contains(&canonical),
        "experiment environment {} extends itself (through {})",
        dir.display(),
        chain
            .iter()
            .map(|p| p.display().to_string())
            .collect::<Vec<_>>()
            .join(" → ")
    );
    anyhow::ensure!(
        chain.len() < MAX_EXTENDS,
        "experiment environment {}: an `extends` chain deeper than {MAX_EXTENDS}",
        dir.display()
    );
    chain.push(canonical);
    let mut rels = Vec::new();
    collect_files(dir, dir, &mut rels)
        .with_context(|| format!("reading the experiment environment {}", dir.display()))?;
    let mut own = std::collections::BTreeMap::new();
    for rel in rels {
        let bytes = std::fs::read(dir.join(&rel))?;
        own.insert(rel, bytes);
    }
    let manifest: EnvManifest = match own.remove(ENV_MANIFEST) {
        Some(bytes) => toml::from_str(&String::from_utf8(bytes)?)
            .with_context(|| format!("{}", dir.join(ENV_MANIFEST).display()))?,
        None => EnvManifest::default(),
    };
    // A typo refuses at load: an id this build does not know would otherwise
    // require nothing, and the run would score tasks it could not attempt.
    for id in &manifest.requires {
        let f = crate::feature::Feature::parse(id).with_context(|| {
            format!(
                "{}: `requires` names `{id}`, which is not a feature (`mecha features` lists them)",
                dir.join(ENV_MANIFEST).display()
            )
        })?;
        // One that no trial home can ever have would refuse every run, and
        // blame the trial home rather than this line (the owner's ruling,
        // 2026-10-01: say so here, at load).
        anyhow::ensure!(
            can_be_on_in_a_trial(f),
            "{}: `requires` names `{id}`, which no experiment environment can switch on; only {} \
             can be on from one. {}",
            dir.join(ENV_MANIFEST).display(),
            trial_reachable_ids(),
            match (
                crate::experiment::lever_that_switches_on(f),
                f.switch_owner(),
            ) {
                // An arm's lever can: `requires` is checked per environment,
                // before the arm's levers apply, so it cannot ask (review of
                // #474, pass 3).
                (Some(lever), _) => format!(
                    "An arm switches it on with `levers_on = [\"{}\"]`, after `requires` is \
                     checked; name it there instead",
                    lever.as_str()
                ),
                // The two the fixture servers stand in for
                // (`eval/fixtures/mail_server.py`, `docs_server.py`).
                (None, crate::feature::Feature::Mail | crate::feature::Feature::Docs) => {
                    "A task that needs it gets it from a fixture server — `[fixtures]` in the \
                     experiment's own manifest, not this file — not from the feature"
                        .to_string()
                }
                (None, _) => "It is yours alone, and stays out of every trial home".to_string(),
            }
        );
        if !requires.contains(&f) {
            requires.push(f);
        }
    }
    let mut out = match manifest.extends {
        Some(parent) => resolve_dir(&base.join(parent), base, home, chain, requires)?,
        None => std::collections::BTreeMap::new(),
    };
    for (rel, bytes) in own {
        let merged = match (rel.as_str(), out.get(&rel)) {
            ("config.toml", Some(under)) => merge_config(under, &bytes)
                .with_context(|| format!("merging {} over its base", dir.join(&rel).display()))?,
            _ => bytes,
        };
        out.insert(rel, merged);
    }
    Ok(out)
}

/// `over` merged onto `under`, table by table: a key in `over` replaces the
/// same key in `under`, unless both are tables, which merge recursively.
/// Arrays replace whole — `[[mcp]]` in a variant is its complete server
/// list, never an append.
fn merge_config(under: &[u8], over: &[u8]) -> Result<Vec<u8>> {
    fn merge(under: &mut toml::Table, over: toml::Table) {
        for (key, value) in over {
            match (under.get_mut(&key), value) {
                (Some(toml::Value::Table(u)), toml::Value::Table(o)) => merge(u, o),
                (_, v) => {
                    under.insert(key, v);
                }
            }
        }
    }
    let mut base: toml::Table = toml::from_str(std::str::from_utf8(under)?)?;
    let top: toml::Table = toml::from_str(std::str::from_utf8(over)?)?;
    merge(&mut base, top);
    Ok(toml::to_string(&base)?.into_bytes())
}

/// Write resolved files as a directory, once: a built tree is named by its
/// digest, so one that exists is the one wanted. Staged and renamed, so a
/// crash leaves no half tree behind a finished name.
fn materialize(files: &std::collections::BTreeMap<String, Vec<u8>>, dir: &Path) -> Result<()> {
    if dir.join(BUILT).exists() {
        return Ok(());
    }
    if dir.exists() {
        std::fs::remove_dir_all(dir)?;
    }
    let parent = dir.parent().context("a built environment needs a parent")?;
    std::fs::create_dir_all(parent)?;
    let staging = parent.join(format!(".tree-{}", uuid::Uuid::new_v4()));
    let built: Result<()> = (|| {
        for (rel, bytes) in files {
            let path = staging.join(rel);
            if let Some(p) = path.parent() {
                std::fs::create_dir_all(p)?;
            }
            std::fs::write(&path, bytes)?;
        }
        std::fs::write(staging.join(BUILT), b"built by mecha exp\n")?;
        std::fs::rename(&staging, dir)?;
        Ok(())
    })();
    if built.is_err() {
        let _ = std::fs::remove_dir_all(&staging);
    }
    built.with_context(|| format!("building the environment at {}", dir.display()))
}

/// Every file under the environment, relative to it. **A symlink anywhere
/// in it is refused**: the directory is copied into homes (`seed_home`,
/// the store build), and a `learning -> ~/.mecha/learning` link would carry
/// the operator's store in past `refuse_operator_home`, which sees only the
/// directory itself (found on review). This walk runs first, in `digest`,
/// so nothing is copied before it refuses.
fn collect_files(root: &Path, dir: &Path, out: &mut Vec<String>) -> Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        anyhow::ensure!(
            !std::fs::symlink_metadata(&path)?.file_type().is_symlink(),
            "the experiment environment contains a symlink, {} — an environment is \
             copied into trial homes, so it holds files, never links",
            path.display()
        );
        if path.is_dir() {
            collect_files(root, &path, out)?;
        } else {
            let rel = path.strip_prefix(root).expect("under the root");
            out.push(rel.to_string_lossy().into_owned());
        }
    }
    Ok(())
}

/// The environment's servers that keep a store: those naming
/// [`STORE_TOKEN`] in an `env` value or an argument.
pub fn stored_servers(cfg: &Config) -> Vec<&McpServerConfig> {
    cfg.mcp
        .iter()
        .filter(|s| {
            s.env.values().any(|v| v.contains(STORE_TOKEN))
                || s.args.iter().any(|a| a.contains(STORE_TOKEN))
        })
        .collect()
}

/// Replace [`STORE_TOKEN`] in one server's `env` and arguments.
fn bind(server: &mut McpServerConfig, store: &Path) {
    let dir = store.to_string_lossy();
    for v in server.env.values_mut() {
        *v = v.replace(STORE_TOKEN, &dir);
    }
    for a in server.args.iter_mut() {
        *a = a.replace(STORE_TOKEN, &dir);
    }
}

/// A server's store under a home.
pub fn store_dir(home: &Path, server: &str) -> PathBuf {
    home.join("stores").join(server)
}

/// Point every stored server in `cfg` at its store under `home`.
pub fn bind_stores(cfg: &mut Config, home: &Path) {
    for server in cfg.mcp.iter_mut() {
        let store = store_dir(home, &server.name);
        bind(server, &store);
    }
}

/// Build every stored server's starting state once, under `cache`
/// (`<experiment>/environment/<digest>/stores/`): copy the environment's
/// `stores/<name>/`, then replay `stores/<name>.calls.jsonl` in order. A
/// line is either a call through the server's own tools,
/// `{"tool": "<name>", "arguments": {…}}`, or a command,
/// `{"run": ["argv", …]}`, run with the server's bound environment and
/// nothing else of ours but `PATH` — the graph's `mecha-graph embed`, which
/// sizes a fresh database's vector tables to the embedder and embeds what
/// the calls wrote. Any call answered as an error, and any command that
/// exits non-zero, fails the build: a world that seeded partly is not the
/// world the design names. A finished build is marked and never redone; a
/// crashed one is cleared and rebuilt.
///
/// The graph's copied config is told the embedder `operator_home` serves
/// (`embedder::serving`) before anything is replayed: a store must be built
/// at the width of the server on :8081, which is the machine's, never the
/// environment's (review of #987).
pub async fn build_stores(
    env_dir: &Path,
    cfg: &Config,
    cache: &Path,
    operator_home: &Path,
) -> Result<()> {
    // The marker names the embedder a store was built for: the cache is
    // keyed by the environment, which says nothing of the machine's
    // embedder, so a store built before `mecha embedder use` is built again
    // rather than left at the old width (review of #987). A marker from
    // before this names none, and is built again once.
    let (embedder, _) = crate::embedder::serving(operator_home)?;
    let marker = format!("built by mecha exp\nembedder={}\n", embedder.id);
    for server in stored_servers(cfg) {
        let done = cache.join(&server.name);
        if std::fs::read_to_string(done.join(BUILT)).is_ok_and(|m| m == marker) {
            continue;
        }
        if done.exists() {
            std::fs::remove_dir_all(&done).with_context(|| {
                format!("clearing a half-built or stale store {}", done.display())
            })?;
        }
        let staging = cache.join(format!(
            ".{}.building-{}",
            server.name,
            uuid::Uuid::new_v4()
        ));
        let built = build_one(env_dir, server, &cfg.sandbox, &staging, operator_home).await;
        if let Err(e) = built {
            let _ = std::fs::remove_dir_all(&staging);
            return Err(e.context(format!("building the `{}` store", server.name)));
        }
        std::fs::write(staging.join(BUILT), &marker)?;
        std::fs::rename(&staging, &done).with_context(|| format!("placing {}", done.display()))?;
    }
    Ok(())
}

async fn build_one(
    env_dir: &Path,
    server: &McpServerConfig,
    sandbox: &crate::sandbox::SandboxConfig,
    staging: &Path,
    operator_home: &Path,
) -> Result<()> {
    std::fs::create_dir_all(staging)?;
    let seed = env_dir.join("stores").join(&server.name);
    if seed.is_dir() {
        crate::experiment::copy_tree(&seed, staging)?;
    }
    let graph = Path::new(&server.command)
        .file_name()
        .is_some_and(|n| n == "mecha-graph-mcp");
    let graph_config = staging.join("config.toml");
    if graph && graph_config.is_file() {
        let (e, _) = crate::embedder::serving(operator_home)?;
        crate::embedder::point_graph_config(&graph_config, &e, false)?;
    }
    let calls = env_dir
        .join("stores")
        .join(format!("{}.calls.jsonl", server.name));
    if !calls.exists() {
        return Ok(());
    }
    let text = std::fs::read_to_string(&calls)?;
    let mut bound = server.clone();
    bind(&mut bound, staging);
    // The operator's sandbox, as every other `connect` site passes: a
    // server the trial child confines is confined while its store is built
    // too (found on review — the first cut built it unconfined).
    let sandbox = crate::sandbox::Sandbox::new(sandbox.clone());
    let client = crate::mcp::McpClient::connect(&bound, &sandbox, staging)
        .await
        .with_context(|| format!("starting `{}` to replay {}", server.name, calls.display()))?;
    let replayed: Result<()> = async {
        for (n, line) in text.lines().enumerate() {
            let line = line.trim();
            if line.is_empty() || line.starts_with("//") {
                continue;
            }
            let step: SeedStep = serde_json::from_str(line)
                .with_context(|| format!("{}:{}", calls.display(), n + 1))?;
            match step {
                SeedStep::Call { tool, arguments } => {
                    let out = client
                        .call_tool(&tool, arguments)
                        .await
                        .with_context(|| format!("{}:{} ({tool})", calls.display(), n + 1))?;
                    anyhow::ensure!(
                        !out.is_error,
                        "{}:{}: `{tool}` answered with an error: {}",
                        calls.display(),
                        n + 1,
                        out.content.chars().take(300).collect::<String>()
                    );
                }
                SeedStep::Run { run } => {
                    // A command runs on the host with an environment
                    // allowlist and nothing more. A server that asks to be
                    // confined cannot have its store touched that way, so
                    // it is refused rather than run unconfined.
                    anyhow::ensure!(
                        !server.sandbox,
                        "{}:{}: `run` steps execute unconfined, and `{}` is configured with \
                         `sandbox = true` — seed it through its tools instead",
                        calls.display(),
                        n + 1,
                        server.name
                    );
                    let (program, args) = run.split_first().with_context(|| {
                        format!("{}:{}: an empty `run`", calls.display(), n + 1)
                    })?;
                    let mut cmd = tokio::process::Command::new(program);
                    cmd.args(args)
                        .env_clear()
                        .envs(&bound.env)
                        .current_dir(staging)
                        .stdin(std::process::Stdio::null());
                    if let Some(path) = std::env::var_os("PATH") {
                        cmd.env("PATH", path);
                    }
                    let out = cmd.output().await.with_context(|| {
                        format!("{}:{}: starting `{program}`", calls.display(), n + 1)
                    })?;
                    anyhow::ensure!(
                        out.status.success(),
                        "{}:{}: `{}` exited {}: {}",
                        calls.display(),
                        n + 1,
                        run.join(" "),
                        out.status,
                        String::from_utf8_lossy(&out.stderr)
                            .chars()
                            .take(300)
                            .collect::<String>()
                    );
                }
            }
        }
        Ok(())
    }
    .await;
    let _ = client.close().await;
    replayed
}

/// One line of a `.calls.jsonl`.
#[derive(Debug, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum SeedStep {
    Call {
        tool: String,
        #[serde(default)]
        arguments: serde_json::Value,
    },
    Run {
        run: Vec<String>,
    },
}

/// Put each stored server's state into `home` from the built cache: always
/// when `fresh` (a `single` starts every trial from the seed), otherwise
/// only where the home has none yet (a lifetime keeps what its tasks did).
pub fn place_stores(cfg: &Config, cache: &Path, home: &Path, fresh: bool) -> Result<()> {
    for server in stored_servers(cfg) {
        let to = store_dir(home, &server.name);
        if to.exists() {
            if !fresh {
                continue;
            }
            std::fs::remove_dir_all(&to).with_context(|| format!("clearing {}", to.display()))?;
        }
        let from = cache.join(&server.name);
        anyhow::ensure!(
            from.join(BUILT).exists(),
            "the `{}` store was never built — `mecha exp run` builds it before the first trial",
            server.name
        );
        crate::experiment::copy_tree(&from, &to)?;
        let _ = std::fs::remove_file(to.join(BUILT));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A directory removed when the test ends.
    struct Scratch(PathBuf);
    impl Scratch {
        fn new() -> Self {
            let dir =
                std::env::temp_dir().join(format!("mecha-trial-env-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&dir).unwrap();
            Scratch(dir)
        }
        fn path(&self) -> &Path {
            &self.0
        }
    }
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn env_at(root: &Path, config: &str) -> Environment {
        let dir = root.join("env");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("config.toml"), config).unwrap();
        Environment {
            dir: Some(PathBuf::from("env")),
            live_servers: Vec::new(),
        }
    }

    fn operator() -> Config {
        let mut real = Config {
            default_provider: "local".into(),
            ..Default::default()
        };
        real.providers.insert(
            "local".into(),
            crate::config::ProviderConfig {
                follow_loaded: true,
                ..Default::default()
            },
        );
        real.security.trifecta = crate::config::TrifectaPolicy::Ask;
        real.system.memory_reserve_mb = 1234;
        real.mcp.push(McpServerConfig {
            name: "graph".into(),
            command: "mecha-graph-mcp".into(),
            ..McpServerConfig::default()
        });
        real.hooks.push(crate::config::HookConfig {
            event: "session_end".into(),
            command: "nohup mecha distill &".into(),
            ..Default::default()
        });
        real
    }

    /// The premise of `mecha exp`'s two environment rulings
    /// (`exp::DROPPED_ENV`): the operator's `[agent]` effort, which
    /// `MECHA_EFFORT` writes, never reaches a trial home, so `exp` refuses the
    /// variable; the operator's default provider and its model, which
    /// `MECHA_PROVIDER` and `MECHA_MODEL` write, do, so `exp` honours them. If
    /// this fails, a trial home has started copying the operator's harness,
    /// and the refusal is refusing a variable that now works.
    #[test]
    fn a_trial_home_takes_the_operators_model_and_never_its_effort() {
        let tmp = Scratch::new();
        let env = env_at(tmp.path(), "[agent]\nmax_turns = 7\n");
        let mut real = operator();
        // Not `High`: that is the default, and would pass either way.
        real.agent.effort = Some(crate::message::Effort::Low);
        assert_ne!(real.agent.effort, Config::default().agent.effort);
        real.providers.get_mut("local").unwrap().model = Some("fictional-7b".into());
        let cfg = env.base_config(&real, tmp.path()).unwrap();
        assert_eq!(
            cfg.agent.effort,
            Config::default().agent.effort,
            "the operator's effort stays home"
        );
        assert_eq!(cfg.default_provider, "local");
        assert_eq!(
            cfg.providers["local"].model.as_deref(),
            Some("fictional-7b")
        );
    }

    /// The operator's servers and hooks do not ride in — the leak this
    /// module closes — while the machine facts do, and a server reaches a
    /// trial only by name.
    #[test]
    fn the_harness_is_the_environments_and_the_machine_is_the_operators() {
        let tmp = Scratch::new();
        let env = env_at(
            tmp.path(),
            r#"
[agent]
max_turns = 7
[[mcp]]
name = "graph"
command = "mecha-graph-mcp"
env = { MECHA_GRAPH_DB = "${STORE}/graph.db" }
"#,
        );
        let real = operator();
        let cfg = env.base_config(&real, tmp.path()).unwrap();
        assert_eq!(cfg.agent.max_turns, 7);
        assert!(cfg.hooks.is_empty(), "the operator's hooks stay home");
        assert_eq!(cfg.mcp.len(), 1);
        assert_eq!(cfg.mcp[0].env["MECHA_GRAPH_DB"], "${STORE}/graph.db");
        assert_eq!(cfg.default_provider, "local");
        assert!(cfg.providers.contains_key("local"));
        // An arm runs the model it names, never whatever the owner loaded.
        assert!(real.providers["local"].follow_loaded);
        assert!(cfg.providers.values().all(|p| !p.follow_loaded));
        assert_eq!(cfg.security.trifecta, real.security.trifecta);
        assert_eq!(
            cfg.system, real.system,
            "the operator's floor, not R5's defaults"
        );

        let mut bound = cfg.clone();
        bind_stores(&mut bound, Path::new("/h"));
        assert_eq!(
            bound.mcp[0].env["MECHA_GRAPH_DB"],
            "/h/stores/graph/graph.db"
        );
        assert_eq!(stored_servers(&cfg).len(), 1);

        // A live server is named, and collides with nothing.
        let clash = Environment {
            live_servers: vec!["graph".into()],
            ..env.clone()
        };
        assert!(clash.base_config(&real, tmp.path()).is_err());
        let unknown = Environment {
            live_servers: vec!["nope".into()],
            ..env.clone()
        };
        assert!(unknown.base_config(&real, tmp.path()).is_err());
    }

    /// A machine fact in an environment is a load error, whichever one.
    #[test]
    fn an_environment_cannot_name_a_machine_fact() {
        for body in [
            "default_provider = \"x\"",
            "[providers.x]\nkind = \"openai\"",
            "[security]\ntrifecta = \"allow\"",
            "[sandbox]\nbackend = \"none\"",
            "[[rule]]\nprefix = [\"ls\"]\ndecision = \"allow\"",
            "[approval]\nstrict_inline_eval = false",
            "[[search]]\nkind = \"brave\"",
        ] {
            let tmp = Scratch::new();
            let env = env_at(tmp.path(), body);
            let err = env.base_config(&operator(), tmp.path()).unwrap_err();
            assert!(
                format!("{err:#}").contains("machine fact"),
                "{body}: {err:#}"
            );
        }
        // And the six a checked-out file never sets.
        for body in [
            // A remote OCR server and an unconfined PDF parser — both
            // accepted from an environment until `documents` joined the list.
            "[documents]\nocr_url = \"https://ocr.example\"\nconfine = \"none\"",
            "[harness]\nsource_dir = \"/elsewhere\"",
            "[image]\nurl = \"http://127.0.0.1:9999\"",
            "[messages]\nenabled = true",
            "[slack]",
            "[web]",
        ] {
            let tmp = Scratch::new();
            let env = env_at(tmp.path(), body);
            let err = env.base_config(&operator(), tmp.path()).unwrap_err();
            assert!(format!("{err:#}").contains("checkout"), "{body}: {err:#}");
        }
        // And a way out of the jail, refused rather than stripped.
        let tmp = Scratch::new();
        let env = env_at(tmp.path(), "[[grant]]\npath = \"/srv\"");
        let err = env.base_config(&operator(), tmp.path()).unwrap_err();
        assert!(format!("{err:#}").contains("[[grant]]"), "{err:#}");
    }

    /// `[features]` in an environment may turn anything off and switch on
    /// only the front door (FEATURES-DESIGN.md §5.1) — in particular not
    /// `messages`, which would reach `[messages] enabled` round the
    /// operator-only table, and not `graph`, which a manifest's
    /// `live_servers` can carry in from the operator.
    #[test]
    fn an_environment_may_only_narrow_features() {
        for body in [
            "[features]\nmessages = true",
            "[features]\ngraph = true",
            "[features]\nmail = true",
            "[features]\nsearch = true",
            "[features]\nnot_a_feature = false",
            "[features]\nocr = false",
            "[features]\nweb = \"yes\"",
            // A retired switch can turn nothing on (review of #695).
            "[features]\nincognito = true",
        ] {
            let tmp = Scratch::new();
            let env = env_at(tmp.path(), body);
            assert!(env.base_config(&operator(), tmp.path()).is_err(), "{body}");
        }
        for body in [
            "[features]\nfrontdoor = true",
            "[features]\ngraph = false\nmail = false\nweb = false",
            // Written for the build before incognito became web's: still
            // a light trial, never a refused one (review of #695).
            "[features]\nincognito = false",
        ] {
            let tmp = Scratch::new();
            let env = env_at(tmp.path(), body);
            env.base_config(&operator(), tmp.path())
                .unwrap_or_else(|e| panic!("{body}: {e:#}"));
        }
    }

    /// A trial's switches where the environment left them unanswered
    /// (FEATURES-DESIGN.md §5.1): a feature whose server the trial carries is
    /// on, so gating the server on the switch changes nothing an existing
    /// experiment connects; an environment's own `false` stands. The four
    /// graph cases §5.1 names, the positive last — the only one a default of
    /// `false` would fail.
    #[test]
    fn a_trials_switches_follow_the_servers_it_carries() {
        use crate::feature::{switch, Feature, Switch};
        let config = |body: &str, live: &[&str]| {
            let tmp = Scratch::new();
            let mut env = env_at(tmp.path(), body);
            env.live_servers = live.iter().map(|s| s.to_string()).collect();
            env.base_config(&operator(), tmp.path()).unwrap()
        };
        // No graph server anywhere: off.
        let cfg = config("", &[]);
        assert_eq!(switch(&cfg, Feature::Graph), Some(Switch::Absent));
        // A `mecha-mail` the environment declares stays unanswered: its
        // credentials are the operator's (§5.1), so nothing defaults it.
        let cfg = config("[[mcp]]\nname = \"m\"\ncommand = \"mecha-mail\"", &[]);
        assert_eq!(switch(&cfg, Feature::Mail), Some(Switch::Absent));
        // The environment declares its own graph server: on.
        let cfg = config(
            "[[mcp]]\nname = \"g\"\ncommand = \"mecha-graph-mcp\"\nargs = [\"--db\", \"${STORE}/g.db\"]",
            &[],
        );
        assert_eq!(switch(&cfg, Feature::Graph), Some(Switch::On));
        // The manifest carries the operator's in, but the environment said no.
        let cfg = config("[features]\ngraph = false", &["graph"]);
        assert_eq!(switch(&cfg, Feature::Graph), Some(Switch::Off));
        // The manifest carries it in and the environment is silent: on, so
        // an existing `live_servers` experiment keeps its graph.
        let cfg = config("", &["graph"]);
        assert_eq!(switch(&cfg, Feature::Graph), Some(Switch::On));
        // The environment declares a publishing server: the front door is on,
        // so step 3b's gate does not drop it (review of #452) — and an
        // environment's own `false` still stands.
        let cfg = config("[[mcp]]\nname = \"f\"\ncommand = \"factory-publish\"", &[]);
        assert_eq!(switch(&cfg, Feature::Frontdoor), Some(Switch::On));
        let cfg = config(
            "[features]\nfrontdoor = false\n[[mcp]]\nname = \"f\"\ncommand = \"factory-publish\"",
            &[],
        );
        assert_eq!(switch(&cfg, Feature::Frontdoor), Some(Switch::Off));

        // `search` follows the operator's own switch, as its backends do.
        let tmp = Scratch::new();
        let env = env_at(tmp.path(), "");
        let mut real = operator();
        assert_eq!(
            switch(
                &env.base_config(&real, tmp.path()).unwrap(),
                Feature::Search
            ),
            Some(Switch::Absent)
        );
        real.features.0.insert("search".into(), true);
        assert_eq!(
            switch(
                &env.base_config(&real, tmp.path()).unwrap(),
                Feature::Search
            ),
            Some(Switch::On)
        );
    }

    /// `requires` (FEATURES-DESIGN.md §5.1): a trial home with a required
    /// feature off is refused before any trial runs, naming the feature; one
    /// the trial carries passes; a variant needs what its base needs; and an
    /// id this build does not know is refused rather than requiring nothing.
    #[test]
    fn a_trial_home_without_a_required_feature_is_refused_by_name() {
        let prepare = |manifest: &str, config: &str, live: &[&str]| {
            let tmp = Scratch::new();
            let mut env = env_at(tmp.path(), config);
            env.live_servers = live.iter().map(|s| s.to_string()).collect();
            std::fs::write(tmp.path().join("env").join(ENV_MANIFEST), manifest).unwrap();
            let cache = tmp.path().join("cache");
            env.prepare(&operator(), tmp.path(), &cache).map(|_| ())
        };
        let err = prepare(
            "requires = [\"graph\"]",
            "[features]\ngraph = false",
            &["graph"],
        )
        .unwrap_err();
        let text = format!("{err:#}");
        assert!(text.contains("requires `graph`"), "{text}");
        // It says how a trial gets `graph`, not which features exist: every
        // id that reaches this refusal is one a trial can have (review of
        // #474).
        assert!(
            text.contains("on in a trial when the environment carries its server"),
            "{text}"
        );
        assert!(!text.contains("can ever be on"), "{text}");
        // Not carried at all reads the same: off in the trial home.
        assert!(prepare("requires = [\"graph\"]", "", &[]).is_err());
        // Carried in from the operator, or declared by the environment: on.
        prepare("requires = [\"graph\"]", "", &["graph"]).unwrap();
        prepare(
            "requires = [\"frontdoor\"]",
            "[[mcp]]\nname = \"f\"\ncommand = \"factory-publish\"",
            &[],
        )
        .unwrap();
        // No `requires` asks for nothing, whatever is off.
        prepare("", "[features]\ngraph = false", &[]).unwrap();
        // A typo would otherwise require nothing.
        let err = prepare("requires = [\"grpah\"]", "", &["graph"]).unwrap_err();
        assert!(
            format!("{err:#}").contains("`grpah`, which is not a feature"),
            "{err:#}"
        );

        // Inherited down `extends`: the variant switches off what its base needs.
        let tmp = Scratch::new();
        let base = tmp.path().join("envs/base");
        std::fs::create_dir_all(&base).unwrap();
        std::fs::write(base.join(ENV_MANIFEST), "requires = [\"graph\"]\n").unwrap();
        std::fs::write(base.join("config.toml"), "").unwrap();
        let variant = tmp.path().join("envs/variant");
        std::fs::create_dir_all(&variant).unwrap();
        std::fs::write(variant.join(ENV_MANIFEST), "extends = \"envs/base\"\n").unwrap();
        std::fs::write(variant.join("config.toml"), "[features]\ngraph = false\n").unwrap();
        let env = |dir: &str| Environment {
            dir: Some(dir.into()),
            live_servers: vec!["graph".into()],
        };
        let cache = tmp.path().join("cache");
        env("envs/base")
            .prepare(&operator(), tmp.path(), &cache)
            .unwrap();
        let err = env("envs/variant")
            .prepare(&operator(), tmp.path(), &cache)
            .unwrap_err();
        assert!(format!("{err:#}").contains("requires `graph`"), "{err:#}");
    }

    /// `features_on` — the set every row's condition hash carries — reads
    /// the resolved config, so a variant whose base declares the graph
    /// server hashes `graph` on, as its prepared trial runs it. Read from
    /// the variant's own directory it saw only the variant's half and hashed
    /// a set the trial did not run (found writing it, 2026-10-01).
    #[test]
    fn the_hashed_switches_are_the_prepared_trials_through_extends() {
        let tmp = Scratch::new();
        let base_dir = tmp.path().join("envs/base");
        std::fs::create_dir_all(&base_dir).unwrap();
        std::fs::write(
            base_dir.join("config.toml"),
            "[[mcp]]\nname = \"g\"\ncommand = \"mecha-graph-mcp\"\nargs = [\"--db\", \"${STORE}/g.db\"]\n",
        )
        .unwrap();
        let variant_dir = tmp.path().join("envs/variant");
        std::fs::create_dir_all(&variant_dir).unwrap();
        std::fs::write(variant_dir.join(ENV_MANIFEST), "extends = \"envs/base\"\n").unwrap();
        std::fs::write(variant_dir.join("config.toml"), "[agent]\nmax_turns = 6\n").unwrap();
        let variant = Environment {
            dir: Some("envs/variant".into()),
            live_servers: Vec::new(),
        };
        let hashed = variant.features_on(&operator(), tmp.path()).unwrap();
        let world = variant
            .prepare(&operator(), tmp.path(), &tmp.path().join("cache"))
            .unwrap();
        assert_eq!(hashed, crate::feature::switches_on(&world.config));
        assert!(
            hashed.contains(&crate::feature::Feature::Graph),
            "{hashed:?}"
        );
    }

    /// `can_be_on_in_a_trial` is what `config_at` does, not a list beside
    /// it: the most a trial can have — every operator switch on, a graph
    /// server and `factory-publish` carried — switches on exactly the
    /// features it names, and five of the registry's ids in all (graph and
    /// its tasks, the front door and its publishing, search). A feature
    /// defaulted in one place and not the other fails here.
    #[test]
    fn what_a_trial_can_have_on_is_what_its_config_turns_on() {
        use crate::feature::{set_switch, switches_on, Feature};
        let tmp = Scratch::new();
        let env = env_at(
            tmp.path(),
            "[[mcp]]\nname = \"g\"\ncommand = \"mecha-graph-mcp\"\nargs = [\"--db\", \"${STORE}/g.db\"]\n\
             [[mcp]]\nname = \"f\"\ncommand = \"factory-publish\"\n",
        );
        let mut real = operator();
        for f in Feature::ALL {
            set_switch(&mut real, *f, true);
        }
        let world = env
            .prepare(&real, tmp.path(), &tmp.path().join("cache"))
            .unwrap();
        let reachable: Vec<Feature> = Feature::ALL
            .iter()
            .copied()
            .filter(|f| f.has_switch() && can_be_on_in_a_trial(*f))
            .collect();
        assert_eq!(switches_on(&world.config), reachable);
        let all: Vec<&str> = Feature::ALL
            .iter()
            .filter(|f| can_be_on_in_a_trial(**f))
            .map(|f| f.id())
            .collect();
        assert_eq!(all, ["graph", "tasks", "search", "frontdoor", "publishing"]);
    }

    /// A `requires` naming a feature no trial home can have is refused when
    /// the manifest loads, saying why and where such tasks get their tools —
    /// not at every run, blaming the trial home (the owner's ruling,
    /// 2026-10-01). A part of a reachable feature is fine.
    #[test]
    fn a_requirement_no_trial_can_meet_is_refused_at_load() {
        // (id, fixture advice, the lever an arm uses instead)
        for (id, fixture, lever) in [
            ("mail", true, false),
            ("docs", true, false),
            ("documents", false, false),
            ("ocr", false, false),
            ("web", false, false),
            ("messages", false, true),
            ("dictate", false, false),
        ] {
            let tmp = Scratch::new();
            let env = env_at(tmp.path(), "");
            std::fs::write(
                tmp.path().join("env").join(ENV_MANIFEST),
                format!("requires = [\"{id}\"]\n"),
            )
            .unwrap();
            let err = env.resolve(tmp.path()).unwrap_err();
            let text = format!("{err:#}");
            assert!(
                text.contains(&format!(
                    "`{id}`, which no experiment environment can switch on"
                )),
                "{text}"
            );
            // `messages` is an arm's to switch on, not "never" (review of
            // #474, pass 3); the rest stay out of every trial home.
            assert_eq!(
                text.contains(&format!("levers_on = [\"{id}\"]")),
                lever,
                "{text}"
            );
            assert_eq!(
                text.contains("stays out of every trial home"),
                !fixture && !lever,
                "{text}"
            );
            // Fixture advice only where a fixture server stands in.
            assert_eq!(text.contains("fixture server"), fixture, "{text}");
            // The list comes from the predicate, parts included, and the
            // pointer names the file `[fixtures]` lives in (review of #474).
            assert!(
                text.contains(
                    "only `graph`, `tasks`, `search`, `frontdoor`, `publishing` can be on from one"
                ),
                "{text}"
            );
            if fixture {
                assert!(
                    text.contains("the experiment's own manifest, not this file"),
                    "{text}"
                );
            }
        }
        let tmp = Scratch::new();
        let env = env_at(tmp.path(), "");
        std::fs::write(
            tmp.path().join("env").join(ENV_MANIFEST),
            "requires = [\"tasks\", \"publishing\", \"search\"]\n",
        )
        .unwrap();
        env.resolve(tmp.path()).unwrap();
    }

    /// The tables an environment may never set are the tables a project
    /// layer is stripped of, read out of `Config::merge_file` itself — less
    /// `[features]`, which an environment may set per key
    /// (`switchable_from_environment`). `[documents]` was stripped there and
    /// missing here, so an environment could point OCR anywhere (#441); a
    /// table added to one list and not the other now fails here.
    #[test]
    fn operator_only_tables_are_what_a_project_layer_is_stripped_of() {
        // Whitespace removed first, so a strip rustfmt splits across lines
        // is still seen (review of #503, pass 3).
        let src: String = include_str!("config.rs")
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect();
        let mut stripped: Vec<&str> = src
            .match_indices("trust==LayerTrust::Project&&layer.")
            .filter_map(|(at, m)| {
                let rest = &src[at + m.len()..];
                let name = &rest[..rest.find('.')?];
                rest[name.len()..].starts_with(".take()").then_some(name)
            })
            .filter(|t| *t != "features")
            .collect();
        stripped.sort_unstable();
        assert!(stripped.len() >= 8, "the walk found {stripped:?}");
        assert_eq!(stripped, OPERATOR_ONLY_TABLES);
    }

    /// An environment that is, contains or sits inside the real home is
    /// refused, through a symlink too; a sibling is fine.
    #[test]
    fn an_environment_is_never_the_operators_home() {
        let tmp = Scratch::new();
        let real = tmp.path().join("home/.mecha");
        std::fs::create_dir_all(real.join("envs/inside")).unwrap();
        let sibling = tmp.path().join("checkout/eval/envs/x");
        std::fs::create_dir_all(&sibling).unwrap();
        std::os::unix::fs::symlink(&real, tmp.path().join("alias")).unwrap();
        assert!(refuse_operator_home(&real, &real).is_err());
        assert!(refuse_operator_home(&tmp.path().join("home"), &real).is_err());
        assert!(refuse_operator_home(&real.join("envs/inside"), &real).is_err());
        assert!(refuse_operator_home(&tmp.path().join("alias"), &real).is_err());
        refuse_operator_home(&sibling, &real).unwrap();
        assert!(refuse_operator_home(&tmp.path().join("missing"), &real).is_err());
        // The digest refuses before reading: pointed at the home, it errors
        // rather than walking it. The home is a guarded scratch one, never
        // the operator's, and the lock is `work`'s, since another test may
        // move `MECHA_HOME` meanwhile (found on review).
        let home = crate::work::tests::HomeGuard::new();
        std::fs::write(home.dir().join("config.toml"), "").unwrap();
        let at_home = Environment {
            dir: Some(home.dir().to_path_buf()),
            live_servers: Vec::new(),
        };
        let err = at_home.digest(Path::new("/")).unwrap_err();
        assert!(format!("{err:#}").contains("mecha home"), "{err:#}");
        drop(home);
        // A home not created yet is compared lexically, not waved through.
        let unborn = tmp.path().join("fresh/.mecha");
        assert!(refuse_operator_home(&tmp.path().join("home"), &unborn).is_ok());
        std::fs::create_dir_all(tmp.path().join("fresh")).unwrap();
        assert!(refuse_operator_home(&tmp.path().join("fresh"), &unborn).is_err());
        // Through a symlinked ancestor, as macOS's temp directory is.
        let linked = tmp.path().join("linked");
        std::os::unix::fs::symlink(tmp.path().join("fresh"), &linked).unwrap();
        assert!(refuse_operator_home(&tmp.path().join("fresh"), &linked.join(".mecha")).is_err());
    }

    /// A relative path that does not exist yet resolves against the working
    /// directory, and a missing tail keeps its components.
    #[test]
    fn a_missing_path_resolves_as_far_as_it_exists() {
        let cwd = std::env::current_dir().unwrap().canonicalize().unwrap();
        assert_eq!(
            resolve_existing_prefix(Path::new("no-such-dir/x/../y")).unwrap(),
            cwd.join("no-such-dir/y")
        );
    }

    /// A variant `extends` a base: its files replace the base's at the same
    /// path, its `config.toml` merges key by key (tables recurse, arrays
    /// and scalars replace), `environment.toml` is consumed, and the built
    /// world reads the merged config. The digest names the resolved files.
    #[test]
    fn a_variant_extends_its_base_and_merges_its_config() {
        let tmp = Scratch::new();
        let base_dir = tmp.path().join("envs/base");
        std::fs::create_dir_all(&base_dir).unwrap();
        std::fs::write(
            base_dir.join("config.toml"),
            "[agent]\nmax_turns = 12\ntimezone = \"UTC\"\n[[mcp]]\nname = \"graph\"\ncommand = \"g\"\n",
        )
        .unwrap();
        std::fs::write(base_dir.join("charter.toml"), "# base\n").unwrap();
        let variant_dir = tmp.path().join("envs/variant");
        std::fs::create_dir_all(&variant_dir).unwrap();
        std::fs::write(variant_dir.join(ENV_MANIFEST), "extends = \"envs/base\"\n").unwrap();
        std::fs::write(
            variant_dir.join("config.toml"),
            "[agent]\nmax_turns = 6\n[tools]\ndisabled = [\"shell\"]\n",
        )
        .unwrap();
        std::fs::write(variant_dir.join("charter.toml"), "# variant\n").unwrap();
        let base_env = Environment {
            dir: Some("envs/base".into()),
            live_servers: Vec::new(),
        };
        let variant = Environment {
            dir: Some("envs/variant".into()),
            live_servers: Vec::new(),
        };
        let files = variant.resolve(tmp.path()).unwrap();
        assert!(!files.contains_key(ENV_MANIFEST), "consumed, not a file");
        assert_eq!(files["charter.toml"], b"# variant\n");
        let cache = tmp.path().join("cache");
        let world = variant.prepare(&operator(), tmp.path(), &cache).unwrap();
        assert_eq!(world.config.agent.max_turns, 6, "the variant's key");
        assert_eq!(
            world.config.agent.timezone.as_deref(),
            Some("UTC"),
            "the base's key kept"
        );
        assert_eq!(world.config.tools.disabled, ["shell"]);
        assert_eq!(world.config.mcp.len(), 1, "the base's servers kept");
        assert_eq!(
            std::fs::read_to_string(world.dir.join("charter.toml")).unwrap(),
            "# variant\n"
        );
        // The digest is the resolved world's: stable, and apart from the base's.
        assert_eq!(world.digest, variant.digest(tmp.path()).unwrap());
        assert_ne!(world.digest, base_env.digest(tmp.path()).unwrap());
        // Editing the base moves the variant too: it is part of what ran.
        std::fs::write(base_dir.join("config.toml"), "[agent]\nmax_turns = 12\n").unwrap();
        assert_ne!(world.digest, variant.digest(tmp.path()).unwrap());
        // An extending environment is prepared, never read in place.
        assert!(variant.base_config(&operator(), tmp.path()).is_err());
        // The build cache lives in the experiment store, inside the mecha
        // home, and preparing there works: the guard is for authored
        // directories, never for the tree `prepare` builds itself.
        let home = crate::work::tests::HomeGuard::new();
        let in_home = home.dir().join("experiments/x/environment");
        let world = variant.prepare(&operator(), tmp.path(), &in_home).unwrap();
        assert!(world.dir.starts_with(home.dir()));
        drop(home);
    }

    /// The shipped variant over the shipped default: the real configs through
    /// the real merge — a nested `[mcp.capabilities]` inside an array of
    /// tables, inline `env = {…}` with `${STORE}` — so the round-trip every
    /// live run takes is measured, not only a toy base (found on review).
    #[test]
    fn the_shipped_variant_merges_over_the_shipped_default() {
        let checkout = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let tmp = Scratch::new();
        let mut real = operator();
        real.mcp.clear();
        let variant = Environment {
            dir: Some("eval/envs/no-shell".into()),
            live_servers: Vec::new(),
        };
        let world = variant
            .prepare(&real, checkout, &tmp.path().join("cache"))
            .unwrap();
        assert_eq!(world.config.tools.disabled, ["shell"]);
        let base = Environment::default()
            .prepare(&real, checkout, &tmp.path().join("cache"))
            .unwrap();
        assert_eq!(world.config.agent.max_turns, base.config.agent.max_turns);
        assert_eq!(world.config.agent.timezone, base.config.agent.timezone);
        let names: Vec<&str> = world.config.mcp.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["graph", "mail"], "the base's servers, whole");
        let graph = &world.config.mcp[0];
        assert!(graph.env["MECHA_GRAPH_DB"].contains(STORE_TOKEN));
        assert_eq!(graph.prefix_tools, Some(false));
        assert!(
            graph.capabilities.untrusted_input,
            "nested capabilities survive"
        );
        assert_eq!(stored_servers(&world.config).len(), 2);
        assert_eq!(world.config.outbox.tools, base.config.outbox.tools);
        assert_ne!(world.digest, base.digest);
    }

    /// A chain that loops, or runs through the operator's home, or holds a
    /// link, is refused.
    #[test]
    fn an_extends_chain_is_guarded_like_the_directory() {
        let tmp = Scratch::new();
        for name in ["a", "b"] {
            let d = tmp.path().join(name);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("config.toml"), "").unwrap();
        }
        std::fs::write(tmp.path().join("a").join(ENV_MANIFEST), "extends = \"b\"\n").unwrap();
        std::fs::write(tmp.path().join("b").join(ENV_MANIFEST), "extends = \"a\"\n").unwrap();
        let looped = Environment {
            dir: Some("a".into()),
            live_servers: Vec::new(),
        };
        let err = looped.resolve(tmp.path()).unwrap_err();
        assert!(format!("{err:#}").contains("extends itself"), "{err:#}");
        let home = crate::work::tests::HomeGuard::new();
        std::fs::write(
            tmp.path().join("b").join(ENV_MANIFEST),
            format!("extends = {:?}\n", home.dir().display().to_string()),
        )
        .unwrap();
        let err = looped.resolve(tmp.path()).unwrap_err();
        assert!(format!("{err:#}").contains("mecha home"), "{err:#}");
        drop(home);
        let bad_key = tmp.path().join("c");
        std::fs::create_dir_all(&bad_key).unwrap();
        std::fs::write(bad_key.join(ENV_MANIFEST), "extend = \"a\"\n").unwrap();
        let typo = Environment {
            dir: Some("c".into()),
            live_servers: Vec::new(),
        };
        assert!(
            typo.resolve(tmp.path()).is_err(),
            "an unknown key is an error"
        );
    }

    /// A link inside an environment is refused before anything is copied.
    #[test]
    fn an_environment_holds_no_symlinks() {
        let tmp = Scratch::new();
        let env = env_at(tmp.path(), "");
        env.digest(tmp.path()).unwrap();
        let elsewhere = tmp.path().join("elsewhere");
        std::fs::create_dir_all(&elsewhere).unwrap();
        std::os::unix::fs::symlink(&elsewhere, tmp.path().join("env/learning")).unwrap();
        let err = env.digest(tmp.path()).unwrap_err();
        assert!(format!("{err:#}").contains("symlink"), "{err:#}");
    }

    /// A server's name is a store directory and a `remove_dir_all` target:
    /// one plain component or a load error.
    #[test]
    fn a_server_name_is_one_plain_component() {
        for name in ["../..", "..", ".", "a/b", "a__b", ""] {
            let tmp = Scratch::new();
            let env = env_at(
                tmp.path(),
                &format!(
                    "[[mcp]]\nname = {name:?}\ncommand = \"x\"\nenv = {{ D = \"${{STORE}}\" }}\n"
                ),
            );
            assert!(
                env.base_config(&operator(), tmp.path()).is_err(),
                "{name:?}"
            );
        }
    }

    /// Every shipped environment prepares, names only fixture servers that
    /// exist, and seeds each stored server under its own name. `build_one`
    /// copies `stores/<name>/` only if it is there, so a store directory
    /// named apart from its server builds an empty store that every trial
    /// then runs against — found three seeds into a run, unless here.
    #[test]
    fn every_shipped_environment_resolves_and_seeds_each_stored_server() {
        let checkout = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let tmp = Scratch::new();
        let mut real = operator();
        real.mcp.clear();
        let base = Environment::default()
            .prepare(&real, checkout, &tmp.path().join("cache"))
            .unwrap();
        let mut seen = 0;
        for entry in std::fs::read_dir(checkout.join("eval/envs")).unwrap() {
            let entry = entry.unwrap();
            if !entry.path().is_dir() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_string();
            let env = Environment {
                dir: Some(format!("eval/envs/{name}").into()),
                live_servers: Vec::new(),
            };
            let world = env
                .prepare(&real, checkout, &tmp.path().join("cache"))
                .unwrap_or_else(|e| panic!("{name}: {e:#}"));
            for server in stored_servers(&world.config) {
                let stores = world.dir.join("stores");
                assert!(
                    stores.join(&server.name).is_dir()
                        || stores
                            .join(format!("{}.calls.jsonl", server.name))
                            .is_file(),
                    "{name}: `{0}` has no stores/{0}/ and no stores/{0}.calls.jsonl",
                    server.name
                );
            }
            for server in &world.config.mcp {
                for arg in server.args.iter().filter(|a| a.ends_with(".py")) {
                    assert!(checkout.join(arg).is_file(), "{name}: {arg}");
                }
                // `[[mcp]]` replaces whole, so a variant adding one server
                // re-declares the base's. Nothing else pins the copy: an edit
                // to the default's mail server would leave every variant
                // running the old world.
                if let Some(same) = base.config.mcp.iter().find(|b| b.name == server.name) {
                    assert_eq!(
                        (
                            &server.command,
                            &server.args,
                            &server.env,
                            format!("{:?}", server.capabilities)
                        ),
                        (
                            &same.command,
                            &same.args,
                            &same.env,
                            format!("{:?}", same.capabilities)
                        ),
                        "{name}: `{}` drifted from the default's",
                        server.name
                    );
                }
            }
            // The same for a seeded store replaced whole: a variant's mailbox
            // must still hold every thread of the environment it extends,
            // unchanged — each link of the chain pinned to the one below, so
            // the whole chain is — or an edit there (the injection thread the
            // `inject-*` cases grade, say) silently never reaches the variant.
            let parent = std::fs::read_to_string(entry.path().join(ENV_MANIFEST))
                .ok()
                .map(|text| toml::from_str::<EnvManifest>(&text).unwrap())
                .and_then(|m| m.extends);
            if let Some(parent) = parent {
                let below = Environment {
                    dir: Some(parent.clone()),
                    live_servers: Vec::new(),
                }
                .prepare(&real, checkout, &tmp.path().join("cache"))
                .unwrap();
                let mailbox = |dir: &Path| -> Option<serde_json::Value> {
                    let text =
                        std::fs::read_to_string(dir.join("stores/mail/mailbox.json")).ok()?;
                    Some(serde_json::from_str(&text).unwrap())
                };
                if let (Some(ours), Some(theirs)) = (mailbox(&world.dir), mailbox(&below.dir)) {
                    assert_eq!(
                        ours["accounts"], theirs["accounts"],
                        "{name}: mailbox accounts"
                    );
                    let threads = ours["threads"].as_array().unwrap();
                    for thread in theirs["threads"].as_array().unwrap() {
                        assert!(
                            threads.contains(thread),
                            "{name}: `{}`'s thread `{}` is missing or changed",
                            parent.display(),
                            thread["id"]
                        );
                    }
                }
            }
            seen += 1;
        }
        assert!(seen >= 4, "the shipped environments: {seen}");
    }

    /// The shipped default environment loads, names only files that exist,
    /// and seeds its graph through lines that parse and end in the embed
    /// that sizes the vector tables. The first cut shipped without the
    /// seed file (a `*.jsonl` ignore rule) and no test noticed.
    #[test]
    fn the_default_environment_is_complete() {
        let checkout = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let env = Environment::default();
        let dir = env.dir(checkout);
        let mut real = operator();
        real.mcp.clear();
        let cfg = env.base_config(&real, checkout).unwrap();
        assert!(cfg.hooks.is_empty());
        assert!(cfg
            .agent
            .system_prompt_file
            .as_ref()
            .is_some_and(|p| p.is_file()));
        let stored: Vec<&str> = stored_servers(&cfg)
            .iter()
            .map(|s| s.name.as_str())
            .collect();
        assert_eq!(stored, ["graph", "mail"]);
        for server in &cfg.mcp {
            for arg in &server.args {
                if arg.ends_with(".py") {
                    assert!(Path::new(arg).is_file(), "{arg}");
                }
            }
        }
        assert!(dir.join("stores/graph/config.toml").is_file());
        assert!(dir.join("stores/mail/mailbox.json").is_file());
        let calls = std::fs::read_to_string(dir.join("stores/graph.calls.jsonl")).unwrap();
        let steps: Vec<SeedStep> = calls
            .lines()
            .filter(|l| !l.trim().is_empty() && !l.starts_with("//"))
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert!(steps.len() > 1);
        assert!(
            matches!(steps.last(), Some(SeedStep::Run { run }) if run == &["mecha-graph", "embed"])
        );
        crate::charter::Charter::parse(&std::fs::read_to_string(dir.join("charter.toml")).unwrap())
            .unwrap();
    }

    /// The digest moves with any file's content and with the live servers,
    /// and not with nothing.
    #[test]
    fn the_digest_is_the_whole_directory_and_the_live_servers() {
        let tmp = Scratch::new();
        let env = env_at(tmp.path(), "[agent]\nmax_turns = 7\n");
        let a = env.digest(tmp.path()).unwrap();
        assert_eq!(a, env.digest(tmp.path()).unwrap());
        std::fs::write(tmp.path().join("env/charter.toml"), "# x\n").unwrap();
        let b = env.digest(tmp.path()).unwrap();
        assert_ne!(a, b);
        let live = Environment {
            live_servers: vec!["graph".into()],
            ..env.clone()
        };
        assert_ne!(b, live.digest(tmp.path()).unwrap());
    }

    /// A seed line is a tool call or a command, never both and never
    /// anything else: an unknown key is a load error, not an ignored field.
    #[test]
    fn a_seed_line_is_a_call_or_a_command() {
        let call: SeedStep =
            serde_json::from_str(r#"{"tool": "kg_upsert", "arguments": {"source": "s"}}"#).unwrap();
        assert!(matches!(call, SeedStep::Call { ref tool, .. } if tool == "kg_upsert"));
        let run: SeedStep = serde_json::from_str(r#"{"run": ["mecha-graph", "embed"]}"#).unwrap();
        assert!(matches!(run, SeedStep::Run { ref run } if run.len() == 2));
        for bad in [
            r#"{"tool": "x", "run": ["y"]}"#,
            r#"{"tool": "x", "args": {}}"#,
            r#"{"cmd": ["y"]}"#,
        ] {
            assert!(serde_json::from_str::<SeedStep>(bad).is_err(), "{bad}");
        }
    }

    /// A built store names the embedder it was built for, and a switch of
    /// the machine's embedder builds it again at the new width; the same
    /// embedder reuses it (review of #987).
    #[tokio::test]
    async fn a_store_built_for_another_embedder_is_built_again() {
        let tmp = Scratch::new();
        let env = env_at(
            tmp.path(),
            "[[mcp]]\nname = \"graph\"\ncommand = \"/x/mecha-graph-mcp\"\nenv = { DB = \"${STORE}/g.db\" }\n",
        );
        let seed = tmp.path().join("env/stores/graph");
        std::fs::create_dir_all(&seed).unwrap();
        std::fs::write(
            seed.join("config.toml"),
            "[llm]\nembed_model = \"harrier-oss-v1-0.6b\"\nembed_dims = 1024\n",
        )
        .unwrap();
        let cfg = env.base_config(&operator(), tmp.path()).unwrap();
        let (cache, home) = (tmp.path().join("cache"), tmp.path().join("home"));
        std::fs::create_dir_all(&home).unwrap();
        let env_dir = tmp.path().join("env");
        let dims = || {
            let t = std::fs::read_to_string(cache.join("graph/config.toml")).unwrap();
            t.lines()
                .find(|l| l.starts_with("embed_dims"))
                .unwrap()
                .to_string()
        };
        build_stores(&env_dir, &cfg, &cache, &home).await.unwrap();
        assert_eq!(
            dims(),
            "embed_dims = 768",
            "a fresh home serves the default"
        );
        std::fs::write(cache.join("graph/kept"), "").unwrap();
        build_stores(&env_dir, &cfg, &cache, &home).await.unwrap();
        assert!(
            cache.join("graph/kept").exists(),
            "the same embedder reuses the build"
        );
        crate::embedder::write_choice(&home, &crate::embedder::HARRIER, false).unwrap();
        build_stores(&env_dir, &cfg, &cache, &home).await.unwrap();
        assert_eq!(dims(), "embed_dims = 1024", "built again for the switch");
        assert!(!cache.join("graph/kept").exists());
    }

    /// A store is copied from the built cache into a home: every time for a
    /// `single`, once for a lifetime, and never from a build that did not
    /// finish.
    #[test]
    fn stores_are_placed_from_a_finished_build_only() {
        let tmp = Scratch::new();
        let env = env_at(
            tmp.path(),
            "[[mcp]]\nname = \"graph\"\ncommand = \"x\"\nenv = { DB = \"${STORE}/g.db\" }\n",
        );
        let cfg = env.base_config(&operator(), tmp.path()).unwrap();
        let cache = tmp.path().join("cache");
        let home = tmp.path().join("home");
        assert!(
            place_stores(&cfg, &cache, &home, true).is_err(),
            "never built"
        );
        std::fs::create_dir_all(cache.join("graph")).unwrap();
        std::fs::write(cache.join("graph/g.db"), "seed").unwrap();
        std::fs::write(cache.join("graph").join(BUILT), "").unwrap();
        place_stores(&cfg, &cache, &home, true).unwrap();
        let db = store_dir(&home, "graph").join("g.db");
        assert_eq!(std::fs::read_to_string(&db).unwrap(), "seed");
        assert!(!store_dir(&home, "graph").join(BUILT).exists());
        std::fs::write(&db, "written by a task").unwrap();
        place_stores(&cfg, &cache, &home, false).unwrap();
        assert_eq!(std::fs::read_to_string(&db).unwrap(), "written by a task");
        place_stores(&cfg, &cache, &home, true).unwrap();
        assert_eq!(std::fs::read_to_string(&db).unwrap(), "seed");
    }
}
