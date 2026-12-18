//! A long-lived surface following the router's loaded model, turn by turn.
//!
//! `mecha serve` (chat and the voice facade), `voice-serve` and the Slack
//! connector build one agent and serve every conversation from it. Under the
//! llama-server router the request's `model` field *selects* (§14, D12), so an
//! agent resolved at startup names the model that was loaded then — and once
//! the owner switches, that surface's next turn loads the old model back. The
//! owner's ruling (2026-09-27): **one model serves every surface, and a switch
//! from any of them is a switch for all of them.** So these surfaces follow.
//!
//! [`Follower::follow`] is called before each turn. It re-observes the router
//! and, when the loaded model is no longer the one the current binding was
//! built on, rebuilds through [`setup::prepare`] — the same code that built it
//! at startup, so every value derived from the provider is derived again:
//! the context window and with it the compaction threshold and the tool-output
//! budget, sampling, vision, pricing, the subagents' own providers. A switch
//! already costs a model load of ten to forty seconds; one rebuild beside it,
//! MCP servers included, is noise, and it happens only when the model changed.
//!
//! **A run keeps the binding it started with** — the binding is an `Arc`,
//! taken once at the top of a turn — **but that does not keep the model.** The
//! router evicts only an idle model, which protects one *request*, not a run:
//! between a run's requests the model is idle, a switch made then completes,
//! and the run's next request names its own model and loads it back — after
//! which every following surface follows that. The same holds for a run in
//! any per-run process (a trigger, `mecha run`), and for the title a web chat
//! names after its run. Whether a switch should wait for runs, or runs should
//! re-follow between requests, is an open question for the owner
//! (REMOTE-SURFACE-DESIGN §14); nothing here claims either.
//!
//! **The config is read from disk on every turn**, because a rebuild does
//! (`setup::prepare` loads it), and the two must agree: resolving against the
//! startup file while building from the current one would miss a provider
//! added since, and gate on a sandbox the rebuilt agent no longer has. A file
//! that does not load keeps the current binding and says so once — it never
//! wedges every surface on the next switch.
//!
//! **Not following is sometimes right, and never silent:**
//! - A surface started with `--provider` or `--model` is pinned and does not
//!   move — but it still observes, because the background permit pool is
//!   sized to whatever is loaded (`router::background_seats`).
//! - A router that was not seen (restarting, down, unreadable), or seen with a
//!   model resident that no entry names or several do, or with more than one
//!   model resident (a swap mid-flight), is no evidence of *which* entry to
//!   move to, so the binding stays. Moving to the default on that would have
//!   the next request load production over the owner's choice.
//! - A rebuild that fails fails the turn, loudly. Falling back to the old
//!   binding would have its request load the old model — silently undoing the
//!   owner's switch, which is the degrading-guard shape.

use crate::setup::{self, Prepared};
use crate::GlobalOpts;
use anyhow::{Context, Result};
use mecha_core::agent::Agent;
use mecha_core::config::Config;
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};

/// What a surface takes from one [`setup::prepare`]: the agent and everything
/// read off the build beside it. Replaced whole on a switch, never edited.
pub struct Bound {
    pub agent: Arc<Agent>,
    pub provider_name: String,
    pub model: String,
    /// The resolved provider's window, for the context gauge.
    pub context_window: Option<u64>,
    /// For `RunConfig::levers_off`: the switches are not readable off an agent.
    pub levers_off: Vec<mecha_core::harness::Lever>,
    /// For `RunConfig::rules_hash`, carried the same way.
    pub rules: mecha_core::learning::RulesCarried,
    /// The resolved config this binding was built from, for `RunConfig::of`.
    pub config: Config,
    pub workspace: PathBuf,
    /// The todo tool in this agent's registry. Carried across a rebuild — the
    /// old handle is handed to `setup::prepare_carrying`, which registers it
    /// before the subagents are built — because its lists are keyed by each
    /// run's jail and live in memory: a switch must not wipe the plan of
    /// every open conversation, nor split the parent's list from its children's.
    pub todo: Option<Arc<mecha_core::tool::todo::TodoTool>>,
    /// The skill tool in this agent's registry, when the build carries
    /// skills. Handed to the next build as the todo handle is, so what each
    /// open conversation loaded survives the switch (`setup::Carried`).
    pub skill: Option<Arc<mecha_core::tool::skill::SkillTool>>,
    /// Which build this is, counting from 1. A surface records a fresh
    /// `RunConfig` into a conversation when the generation it last recorded
    /// is not the one its next turn runs on — so a transcript that crossed a
    /// switch says which model answered each run, not only the first.
    pub generation: u64,
    /// How many slots (`-np`) the server this binding's model is served
    /// from had when the binding was built — `router::Seen::slots`, read off
    /// the router's own `/props` by the observation that resolved it. `None`
    /// is unknown: no router, or one that did not say. Taken at build time,
    /// and a binding is rebuilt when the resident model moves, so it is stale
    /// only if a preset's `parallel` is edited under the same model — until
    /// the next switch.
    pub slots: Option<u64>,
    /// Dropping an MCP client kills its server; held as long as any run holds
    /// this binding.
    _mcp: Vec<Arc<mecha_core::mcp::McpClient>>,
}

impl Bound {
    fn from_prepared(
        p: Prepared,
        generation: u64,
        seen: &[mecha_core::provider::router::Seen],
    ) -> Self {
        let context_window = p
            .config
            .providers
            .get(&p.provider_name)
            .and_then(|c| c.context_window);
        // The router serving the provider this build resolved — not the
        // default's, which a pinned surface may not be on.
        let slots = p
            .config
            .providers
            .get(&p.provider_name)
            .and_then(|c| c.base_url.as_deref())
            .map(mecha_core::provider::router::base)
            .and_then(|b| seen.iter().find(|s| s.base_url == b))
            .and_then(|s| s.slots);
        Bound {
            agent: Arc::new(p.agent),
            provider_name: p.provider_name,
            model: p.model,
            context_window,
            levers_off: p.levers_off,
            rules: p.rules,
            config: p.config,
            workspace: p.workspace,
            todo: p.todo,
            skill: p.skill,
            generation,
            slots,
            _mcp: p._mcp,
        }
    }

    /// The MCP clients, for a surface that probes their health.
    pub fn mcp(&self) -> &[Arc<mecha_core::mcp::McpClient>] {
        &self._mcp
    }
}

/// What a surface adds to a fresh build before it is shared — `serve`'s
/// `ask_user`, routed to the session that asked. Run on every rebuild, so a
/// switch never produces an agent missing a tool the surface registered.
pub type Finish = Box<dyn Fn(&mut Prepared) + Send + Sync>;

pub struct Follower {
    opts: GlobalOpts,
    /// Named by `--provider` or `--model`: observed, never moved.
    pinned: bool,
    /// Asks the router at all. Off only for a test's fixed binding.
    observes: bool,
    /// A test's stand-in for "the router moved and the next `follow` rebuilt":
    /// installed by the next `follow`, never by `current()`.
    #[cfg(test)]
    on_next_follow: Mutex<Option<Arc<Bound>>>,
    finish: Finish,
    current: RwLock<Arc<Bound>>,
    /// One rebuild at a time: concurrent turns that all see the switch wait
    /// for the first to finish and take its result.
    rebuilding: tokio::sync::Mutex<()>,
    generations: AtomicU64,
    /// `observe` returns the same warning every turn while its cause stands;
    /// each is logged once per occurrence — forgotten when its condition
    /// clears (`observe`) — not once per message.
    warned: Mutex<HashSet<String>>,
    /// Where a run's hold is written: the mecha home's store when `None`
    /// (`Holds::open_default`), and a directory of its own for a test's fixed
    /// binding. Read from `MECHA_HOME` at each turn, a test's holds landed in
    /// whichever home another test had moved it to, and that test's cleanup
    /// deleted the directory between the hold's `create_dir` and its write:
    /// "No such file or directory" from a persona call test on macOS CI
    /// (#939, 2026-12-05). Outside a moved home they landed in the
    /// developer's own `~/.mecha/holds`, where a real switch waits on them.
    holds_dir: Option<PathBuf>,
    /// A test's hold store is removed when the follower drops.
    #[cfg(test)]
    _holds_guard: Option<mecha_core::testdir::TestDir>,
}

impl Follower {
    /// Build the first binding. `opts` are the surface's own, exactly as it
    /// would have handed them to `setup::prepare`.
    pub async fn start(opts: GlobalOpts, finish: Finish) -> Result<Self> {
        let cfg = load_config(&opts)?;
        let pinned = opts.provider.is_some() || opts.model.is_some();
        let warned = Mutex::new(HashSet::new());
        let (seen, named) = observe(&cfg, pinned, command_line(&opts), &warned).await;
        let generations = AtomicU64::new(0);
        let want = resolve(&cfg, pinned, &seen);
        // Never over a `--model`: that is the owner's name, not the server's.
        let asks = if opts.model.is_none() {
            let entry = want
                .clone()
                .or_else(|| opts.provider.clone())
                .unwrap_or_else(|| cfg.default_provider.clone());
            asked_name(&cfg, &entry, &named)
        } else {
            None
        };
        let first = build(&opts, &finish, &generations, want, asks, None, &seen).await?;
        Ok(Follower {
            opts,
            pinned,
            observes: true,
            #[cfg(test)]
            on_next_follow: Mutex::new(None),
            finish,
            current: RwLock::new(first),
            rebuilding: tokio::sync::Mutex::new(()),
            generations,
            warned,
            holds_dir: None,
            #[cfg(test)]
            _holds_guard: None,
        })
    }

    fn warn_once(&self, w: String) {
        if self
            .warned
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(w.clone())
        {
            tracing::warn!("{w}");
        }
    }

    /// The router this surface's model is served from, when it is a local
    /// server on this machine — what a run's hold is keyed by (D13).
    ///
    /// Wider than what `mecha model use` switches (routers a `follow_loaded`
    /// entry points at) on purpose: holding a local server that no switch
    /// targets costs nothing, and the narrower rule would let a pinned run on
    /// a switchable router go unheld. Do not "fix" the asymmetry.
    pub fn router_base(&self) -> Option<String> {
        let bound = self.current();
        let url = bound
            .config
            .providers
            .get(&bound.provider_name)
            .filter(|p| p.kind == "local")?
            .base_url
            .as_deref()?;
        mecha_core::provider::router::is_loopback(url)
            .then(|| mecha_core::provider::router::base(url))
    }

    /// A turn's start under D13: hold the router — waiting out any pending
    /// switch, and telling `on_wait` which — *then* follow it. In that order,
    /// so a turn can never resolve the old model and then wait out the switch
    /// that replaces it. The caller keeps the hold until the run, and the
    /// title named after it, have ended; dropping it is what lets a switch go.
    pub async fn enter(
        &self,
        what: &str,
        on_wait: impl FnMut(&mecha_core::hold::Switch),
    ) -> Result<(Option<mecha_core::hold::Held>, Arc<Bound>)> {
        let held = match self.router_base() {
            Some(base) => Some(self.holds()?.hold_when_clear(&base, what, on_wait).await?),
            None => None,
        };
        Ok((held, self.follow().await?))
    }

    /// The hold store this surface's runs write to (`holds_dir`).
    fn holds(&self) -> Result<mecha_core::hold::Holds> {
        match &self.holds_dir {
            Some(dir) => Ok(mecha_core::hold::Holds::new(dir.clone())),
            None => mecha_core::hold::Holds::open_default(),
        }
    }

    /// [`enter`](Self::enter)'s hold without the wait, for a surface that must
    /// not wait in place (the Slack connector's single event loop): `Err` is
    /// the pending switch, and the caller defers the turn until it clears.
    pub fn try_hold(
        &self,
        what: &str,
    ) -> Result<std::result::Result<Option<mecha_core::hold::Held>, mecha_core::hold::Switch>> {
        let Some(base) = self.router_base() else {
            return Ok(Ok(None));
        };
        Ok(self.holds()?.try_hold(&base, what)?.map(Some))
    }

    /// The binding as it stands, without asking the router. For what is not a
    /// turn: the page's session listing, a health probe.
    /// The options every agent of this surface is built with.
    pub fn opts(&self) -> &GlobalOpts {
        &self.opts
    }

    pub fn current(&self) -> Arc<Bound> {
        Arc::clone(&self.current.read().unwrap_or_else(|e| e.into_inner()))
    }

    /// The binding the next turn should run on: re-observe the router, and
    /// rebuild if the loaded model moved. Call once per turn, before taking
    /// any lock the turn holds, and use the result for the whole turn.
    pub async fn follow(&self) -> Result<Arc<Bound>> {
        if !self.observes {
            #[cfg(test)]
            if let Some(next) = self
                .on_next_follow
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take()
            {
                *self.current.write().unwrap_or_else(|e| e.into_inner()) = next;
            }
            return Ok(self.current());
        }
        let cfg = match load_config(&self.opts) {
            Ok(cfg) => cfg,
            Err(e) => {
                self.warn_once(format!(
                    "the config did not load, so this surface stays on [providers.{}] until \
                     it does: {e:#}",
                    self.current().provider_name
                ));
                return Ok(self.current());
            }
        };
        let (seen, named) =
            observe(&cfg, self.pinned, command_line(&self.opts), &self.warned).await;
        let want = match resolve(&cfg, self.pinned, &seen) {
            Some(want) => want,
            // `--provider` on an entry that names no model pins the entry,
            // not a model: its name is the server's, asked each turn as
            // `start` asked it, so a `mecha model use` is followed rather
            // than loaded back. `--model` alone freezes the name (review of
            // #637).
            None => {
                let cur = self.current().provider_name.clone();
                let asks = asked_name(&cfg, &cur, &named).is_some();
                if !pinned_entry_asks(&self.opts, asks) {
                    return Ok(self.current());
                }
                cur
            }
        };
        // A default that names no model asks for what its server serves, as
        // this probe read it: a surface that outlives a `mecha model use`
        // moves with it rather than load the old pick back (review of #637).
        let asks = asked_name(&cfg, &want, &named);
        let stays = |cur: &Bound| stays(&cur.provider_name, &cur.model, &want, asks.as_deref());
        if stays(&self.current()) {
            return Ok(self.current());
        }
        let _one = self.rebuilding.lock().await;
        // Another turn may have rebuilt while this one waited.
        let cur = self.current();
        if stays(&cur) {
            return Ok(cur);
        }
        let built = build(
            &self.opts,
            &self.finish,
            &self.generations,
            Some(want.clone()),
            asks.clone(),
            Some(&cur),
            &seen,
        );
        let bound = built.await.with_context(|| {
            format!(
                "the router's loaded model is now served by [providers.{want}], and the agent \
                 could not be rebuilt for it — this turn stops rather than run on \
                 [providers.{}], whose request would load that model back",
                cur.provider_name
            )
        })?;
        tracing::info!(
            "following the router: [providers.{}] ({}) → [providers.{}] ({})",
            cur.provider_name,
            cur.model,
            bound.provider_name,
            bound.model
        );
        *self.current.write().unwrap_or_else(|e| e.into_inner()) = Arc::clone(&bound);
        Ok(bound)
    }
}

#[cfg(test)]
impl Follower {
    /// A binding that never moves and never asks a router, around an agent a
    /// test built itself — the surfaces' tests drive a scripted provider.
    pub fn fixed(agent: Agent, provider_name: &str, model: &str, config: Config) -> Self {
        let bound = Bound {
            agent: Arc::new(agent),
            provider_name: provider_name.into(),
            model: model.into(),
            context_window: None,
            levers_off: Vec::new(),
            rules: Default::default(),
            config: config.clone(),
            workspace: PathBuf::new(),
            todo: None,
            skill: None,
            generation: 1,
            slots: None,
            _mcp: Vec::new(),
        };
        let holds = mecha_core::testdir::TestDir::new("test-holds");
        Follower {
            opts: GlobalOpts::default(),
            pinned: true,
            observes: false,
            on_next_follow: Mutex::new(None),
            finish: Box::new(|_| {}),
            current: RwLock::new(Arc::new(bound)),
            rebuilding: tokio::sync::Mutex::new(()),
            generations: AtomicU64::new(1),
            warned: Mutex::new(HashSet::new()),
            // Never the mecha home's: see the field.
            holds_dir: Some(holds.to_path_buf()),
            _holds_guard: Some(holds),
        }
    }

    /// [`fixed`](Self::fixed), on a server with `slots` slots — as the
    /// router's observation would have recorded it.
    pub fn with_slots(mut self, slots: Option<u64>) -> Self {
        let current = self.current.get_mut().unwrap_or_else(|e| e.into_inner());
        Arc::get_mut(current)
            .expect("a fixed binding nothing else holds yet")
            .slots = slots;
        self
    }

    /// [`fixed`](Self::fixed), carrying a plan store the way
    /// `setup::prepare` registers one — so a test can put a plan in a
    /// session's jail and ask each read that serves it.
    pub fn with_todo(mut self, todo: Arc<mecha_core::tool::todo::TodoTool>) -> Self {
        Arc::get_mut(self.current.get_mut().unwrap_or_else(|e| e.into_inner()))
            .expect("a fresh binding has one owner")
            .todo = Some(todo);
        self
    }
}

/// Children a held one-run process covers with its hold: processes it waits on
/// that run a model but cannot hold for themselves — `exp run`'s trials, whose
/// holds would land in their own `MECHA_HOME` where no switch looks. "Switch
/// now" reaches them by pid: the signal a one-run process sends itself reaches
/// only itself, where a terminal Ctrl-C reaches the whole group, and a trial
/// left running loads the old model back over the switch (review of #350).
/// Signalling the group instead would also reach whatever started `mecha` —
/// a hook, or `serve`.
static COVERED: Mutex<Vec<u32>> = Mutex::new(Vec::new());

/// Covered while this guard lives.
pub struct Covered(u32);

impl Drop for Covered {
    fn drop(&mut self) {
        let mut covered = COVERED.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(i) = covered.iter().position(|p| *p == self.0) {
            covered.swap_remove(i);
        }
    }
}

/// Cover the child with `pid` until the guard drops.
pub fn cover_child(pid: u32) -> Covered {
    COVERED.lock().unwrap_or_else(|e| e.into_inner()).push(pid);
    Covered(pid)
}

/// Send each covered child the interrupt a terminal Ctrl-C would. Returns how
/// many were asked.
pub fn interrupt_covered_children() -> usize {
    let covered = COVERED.lock().unwrap_or_else(|e| e.into_inner()).clone();
    for pid in &covered {
        if let Ok(pid) = libc::pid_t::try_from(*pid) {
            // SAFETY: signalling a process this one started and still covers.
            unsafe {
                libc::kill(pid, libc::SIGINT);
            }
        }
    }
    covered.len()
}

/// A hold on the router `provider` (the default when `None`) is served from,
/// for a process that is not a long-lived surface: a command that is one run
/// (`main`), and each trigger fire. `None` when that provider is not a local
/// server on this machine — nothing to switch there. Waits out a pending
/// switch first, saying so on stderr, which is where these processes speak.
pub async fn hold_router(
    cfg: &Config,
    provider: Option<&str>,
    what: &str,
) -> Result<Option<mecha_core::hold::Held>> {
    let name = provider.unwrap_or(&cfg.default_provider);
    let Some(url) = cfg
        .providers
        .get(name)
        .filter(|p| p.kind == "local")
        .and_then(|p| p.base_url.as_deref())
        .filter(|u| mecha_core::provider::router::is_loopback(u))
    else {
        return Ok(None);
    };
    let held = mecha_core::hold::Holds::open_default()?
        .hold_when_clear(&mecha_core::provider::router::base(url), what, |switch| {
            eprintln!(
                "mecha: the model is switching to {} (since {}) — waiting for it to load; \
                 `mecha model cancel-switch` asks a waiting switch to stop or clears a stale file",
                switch.to,
                switch.started_at.format("%H:%M:%SZ")
            )
        })
        .await?;
    Ok(Some(held))
}

#[cfg(test)]
impl Follower {
    /// Install a new binding under the next generation — what a turn sees
    /// after `follow` rebuilt for a switch, without a router or a rebuild.
    /// Like [`switch_to`](Self::switch_to), but seen only by the next
    /// `follow` — what an outside switch looks like to a surface that has not
    /// asked yet: `current()` still names the old model until something follows.
    pub fn switch_on_next_follow(
        &self,
        agent: Agent,
        provider_name: &str,
        model: &str,
        config: Config,
    ) {
        let generation = self.generations.fetch_add(1, Ordering::Relaxed) + 1;
        let bound = Bound {
            agent: Arc::new(agent),
            provider_name: provider_name.into(),
            model: model.into(),
            context_window: None,
            levers_off: Vec::new(),
            rules: Default::default(),
            config,
            workspace: PathBuf::new(),
            todo: None,
            skill: None,
            generation,
            slots: None,
            _mcp: Vec::new(),
        };
        *self
            .on_next_follow
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(bound));
    }

    pub fn switch_to(&self, agent: Agent, provider_name: &str, model: &str, config: Config) {
        let generation = self.generations.fetch_add(1, Ordering::Relaxed) + 1;
        let bound = Bound {
            agent: Arc::new(agent),
            provider_name: provider_name.into(),
            model: model.into(),
            context_window: None,
            levers_off: Vec::new(),
            rules: Default::default(),
            config,
            workspace: PathBuf::new(),
            todo: None,
            skill: None,
            generation,
            slots: None,
            _mcp: Vec::new(),
        };
        *self.current.write().unwrap_or_else(|e| e.into_inner()) = Arc::new(bound);
    }
}

/// Re-observe the routers `cfg` follows, logging each warning once.
///
/// Once per *occurrence*, not per process: a warning whose condition has
/// cleared is forgotten, so the same condition coming back weeks later into
/// a `serve` is logged again rather than never.
async fn observe(
    cfg: &Config,
    pinned: bool,
    line: mecha_core::provider::router::CommandLine<'_>,
    warned: &Mutex<HashSet<String>>,
) -> (
    Vec<mecha_core::provider::router::Seen>,
    Vec<mecha_core::provider::router::Named>,
) {
    let (warnings, seen, named) =
        mecha_core::provider::router::observe_all_for(cfg, !pinned, line).await;
    let mut warned = warned.lock().unwrap_or_else(|e| e.into_inner());
    warned.retain(|w| warnings.contains(w));
    for w in warnings {
        if warned.insert(w.clone()) {
            tracing::warn!("{w}");
        }
    }
    (seen, named)
}

/// Whether a pinned surface still asks its server each turn: `--provider` on
/// an entry that names no model pins the entry, not a model, so its name is
/// the server's; `--model` freezes it (review of #637).
fn pinned_entry_asks(opts: &GlobalOpts, entry_asks: bool) -> bool {
    opts.model.is_none() && opts.provider.is_some() && entry_asks
}

/// What the surface's own `--provider`/`--model` named, for the probe.
fn command_line(opts: &GlobalOpts) -> mecha_core::provider::router::CommandLine<'_> {
    mecha_core::provider::router::CommandLine {
        provider: opts.provider.as_deref(),
        model: opts.model.is_some(),
    }
}

/// Whether a surface bound to `provider`/`model` stays put this turn: the
/// entry it should be on is the one it is on, and — for an entry that asks
/// its server — the name the server gave now is the one it was built with.
/// A moved name is a rebuild, or the next request would load the old pick
/// back (review of #637).
fn stays(provider: &str, model: &str, want: &str, asks: Option<&str>) -> bool {
    provider == want && asks.is_none_or(|n| n == model)
}

/// The model entry `want` asks for when it names none and its server said
/// what it serves in this probe (`router::asks_its_server`); `None` for an
/// entry that names its own, or a server that did not say.
fn asked_name(
    cfg: &Config,
    want: &str,
    named: &[mecha_core::provider::router::Named],
) -> Option<String> {
    let p = cfg.providers.get(want)?;
    if !mecha_core::provider::router::asks_its_server(p) {
        return None;
    }
    let b = mecha_core::provider::router::base(p.base_url.as_deref()?);
    named
        .iter()
        .find(|(at, _)| *at == b)
        .map(|(_, m)| m.clone())
}

/// The provider the default resolves to now, or `None` to stay where the
/// surface is: pinned, or the router the default follows was not seen.
fn resolve(
    cfg: &Config,
    pinned: bool,
    seen: &[mecha_core::provider::router::Seen],
) -> Option<String> {
    let base = cfg
        .providers
        .get(&cfg.default_provider)
        .and_then(|p| p.base_url.as_deref())
        .map(mecha_core::provider::router::base);
    let mine = base.and_then(|b| seen.iter().find(|s| s.base_url == b).cloned());
    resolve_seen(cfg, pinned, mine)
}

/// The pure half of [`resolve`], against what the router showed (`seen`, or
/// `None` when it was not seen). Separate so each way of *not* moving can be
/// tested without a router.
///
/// `pinned` is `--provider`/`--model`. `MECHA_PROVIDER`/`MECHA_MODEL` pin too,
/// by another route: `Config::merge_env_from` clears the entry's
/// `follow_loaded`, so the `follows_here` check below returns the default.
///
/// Moves only on evidence of where to: nothing resident resolves to the
/// default (every process does that after a router restart), a resident
/// model resolves to the one entry that names it, and anything else — a
/// resident model no entry names or several do — stays.
fn resolve_seen(
    cfg: &Config,
    pinned: bool,
    seen: Option<mecha_core::provider::router::Seen>,
) -> Option<String> {
    if pinned {
        return None;
    }
    let name = &cfg.default_provider;
    let default = cfg.providers.get(name)?;
    if !mecha_core::provider::router::follows_here(default) {
        return Some(name.clone());
    }
    let seen = seen?;
    let Some(resident) = seen.resident.as_deref() else {
        return Some(name.clone());
    };
    if default.model.as_deref() == Some(resident) {
        return Some(name.clone());
    }
    // An entry that names the resident model is followed to; failing one, a
    // default that names no model stands, since it asks its server and so
    // names the resident model too — `None` here would keep the surface on
    // the model it last asked for, and its next request would load that
    // back (review of #637).
    mecha_core::provider::router::followed(cfg, name, std::slice::from_ref(&seen))
        .or_else(|| mecha_core::provider::router::asks_its_server(default).then(|| name.clone()))
}

/// One `setup::prepare`, finished by the surface. `provider` names the
/// resolved entry, so `build` takes exactly it rather than resolving the
/// default a second time against a snapshot another turn may have replaced
/// in between; `None` keeps the surface's own options (pinned, or the router
/// unseen at startup).
async fn build(
    opts: &GlobalOpts,
    finish: &Finish,
    generations: &AtomicU64,
    provider: Option<String>,
    model: Option<String>,
    carry: Option<&Bound>,
    seen: &[mecha_core::provider::router::Seen],
) -> Result<Arc<Bound>> {
    let mut opts = opts.clone();
    if provider.is_some() {
        opts.provider = provider;
    }
    // The name this surface's own probe read, never the process global a
    // concurrent observe may have overwritten (`router::observe_seen`).
    // The one exception: when the probe could not name it, `opts.model`
    // stays unset and `from_config` falls back to the global (review of
    // #637).
    if model.is_some() {
        opts.model = model;
    }
    // The old todo handle goes in where `prepare` registers one, before the
    // subagents are built from the registry — so parent, children and page
    // share one list across the switch.
    // The old skill tool goes with it: the new one shares what each open
    // conversation loaded, under the new build's own enabled set.
    let carried = setup::Carried {
        todo: carry.and_then(|b| b.todo.clone()),
        skill: carry.and_then(|b| b.skill.clone()),
    };
    let mut prepared = setup::prepare_carrying(&opts, false, carried).await?;
    finish(&mut prepared);
    let generation = generations.fetch_add(1, Ordering::Relaxed) + 1;
    Ok(Arc::new(Bound::from_prepared(prepared, generation, seen)))
}

fn load_config(opts: &GlobalOpts) -> Result<Config> {
    if opts.global_config_only {
        Config::load_global()
    } else {
        Config::load(&std::env::current_dir().context("cannot determine the working directory")?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mecha_core::config::ProviderConfig;
    use mecha_core::provider::router::Seen;

    const ROUTER: &str = "http://127.0.0.1:8080";

    /// A model-less entry the owner configured here asks for what this probe
    /// read for its server; one that names its model, or the built-in
    /// default, asks for nothing (review of #637).
    #[test]
    fn a_model_less_default_asks_for_what_this_probe_read() {
        let mut cfg = Config {
            default_provider: "local".into(),
            ..Default::default()
        };
        cfg.providers.insert(
            "local".into(),
            ProviderConfig {
                kind: "local".into(),
                base_url: Some(format!("{ROUTER}/v1")),
                ..Default::default()
            },
        );
        let named = vec![(ROUTER.to_string(), "gemma-4-26b-a4b".to_string())];
        assert_eq!(
            asked_name(&cfg, "local", &named).as_deref(),
            Some("gemma-4-26b-a4b")
        );
        assert_eq!(asked_name(&cfg, "local", &[]), None);
        cfg.providers.get_mut("local").unwrap().model = Some("qwen".into());
        assert_eq!(asked_name(&cfg, "local", &named), None);
        // The built-in default asks too: it is what a machine with no config
        // file runs on (review of #637).
        let builtin = Config::default();
        assert_eq!(
            asked_name(&builtin, "local", &named).as_deref(),
            Some("gemma-4-26b-a4b")
        );
    }

    /// Production following the router, the uncensored arm and Gemma as its
    /// siblings on the same port — the installed shape (§14).
    fn cfg(follow: bool) -> Config {
        let mut cfg = Config {
            default_provider: "local".into(),
            ..Default::default()
        };
        for (name, model, follows) in [
            ("local", "qwen3.6-35b-a3b", follow),
            ("local-uncensored", "qwen3.6-35b-a3b-uncensored", false),
            ("gemma26", "gemma-4-26b-a4b", false),
        ] {
            cfg.providers.insert(
                name.into(),
                ProviderConfig {
                    kind: "local".into(),
                    base_url: Some(ROUTER.into()),
                    model: Some(model.into()),
                    follow_loaded: follows,
                    ..Default::default()
                },
            );
        }
        cfg
    }

    fn seen(resident: Option<&str>) -> Option<Seen> {
        Some(Seen {
            base_url: ROUTER.into(),
            resident: resident.map(str::to_string),
            slots: Some(4),
        })
    }

    /// A followed default that names no model stands, whatever is loaded:
    /// it asks its server, so the turn reads the name from its own probe —
    /// a `None` here kept the surface on the model it last asked for, and
    /// its next request loaded that back (review of #637).
    #[test]
    fn a_followed_default_that_asks_stands_and_asks() {
        let mut c = cfg(true);
        c.providers.get_mut("local").unwrap().model = None;
        assert_eq!(
            resolve_seen(&c, false, seen(Some("a-model-nobody-names"))).as_deref(),
            Some("local")
        );
        // An entry naming the resident model still wins.
        assert_eq!(
            resolve_seen(&c, false, seen(Some("gemma-4-26b-a4b"))).as_deref(),
            Some("gemma26")
        );
    }

    #[test]
    fn a_provider_pin_on_an_asking_entry_still_asks() {
        let with = |provider: Option<&str>, model: Option<&str>| GlobalOpts {
            provider: provider.map(str::to_string),
            model: model.map(str::to_string),
            ..GlobalOpts::default()
        };
        assert!(pinned_entry_asks(&with(Some("local"), None), true));
        assert!(
            !pinned_entry_asks(&with(Some("local"), None), false),
            "names its own"
        );
        assert!(
            !pinned_entry_asks(&with(Some("local"), Some("qwen")), true),
            "--model"
        );
        assert!(!pinned_entry_asks(&with(None, Some("qwen")), true));
    }

    /// A surface stays only on the entry it should be on and, for an entry
    /// that asks its server, on the name the server gives now.
    #[test]
    fn a_surface_rebuilds_when_its_entry_or_its_asked_name_moves() {
        assert!(stays("local", "qwen", "local", None), "names its own model");
        assert!(stays("local", "qwen", "local", Some("qwen")));
        assert!(
            !stays("local", "qwen", "local", Some("gemma")),
            "the server moved"
        );
        assert!(
            !stays("local", "qwen", "gemma26", None),
            "followed to another entry"
        );
    }

    /// The case the module exists for: the owner loaded another model from
    /// somewhere else, and this surface's next turn moves onto its entry
    /// instead of naming production and loading it back.
    #[test]
    fn a_switch_made_elsewhere_is_followed() {
        assert_eq!(
            resolve_seen(&cfg(true), false, seen(Some("qwen3.6-35b-a3b-uncensored"))).as_deref(),
            Some("local-uncensored")
        );
        assert_eq!(
            resolve_seen(&cfg(true), false, seen(Some("gemma-4-26b-a4b"))).as_deref(),
            Some("gemma26")
        );
    }

    /// A router that was not seen — restarting, down, unreadable — is no
    /// evidence the pick moved. Resolving to the default here would make the
    /// next request load production over the owner's choice.
    #[test]
    fn an_unseen_router_moves_nothing() {
        assert_eq!(resolve_seen(&cfg(true), false, None), None);
    }

    /// Seen with nothing loaded (after a restart or a crash): the default
    /// stands, as it does for every other process (§14).
    #[test]
    fn a_router_with_nothing_loaded_resolves_to_the_default() {
        assert_eq!(
            resolve_seen(&cfg(true), false, seen(None)).as_deref(),
            Some("local")
        );
    }

    /// A model no entry names — a provider added to the file since, a preset
    /// loaded by hand — is no evidence of where to go. Resolving it to the
    /// default was the review's finding: the next turn named production and
    /// loaded it over the owner's choice.
    #[test]
    fn a_model_no_entry_names_moves_nothing() {
        assert_eq!(
            resolve_seen(&cfg(true), false, seen(Some("something-added-since"))),
            None
        );
    }

    /// Two entries naming the resident model is a guess either way; stay.
    #[test]
    fn a_model_two_entries_name_moves_nothing() {
        let mut c = cfg(true);
        let twin = c.providers["local-uncensored"].clone();
        c.providers.insert("local-uncensored-2".into(), twin);
        assert_eq!(
            resolve_seen(&c, false, seen(Some("qwen3.6-35b-a3b-uncensored"))),
            None
        );
    }

    /// The default's own model resident resolves to the default — the switch
    /// back to production.
    #[test]
    fn the_defaults_own_model_resolves_to_the_default() {
        assert_eq!(
            resolve_seen(&cfg(true), false, seen(Some("qwen3.6-35b-a3b"))).as_deref(),
            Some("local")
        );
    }

    /// `--provider` / `--model` name what the surface runs; it never moves,
    /// whatever is loaded.
    #[test]
    fn a_pinned_surface_does_not_move() {
        assert_eq!(
            resolve_seen(&cfg(true), true, seen(Some("gemma-4-26b-a4b"))),
            None
        );
    }

    /// "Switch now" reaches a covered child — a real process, stopped by the
    /// interrupt — and a child no longer covered is left alone.
    #[tokio::test]
    async fn switch_now_reaches_a_covered_child() {
        let mut child = tokio::process::Command::new("sleep")
            .arg("30")
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let covered = cover_child(child.id().unwrap());
        assert!(interrupt_covered_children() >= 1);
        let status = tokio::time::timeout(std::time::Duration::from_secs(5), child.wait())
            .await
            .expect("the covered child was not stopped")
            .unwrap();
        use std::os::unix::process::ExitStatusExt;
        assert_eq!(status.signal(), Some(libc::SIGINT));
        let pid = covered.0;
        drop(covered);
        assert!(
            !COVERED.lock().unwrap().contains(&pid),
            "a child stays covered after its guard dropped"
        );
    }

    /// A default that does not follow is itself, and needs no router at all —
    /// so a machine without one behaves exactly as before.
    #[test]
    fn a_default_that_does_not_follow_is_itself() {
        assert_eq!(
            resolve_seen(&cfg(false), false, seen(Some("gemma-4-26b-a4b"))).as_deref(),
            Some("local")
        );
        assert_eq!(
            resolve_seen(&cfg(false), false, None).as_deref(),
            Some("local")
        );
    }

    /// A test's fixed binding holds the router in a directory of its own,
    /// never under `MECHA_HOME`: read per turn, that is whichever home
    /// another test has moved it to, which that test deletes when it ends —
    /// a persona call test on macOS CI then failed its hold's write with
    /// "No such file or directory" (#939). Fails while `enter` writes to
    /// `Holds::open_default()`.
    #[tokio::test]
    async fn a_test_binding_never_holds_in_the_mecha_home() {
        let home = crate::testenv::HomeGuard::new("follow-holds");
        let config = Config::default();
        assert!(
            config.providers["local"]
                .base_url
                .as_deref()
                .is_some_and(mecha_core::provider::router::is_loopback),
            "the default entry is a loopback router, or nothing is held"
        );
        let agent = mecha_core::agent::Agent::new(
            mecha_core::provider::build(&config.providers["local"]).unwrap(),
            mecha_core::tool::Registry::new(),
            Arc::new(mecha_core::tool::ModeApprover {
                mode: mecha_core::config::PermissionMode::ReadOnly,
            }),
            mecha_core::tool::ToolCtx::default(),
            config.agent.clone(),
            None,
        )
        .unwrap();
        let follower = Follower::fixed(agent, "local", "test", config);
        let (held, _) = follower.enter("a test turn", |_| {}).await.unwrap();
        assert!(held.is_some(), "a loopback router is held");
        let in_home = std::fs::read_dir(home.dir.join("holds"))
            .map(|d| d.flatten().count())
            .unwrap_or(0);
        assert_eq!(in_home, 0, "a test's hold landed in the mecha home");
        let tried = follower.try_hold("a test turn").unwrap();
        assert!(matches!(tried, Ok(Some(_))), "held without the wait too");
        let in_home = std::fs::read_dir(home.dir.join("holds"))
            .map(|d| d.flatten().count())
            .unwrap_or(0);
        assert_eq!(in_home, 0, "try_hold's hold landed in the mecha home");
    }
}
