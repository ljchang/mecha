//! `mecha serve` — the tailnet web surface.
//!
//! One process serves the built web app and a JSON summary of the stores.
//! It shipped read-only ("Phase 1"), which the header claimed long after it
//! stopped being true — chat, the outbox, the board, the charter and the
//! learning store all write from here now. What did not change is *how*: a
//! write is a `mecha …` child process, on the third rule below.
//!
//! Three rules carry the design (`docs/REMOTE-SURFACE-DESIGN.md`):
//!
//! - **The bind is 127.0.0.1 and there is no flag to widen it.** Reaching
//!   this from a phone is `tailscale serve`'s job; reaching it from the
//!   internet is nobody's.
//! - **Identity is the network, verified.** Every request must carry
//!   `Tailscale-User-Login` equal to `[web] owner_login` — the header
//!   `tailscale serve` injects for the authenticated tailnet user. Absent
//!   header, wrong value, or unset config fail closed: the server refuses to
//!   *start* without an owner, because a door with no owner check must not
//!   open at all.
//! - **The CLI drives both directions.** The summary shells out to `mecha
//!   review queues --json` and `mecha doctor --json`, and a write shells out
//!   the same way (`mecha outbox approve`, `mecha rules retire`) — one
//!   implementation per verb, nothing reachable here that a script cannot
//!   do, and the `depth: null` convention ("could not look" is not
//!   "nothing waiting") arrives for free because the verb already speaks it.

use std::future::IntoFuture;
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::{bail, Context, Result};
use axum::extract::State;
use axum::http::{HeaderValue, Request, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};

use mecha_core::config::Config;

mod archive;
mod background;
mod board;
mod browser_runs;
mod calendar;
mod chat;
mod detach;
mod factory;
mod features;
mod files;
mod frontdoor;
mod gate;
mod github;
mod hud;
pub(crate) mod incognito;
mod invoices;
mod jobs;
mod late;
mod library;
mod listen;
mod loras;
mod mail;
mod mail_rules;
#[cfg(feature = "memory-prototype")]
mod memory_chat;
mod model;
mod notifications;
mod persona_chat;
mod present;
mod preview;
mod proposals;
mod questions;
mod results;
mod work_row;
// The Results pane's count is one row of `mecha review queues`, from the
// pane's own read.
pub(crate) use results::waiting as results_waiting;
mod review;
#[cfg(test)]
pub(crate) use review::JSON_CHILD_EXE;
#[cfg(feature = "memory-prototype")]
mod web_memory;
// The terminal review of a dashboard publish prints the same loader rows the
// web outbox shows, from the same producer (review of #651).
pub(crate) use review::{dashboard_loaders, json_child_exe, json_child_reply, json_child_within};
mod settings;
mod skills;
mod vault;
mod verdicts;

#[derive(clap::Args, Debug)]
pub struct Args {
    #[cfg(feature = "memory-prototype")]
    #[arg(long, requires_all = ["memory_provider", "dynamic_goals"])]
    pub episodic_memory: Option<PathBuf>,
    #[cfg(feature = "memory-prototype")]
    #[arg(long, requires = "episodic_memory")]
    pub memory_provider: Option<String>,
    #[cfg(feature = "memory-prototype")]
    #[arg(long, requires = "episodic_memory")]
    pub memory_model: Option<String>,
    #[cfg(feature = "memory-prototype")]
    #[arg(long = "memory-tool", requires = "episodic_memory")]
    pub memory_tools: Vec<String>,
    /// Remember ordinary web chats in the store this manifest names: each
    /// typed turn, with whatever tools the chat has.
    #[cfg(feature = "memory-prototype")]
    #[arg(
        long,
        value_name = "MANIFEST",
        requires = "dynamic_goals",
        conflicts_with = "episodic_memory"
    )]
    pub chat_memory: Option<PathBuf>,
    /// Override `[web] port` for this run.
    #[arg(long)]
    pub port: Option<u16>,
    /// Override `[web] assets` (the built web app, `web/dist`) for this run.
    #[arg(long)]
    pub assets: Option<PathBuf>,
    /// Override `[voice] voice_port` for this run: the loopback port for the
    /// mounted voice facade — the OpenAI endpoint the Pipecat worker calls,
    /// sharing this process's agent and prompt cache (the unification's
    /// whole argument). 0 disables it.
    #[arg(long)]
    pub voice_port: Option<u16>,

    /// Voice runs act without per-call approval — the owner-present
    /// posture the standalone voice-serve had via --yes. Without it a
    /// mounted facade inherits the config's Ask, which a non-interactive
    /// run answers with Blocked: every voice tool call refused. Outbox
    /// routing is unaffected either way — sends still stage for review.
    #[arg(long)]
    pub voice_yes: bool,

    /// Override `[web] owner_login` for this run. Same trust as the config
    /// field — a flag on the owner's own process — and what lets a branch
    /// build serve while the live config stays parseable by older binaries
    /// that predate the `[web]` section.
    #[arg(long)]
    pub owner_login: Option<String>,
    /// Override `[voice] offer_target` for this run: where the voice runner
    /// accepts WebRTC offers, which `/api/offer` proxies to, and the worker's
    /// address for Listen and voice previews. Empty means serve reaches no
    /// voice worker: no call relay, no Listen, no voice previews.
    #[arg(long)]
    pub offer_target: Option<String>,
}

/// What `serve` wires from `[voice]` and the two flags that override it for
/// a run. One function, so the resolution is measured where it happens
/// (review of #503, pass 4: a test building `WebState` directly graded the
/// handler, not this read).
#[derive(Debug)]
struct VoiceWiring {
    /// `None`: serve does not reach the voice worker — empty, from the flag
    /// or the table.
    offer_target: Option<Arc<String>>,
    voice_port: u16,
    stt_url: Arc<String>,
}

impl VoiceWiring {
    fn of(args: &Args, config: &mecha_core::config::Config) -> Result<Self> {
        // The flag meets the key's rule: a call's audio goes there, so it is
        // on this machine however it was set (review of #503, pass 3).
        if let Some(flag) = &args.offer_target {
            mecha_core::config::VoiceConfig {
                offer_target: Some(flag.clone()),
                ..Default::default()
            }
            .validate()
            .context("--offer-target")?;
        }
        // A flag overrides `[voice]` for this run; empty means serve does not
        // reach the worker, either way.
        let offer_target = match &args.offer_target {
            Some(flag) => Some(flag.trim()).filter(|t| !t.is_empty()),
            None => config.voice.offer_target(),
        }
        .map(|t| Arc::new(t.to_string()));
        Ok(VoiceWiring {
            offer_target,
            voice_port: args.voice_port.unwrap_or(config.voice.voice_port()),
            stt_url: Arc::new(config.voice.stt_url().to_string()),
        })
    }
}

#[derive(Clone)]
struct WebState {
    owner_login: Arc<String>,
    /// `None` when the agent failed to build: the dashboard still serves and
    /// the chat routes answer 503 naming the reason — fail to a lesser mode,
    /// never silently.
    chat: Option<Arc<chat::ChatState>>,
    review: Arc<review::ReviewState>,
    /// The voice runner's offer endpoint, or None when disabled.
    offer_target: Option<Arc<String>>,
    /// Host directory of TTS cloning references (`[voice] voices_dir`), or
    /// None when cloning is not configured on this box.
    voices_dir: Option<Arc<PathBuf>>,
    /// `[voice] stt_url`: the speech-to-text server dictation posts to.
    stt_url: Arc<String>,
    /// The image library's directory and the unlocks granted to it.
    library: Arc<library::LibraryState>,
    /// The features whose switch was on when this process loaded its
    /// config — what its chat's tools were built from, and what
    /// `/api/features` compares the file against to mark a row pending.
    features_at_start: Arc<Vec<mecha_core::feature::Feature>>,
    /// Where a feature route's refusal comes from: the global file, read per
    /// request (`gate`).
    gate: Arc<gate::Gate>,
    /// The board as two polls of one page last read it (`board::polled_board`).
    board: Arc<board::Polled>,
}

#[cfg(test)]
pub(crate) use chat::test_agent;

/// Start this binary on `args` as a process that outlives this one, and wait
/// a short while for `announced`: whether it came true, or an error carrying
/// the child's own reason when the child refused. For a command that starts
/// a long run and returns (`mecha browses accept --background`); this
/// server's own starts go through `mail::spawn_announced`.
///
/// The launcher is decided here, because the caller is a process of its own:
/// one a service started must still leave its child a scope to live in
/// (`detach`).
pub(crate) async fn start_detached(args: &[String], announced: impl Fn() -> bool) -> Result<bool> {
    let _ = tokio::task::spawn_blocking(detach::init).await;
    let (program, argv) = detach::launcher().command(&crate::exe::self_exe(), args);
    let mut cmd = tokio::process::Command::new(program);
    // Its own group, so closing the terminal that asked does not end it.
    cmd.args(argv).process_group(0);
    if let Some(dir) = child_cwd() {
        cmd.current_dir(dir);
    }
    match mail::spawn_watched(cmd, mail::START_WINDOW, |_| announced()).await? {
        mail::Start::Started => Ok(true),
        mail::Start::StillStarting => Ok(false),
        mail::Start::Refused(why) => anyhow::bail!("{why}"),
    }
}

pub async fn execute(args: Args, dynamic_goals: bool) -> Result<()> {
    // Global config only, like a trigger run: this surface is the owner's
    // door, and a project file must have no say in it (config.rs strips
    // `[web]` from project layers as a second fence).
    let config = Config::load_global()?;
    #[cfg(feature = "memory-prototype")]
    let memory_profile = memory_chat::MemoryHostProfile::from_args(&args, dynamic_goals)?;
    // Latched before anything else can happen to this process's ancestry:
    // a `serve` a run's shell started stays not-a-person for its life, even
    // if it is reparented later (`chat::started_by_a_run`).
    if chat::started_by_a_run() {
        eprintln!(
            "note: this serve was started beneath a run's shell (or one the registry \
             cannot vouch for); its web chats are unattended and cannot close a task"
        );
    }

    // The web app is a feature with a switch (FEATURES-DESIGN.md F3), and
    // the two ways it can be unanswered want different words: an install
    // from before `[features]` is one command from working, while a `false`
    // is the owner's choice and is not argued with.
    {
        use mecha_core::feature::{switch, Feature, Switch};
        match switch(&config, Feature::Web) {
            Some(Switch::On) => {}
            Some(Switch::Off) => bail!(
                "the web app is turned off in [features] (`web = false`); \
                 `mecha features enable web` turns it back on"
            ),
            _ => bail!(
                "the web app is not switched on in [features] — this install's config \
                 predates the switch, which every optional feature now has. \
                 `mecha features enable web` keeps it (`mecha setup` offers the rest)"
            ),
        }
    }

    let Some(owner) = args
        .owner_login
        .clone()
        .or_else(|| config.web.owner_login.clone())
    else {
        bail!(
            "[web] owner_login is not set, and mecha serve will not open a door with no \
             owner check.\nSet it in ~/.mecha/config.toml to the Tailscale login that may \
             drive this box, e.g.\n\n  [web]\n  owner_login = \"you@example.com\"\n\n\
             (`tailscale status --json | jq -r .Self.UserID` and the admin console list \
             logins; `tailscale serve` injects the matching Tailscale-User-Login header.)"
        );
    };

    let port = args.port.unwrap_or(config.web.port);
    // Before anything moves out of `args`, and before anything starts: a
    // flag off this machine refuses the start.
    let wiring = VoiceWiring::of(&args, &config)?;
    let assets = args.assets.or(config.web.assets.clone());

    let chat = match chat::ChatState::build_remembering(
        dynamic_goals,
        #[cfg(feature = "memory-prototype")]
        args.chat_memory.clone(),
    )
    .await
    {
        Ok(c) => {
            #[cfg(feature = "memory-prototype")]
            let c = {
                let mut c = c;
                c.memory_profile = memory_profile;
                c
            };
            let c = Arc::new(c);
            c.spawn_incognito_reaper();
            c.spawn_browse_answers();
            Some(c)
        }
        Err(e) => {
            tracing::warn!("chat is unavailable: {e:#}");
            eprintln!("warning: chat is unavailable — the dashboard still serves.\n  {e:#}");
            None
        }
    };
    let review = Arc::new(review::review_state(&config)?);
    let voice_port = wiring.voice_port;
    let state = WebState {
        board: Default::default(),
        owner_login: Arc::new(owner),
        chat,
        review,
        offer_target: wiring.offer_target,
        voices_dir: config.voice.voices_dir.clone().map(Arc::new),
        stt_url: wiring.stt_url,
        library: Arc::new(library::LibraryState::new(
            mecha_core::imagelib::Library::default_dir()?,
        )),
        features_at_start: features::switched_at_start(&config),
        gate: Arc::new(gate::Gate::Live),
    };
    if let Some(chat) = &state.chat {
        chat.spawn_follow_up_waker(state.clone());
    } else {
        // Waits need no chat: the task's own process continues it, and a
        // deadline the card has announced must still be asked about.
        board::spawn_wait_checks(state.clone());
    }
    // 127.0.0.1 by construction — the address is not configurable.
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .with_context(|| format!("binding {addr}"))?;
    let mut signals = crate::interrupt::ShutdownSignals::new()?;
    // Mount the voice facade on the same agent: one provider connection,
    // one cached prefix, two dialects. It rides this process's lifetime;
    // its graceful drain runs alongside the chat drain when the host stops.
    // The facade is a second listener, mounted once: unlike a route it cannot
    // refuse per request, so it is not mounted at all when calls are off at
    // start (the voice call's other half, `/api/offer`, refuses per request).
    let calls = crate::commands::features::require(mecha_core::feature::Feature::Calls);
    if let (Err(e), port) = (&calls, voice_port) {
        // Only where it would otherwise have been mounted (review of #452).
        if port != 0 && state.chat.is_some() {
            eprintln!("note: the voice facade is not mounted — {e:#}");
        }
    }
    let voice = match (&state.chat, voice_port) {
        (Some(chat), port) if port != 0 && calls.is_ok() => {
            let (follower, outbox_root) = chat.voice_parts();
            match crate::voice::Facade::new(
                follower,
                outbox_root,
                None,
                crate::voice::Mount {
                    inject_voice_block: true,
                    approve_all: args.voice_yes,
                    // D3: a call that names one of this process's chat
                    // sessions speaks into it, so talking and typing are one
                    // conversation rather than two transcripts.
                    host: Some(Arc::new(chat::VoiceHost(
                        Arc::clone(chat),
                        Arc::clone(&state.library),
                    ))),
                },
            ) {
                Ok(f) => {
                    let facade = Arc::new(f);
                    // Bind before announcing: a claim about a port must be
                    // the port's answer, not the plan's.
                    match facade.bind(port).await {
                        Ok(listener) => {
                            let stop = tokio_util::sync::CancellationToken::new();
                            let task = {
                                let facade = Arc::clone(&facade);
                                let stop = stop.clone();
                                tokio::spawn(async move { facade.serve(listener, stop).await })
                            };
                            println!("voice facade on http://127.0.0.1:{port} (shared agent)");
                            Some((facade, stop, task))
                        }
                        Err(e) => {
                            tracing::warn!("voice facade unavailable: {e:#}");
                            eprintln!("warning: voice facade could not bind — {e:#}");
                            None
                        }
                    }
                }
                Err(e) => {
                    tracing::warn!("voice facade unavailable: {e:#}");
                    None
                }
            }
        }
        _ => None,
    };

    // The outbox's dashboard previews: a second listener, a separate origin
    // (`preview.rs`). Both settings or neither — a port with no origin could
    // not be framed, and an origin with no port would frame nothing.
    let preview_origin = match (
        config.web.preview_port,
        config.web.preview_origin.as_deref(),
    ) {
        (Some(_), Some(origin)) if !preview::valid_origin(origin) => {
            eprintln!(
                "warning: [web] preview_origin {origin:?} is not https://host[:port] \
                 so there are no outbox previews"
            );
            preview::set_problem(format!(
                "[web] preview_origin {origin:?} is not https://host[:port]"
            ));
            None
        }
        (Some(port), Some(origin)) => {
            let at = std::net::SocketAddr::from(([127, 0, 0, 1], port));
            match tokio::net::TcpListener::bind(at).await {
                Ok(preview_listener) => {
                    match preview::router(
                        Arc::clone(&state.owner_login),
                        state.review.outbox_root.clone(),
                        origin,
                    ) {
                        Ok(preview_app) => {
                            preview::set_origin(origin);
                            tokio::spawn(async move {
                                let why = match axum::serve(preview_listener, preview_app).await {
                                    Ok(()) => "the preview listener stopped".to_string(),
                                    Err(e) => format!("the preview listener stopped: {e:#}"),
                                };
                                tracing::warn!("{why}");
                                preview::stopped(why);
                            });
                            tracing::info!(%at, origin, "outbox previews up");
                            Some(origin.to_string())
                        }
                        Err(e) => {
                            eprintln!("warning: outbox previews unavailable — {e:#}");
                            preview::set_problem(format!("{e:#}"));
                            None
                        }
                    }
                }
                Err(e) => {
                    eprintln!("warning: the preview port could not be bound ({at}) — {e:#}");
                    preview::set_problem(format!(
                        "the preview port {port} could not be bound: {e}"
                    ));
                    None
                }
            }
        }
        (None, None) => None,
        _ => {
            preview::set_problem(
                "[web] preview_port and preview_origin go together, and only one is set".into(),
            );
            eprintln!(
                "warning: [web] preview_port and preview_origin go together; \
                 with only one set there are no outbox previews"
            );
            None
        }
    };
    // Before the first request can start a run: where a detached run is
    // launched so that a restart of this service does not end it.
    // (Off the runtime's workers: the probe waits on a child, for seconds
    // if the user bus is slow, and the side listeners are already serving.)
    let _ = tokio::task::spawn_blocking(detach::init).await;
    let app = router_with_preview(state.clone(), assets.as_deref(), preview_origin.as_deref());

    match &assets {
        Some(dir) => tracing::info!(%addr, assets = %dir.display(), "mecha serve up"),
        None => tracing::info!(%addr, "mecha serve up (API only — no [web] assets configured)"),
    }
    println!(
        "mecha serve on http://{addr} (owner: {}) — front it with `tailscale serve {port}`",
        state.owner_login
    );

    let stop = tokio_util::sync::CancellationToken::new();
    notifications::end_streams_on(stop.clone());
    let server = axum::serve(listener, app)
        .with_graceful_shutdown(stop.clone().cancelled_owned())
        .into_future();
    tokio::pin!(server);
    let served = tokio::select! {
        result = &mut server => Some(result),
        _ = signals.recv() => None,
    };
    tracing::info!("mecha serve: stopping admission and recording active turns");
    let drained = signals
        .drain_or_force(async {
            if let Some(chat) = &state.chat {
                chat.stop().await;
            }
            if let Some((_, voice_stop, _)) = &voice {
                voice_stop.cancel();
            }
            stop.cancel();
            let drain_chat = async {
                if let Some(chat) = &state.chat {
                    chat.drain().await;
                }
            };
            let drain_voice = async {
                if let Some((facade, _, task)) = voice {
                    facade.shutdown().await;
                    let _ = task.await;
                }
            };
            tokio::join!(drain_chat, drain_voice);
            if let Some(chat) = &state.chat {
                chat.close_mcp().await;
            }
        })
        .await;
    if !drained {
        return Ok(());
    }
    // Model work and recording have finished. An incomplete HTTP request or
    // a client that stopped reading must not keep the daemon alive forever.
    match served {
        Some(result) => result.context("serving")?,
        None => match tokio::time::timeout(std::time::Duration::from_secs(5), &mut server).await {
            Ok(result) => result.context("serving")?,
            Err(_) => tracing::warn!("closing HTTP connections after shutdown drain"),
        },
    }
    Ok(())
}

/// Where every CLI child this server spawns runs. The serve unit's working
/// directory is the owner's home, which any child that builds a tool
/// surface *refuses* as a workspace — the jail must not be rooted over
/// `~/.mecha` — so children get the web producer directory instead: inside
/// the mecha home is fine (it is the workspace default), containing it is
/// what is refused. This was first fixed for mail alone, and the same
/// refusal promptly surfaced on the tasks board (`mecha tasks` reaches the
/// graph over MCP, which builds a workspace too): the fix belongs at the
/// spawn helpers, not at whichever route happened to fail first.
pub(crate) fn child_cwd() -> Option<std::path::PathBuf> {
    let dir = mecha_core::work::producer_dir("web").ok()?;
    std::fs::create_dir_all(&dir).ok()?;
    Some(dir)
}

/// The web capture starts a short-lived, best-effort reader, and the clock
/// the sweep that includes one. Keep the clock out of a possibly project-configured directory.
pub(super) fn read_capture(target: &str) {
    start_tasks("read", target.into());
}

pub(super) fn start_manager_task(task: &str, token: &str) -> anyhow::Result<()> {
    mail::spawn_detached_child(&[
        "tasks".into(),
        "work".into(),
        task.into(),
        "--unattended".into(),
        "--manager".into(),
        token.into(),
    ])?;
    Ok(())
}

/// The clock's half: idle tasks to Someday, then the reader and one possible start.
pub(super) fn sweep_tasks() {
    start_tasks("sweep", None);
}

fn start_tasks(verb: &str, target: Option<&str>) {
    let argv: Vec<String> = ["tasks", verb]
        .into_iter()
        .chain(target)
        .map(Into::into)
        .collect();
    if let Err(error) = mail::spawn_detached_child(&argv) {
        tracing::warn!(%error, "Could not start the task reader.");
    }
}

/// The app with no preview origin — what the tests drive.
#[cfg(test)]
fn router(state: WebState, assets: Option<&std::path::Path>) -> Router {
    router_with_preview(state, assets, None)
}

/// The whole surface, auth included, as a value — which is what lets the
/// guard be tested by driving the router directly instead of binding a port.
/// The app's `frame-src` names the outbox's preview origin, when there is one.
fn router_with_preview(
    state: WebState,
    assets: Option<&std::path::Path>,
    preview_origin: Option<&str>,
) -> Router {
    // The app's policy, with `frame-src` naming exactly the preview origin
    // when there is one (`preview.rs`) — and nothing broader.
    let csp = HeaderValue::from_str(&format!(
        "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; \
         img-src 'self' data:; font-src 'self' data:; connect-src 'self'; \
         media-src 'self' blob:; frame-ancestors 'none'{}",
        preview::frame_src(preview_origin)
    ))
    .unwrap_or_else(|_| HeaderValue::from_static("default-src 'self'; frame-ancestors 'none'"));
    let (api, owners) = api().finish();
    let app = match assets {
        Some(dir) => api.fallback_service(tower_http::services::ServeDir::new(dir)),
        None => api,
    };

    // Inside `owner_guard` — the last `.layer` is the outermost — so a probe
    // without the owner's header is refused before any feature is named.
    app.layer(middleware::from_fn_with_state(
        (Arc::clone(&state.gate), owners),
        gate::guard,
    ))
    .layer(middleware::from_fn_with_state(state.clone(), owner_guard))
    .layer(middleware::from_fn_with_state(csp, security_headers))
    .layer(middleware::from_fn(cache_headers))
    .with_state(state)
}

/// Every API route, each with its owner (`gate`): the one place a route is
/// added, so none can be added without saying whose it is.
fn api() -> gate::Owned {
    use gate::Owner;
    use mecha_core::feature::Feature;
    gate::Owned::new()
        .at("/api/ping", Owner::Core, get(ping))
        .at("/api/summary", Owner::Core, get(summary))
        .at("/api/today", Owner::Core, get(today))
        .at(
            "/api/workflows/{id}/{action}",
            Owner::Core,
            axum::routing::post(workflow_action),
        )
        .at(
            "/api/outbox/{id}/reconcile",
            Owner::Core,
            axum::routing::post(review::reconcile),
        )
        .at("/api/sessions", Owner::Core, get(chat::sessions))
        .at("/api/history", Owner::Core, get(chat::history))
        .at(
            "/api/sessions/{id}",
            Owner::Core,
            axum::routing::delete(archive::delete),
        )
        .at(
            "/api/sessions/{id}/archive",
            Owner::Core,
            axum::routing::post(archive::archive),
        )
        .at(
            "/api/sessions/{id}/unarchive",
            Owner::Core,
            axum::routing::post(archive::unarchive),
        )
        .at(
            "/api/resume",
            Owner::Core,
            axum::routing::post(chat::resume),
        )
        .at(
            "/api/incognito",
            Owner::Of(Feature::Incognito),
            axum::routing::post(chat::open_incognito),
        )
        .at(
            "/api/incognito/{key}/end",
            Owner::Of(Feature::Incognito),
            axum::routing::post(chat::end_incognito),
        )
        .at(
            "/api/incognito/{key}/alive",
            Owner::Of(Feature::Incognito),
            axum::routing::post(chat::incognito_alive),
        )
        .at(
            "/api/chat/{key}",
            Owner::ChatKey,
            get(chat::transcript).post(chat::open),
        )
        .at("/api/chat/{key}/todo", Owner::ChatKey, get(chat::todo))
        .at(
            "/api/chat/{key}/send",
            Owner::ChatKey,
            axum::routing::post(chat::send),
        )
        .at(
            "/api/chat/{key}/cancel",
            Owner::ChatKey,
            axum::routing::post(chat::cancel),
        )
        .at(
            "/api/chat/{key}/jobs/order",
            Owner::ChatKey,
            axum::routing::post(chat::reorder_jobs),
        )
        // Persona chats: a door of their own, never the routes above
        // (`persona_chat`, `PERSONA-DESIGN.md` §3.2).
        .at(
            "/api/personas",
            Owner::Of(Feature::Personas),
            get(persona_chat::list).post(persona_chat::create),
        )
        // Authoring: the owner's door, verbatim writes (`persona_chat`).
        .at(
            "/api/personas/authoring",
            Owner::Of(Feature::Personas),
            get(persona_chat::authoring),
        )
        .at(
            "/api/personas/relationships",
            Owner::Of(Feature::Personas),
            axum::routing::post(persona_chat::add_relationship),
        )
        .at(
            "/api/personas/groups",
            Owner::Of(Feature::Personas),
            axum::routing::post(persona_chat::add_group),
        )
        .at(
            "/api/personas/{name}/files",
            Owner::Of(Feature::Personas),
            get(persona_chat::files).post(persona_chat::save),
        )
        // The persona's files (§10): read, added to, taken out of reach.
        .at(
            "/api/personas/{name}/sources",
            Owner::Of(Feature::Personas),
            get(persona_chat::sources)
                .post(persona_chat::add_source)
                .layer(
                    // A paper is larger than a JSON body: 100 MB, the
                    // default `[documents] max_file_mb` (review of #459: this
                    // said 50 and was 50). A file past a lower configured cap
                    // is kept and listed as not readable, with why.
                    axum::extract::DefaultBodyLimit::max(104_857_600),
                ),
        )
        .at(
            "/api/personas/{name}/sources/remove",
            Owner::Of(Feature::Personas),
            axum::routing::post(persona_chat::remove_source),
        )
        .at(
            "/api/personas/{name}/sources/file",
            Owner::Of(Feature::Personas),
            get(persona_chat::source_file),
        )
        .at(
            "/api/personas/{name}/sources/text",
            Owner::Of(Feature::Personas),
            get(persona_chat::source_text),
        )
        .at(
            "/api/personas/{name}/lock",
            Owner::Of(Feature::Personas),
            axum::routing::post(persona_chat::lock),
        )
        .at(
            "/api/personas/{name}/review",
            Owner::Of(Feature::Personas),
            get(persona_chat::review),
        )
        .at(
            "/api/personas/{name}/approve",
            Owner::Of(Feature::Personas),
            axum::routing::post(persona_chat::approve),
        )
        .at(
            "/api/personas/{name}/reject",
            Owner::Of(Feature::Personas),
            axum::routing::post(persona_chat::reject),
        )
        .at(
            "/api/personas/{name}/frame",
            Owner::Of(Feature::Personas),
            axum::routing::post(persona_chat::frame),
        )
        .at(
            "/api/personas/{name}/image-touching",
            Owner::Of(Feature::Personas),
            axum::routing::post(persona_chat::image_touching),
        )
        .at(
            "/api/personas/{name}/image-settings",
            Owner::Of(Feature::Personas),
            axum::routing::post(persona_chat::image_settings),
        )
        .at(
            "/api/settings/images",
            Owner::Of(Feature::Image),
            get(persona_chat::chat_image_settings).post(persona_chat::chat_image_settings_save),
        )
        // The LoRA registry, one set per family under its own feature (a
        // route belongs to exactly one), every one behind the library unlock.
        .at(
            "/api/loras/image",
            Owner::Of(Feature::Image),
            get(loras::image_list).post(loras::image_add),
        )
        .at(
            "/api/loras/image/{name}",
            Owner::Of(Feature::Image),
            axum::routing::put(loras::image_edit).delete(loras::image_remove),
        )
        // Each picture layer's LoRA list, beside its settings but never in
        // their body: the settings read takes no unlock (§6).
        .at(
            "/api/loras/image/layer/chat",
            Owner::Of(Feature::Image),
            get(loras::image_chat_layer).put(loras::image_chat_layer_save),
        )
        .at(
            "/api/loras/image/layer/persona/{name}",
            Owner::Of(Feature::Image),
            get(loras::image_persona_layer).put(loras::image_persona_layer_save),
        )
        .at(
            "/api/loras/video",
            Owner::Of(Feature::Video),
            get(loras::video_list).post(loras::video_add),
        )
        .at(
            "/api/loras/video/{name}",
            Owner::Of(Feature::Video),
            axum::routing::put(loras::video_edit).delete(loras::video_remove),
        )
        .at(
            "/api/personas/{name}/memory",
            Owner::Of(Feature::Personas),
            get(persona_chat::memory).post(persona_chat::memory_act),
        )
        .at(
            "/api/personas/{name}/week",
            Owner::Of(Feature::World),
            get(persona_chat::week),
        )
        .at(
            "/api/personas/{name}/routine/cell",
            Owner::Of(Feature::World),
            axum::routing::post(persona_chat::set_cell),
        )
        .at(
            "/api/personas/{name}/routine/draft",
            Owner::Of(Feature::World),
            axum::routing::post(persona_chat::draft_routine)
                .put(persona_chat::edit_draft)
                .delete(persona_chat::discard_draft),
        )
        .at(
            "/api/personas/{name}/routine/draft/approve",
            Owner::Of(Feature::World),
            axum::routing::post(persona_chat::approve_draft),
        )
        .at(
            "/api/personas/{name}/life/draft",
            Owner::Of(Feature::World),
            axum::routing::post(persona_chat::draft_life)
                .put(persona_chat::edit_life_draft)
                .delete(persona_chat::discard_life_draft),
        )
        .at(
            "/api/personas/{name}/life/draft/approve",
            Owner::Of(Feature::World),
            axum::routing::post(persona_chat::approve_life_draft),
        )
        .at(
            "/api/personas/{name}/people",
            Owner::Of(Feature::World),
            get(persona_chat::people).post(persona_chat::add_person),
        )
        .at(
            "/api/personas/{name}/people/proposal",
            Owner::Of(Feature::World),
            axum::routing::post(persona_chat::propose_people)
                .delete(persona_chat::dismiss_proposal),
        )
        .at(
            "/api/personas/{name}/people/proposal/accept",
            Owner::Of(Feature::World),
            axum::routing::post(persona_chat::accept_proposal),
        )
        .at(
            "/api/personas/{name}/people/{id}",
            Owner::Of(Feature::World),
            axum::routing::put(persona_chat::edit_person).delete(persona_chat::remove_person),
        )
        .at(
            "/api/personas/{name}/people/{id}/events",
            Owner::Of(Feature::World),
            axum::routing::post(persona_chat::record_event),
        )
        .at(
            "/api/personas/{name}/people/{id}/events/{event}",
            Owner::Of(Feature::World),
            axum::routing::delete(persona_chat::retract_event),
        )
        .at(
            "/api/personas/{name}/chats",
            Owner::Of(Feature::Personas),
            get(persona_chat::history).post(persona_chat::open),
        )
        .at(
            "/api/personas/{name}/resume",
            Owner::Of(Feature::Personas),
            axum::routing::post(persona_chat::resume),
        )
        .at(
            "/api/persona-chat/{key}",
            Owner::Of(Feature::Personas),
            get(persona_chat::transcript),
        )
        .at(
            "/api/persona-chat/{key}/events",
            Owner::Of(Feature::Personas),
            get(persona_chat::events),
        )
        .at(
            "/api/persona-chat/{key}/send",
            Owner::Of(Feature::Personas),
            axum::routing::post(persona_chat::send),
        )
        .at(
            "/api/persona-chat/{key}/cancel",
            Owner::Of(Feature::Personas),
            axum::routing::post(persona_chat::cancel),
        )
        .at(
            "/api/persona-chat/{key}/jobs/order",
            Owner::Of(Feature::Personas),
            axum::routing::post(persona_chat::reorder_jobs),
        )
        .at(
            "/api/persona-chat/{key}/call-regenerate",
            Owner::Of(Feature::Personas),
            axum::routing::post(persona_chat::call_regenerate),
        )
        .at(
            "/api/persona-chat/{key}/call",
            Owner::Of(Feature::Personas),
            axum::routing::post(persona_chat::call_ended),
        )
        .at(
            "/api/persona-chat/{key}/file",
            Owner::Of(Feature::Personas),
            get(persona_chat::download),
        )
        .at(
            "/api/persona-chat/{key}/cited",
            Owner::Of(Feature::Personas),
            get(persona_chat::cited),
        )
        .at(
            "/api/persona-chat/{key}/save",
            Owner::Of(Feature::Personas),
            axum::routing::post(persona_chat::save_reply),
        )
        .at(
            "/api/persona-chat/{key}/upload",
            Owner::Of(Feature::Personas),
            axum::routing::post(persona_chat::upload)
                // An edit's mask is a PNG at the picture's own size — well
                // under a photo, bounded as the assistant's upload is.
                .layer(axum::extract::DefaultBodyLimit::max(26_214_400)),
        )
        .at("/api/chat/{key}/events", Owner::ChatKey, get(chat::events))
        .at(
            "/api/chat/{key}/answer",
            Owner::ChatKey,
            axum::routing::post(chat::answer),
        )
        .at(
            "/api/chat/{key}/mode",
            Owner::ChatKey,
            axum::routing::post(chat::set_mode),
        )
        .at(
            "/api/settings/chats",
            Owner::Core,
            get(chat::start_mode_settings).post(chat::set_start_mode_settings),
        )
        .at(
            "/api/chat/{key}/auto",
            Owner::Of(Feature::Followups),
            axum::routing::post(chat::set_auto),
        )
        .at(
            "/api/chat/{key}/grants",
            Owner::ChatKey,
            axum::routing::post(chat::set_grants),
        )
        .at(
            "/api/chat/{key}/upload",
            Owner::ChatKey,
            axum::routing::post(files::upload)
                // A phone photo is 3-10 MB; axum's 2 MB default refuses the
                // route's whole purpose. Bounded still: the jail is disk.
                .layer(axum::extract::DefaultBodyLimit::max(26_214_400)),
        )
        .at("/api/chat/{key}/file", Owner::ChatKey, get(files::download))
        // The picture cards' verdicts (IMAGE-LEARNING-DESIGN.md step 1). The
        // feature's own, on both chats: an incognito key reaches the handler
        // and is refused there by type (`chat::verdict_target`).
        .at(
            "/api/chat/{key}/picture/act",
            Owner::Of(Feature::ImageLearning),
            axum::routing::post(verdicts::act),
        )
        .at(
            "/api/chat/{key}/picture/taps",
            Owner::Of(Feature::ImageLearning),
            axum::routing::post(verdicts::taps),
        )
        .at(
            "/api/persona-chat/{key}/picture/act",
            Owner::Of(Feature::ImageLearning),
            axum::routing::post(verdicts::persona_act),
        )
        .at(
            "/api/persona-chat/{key}/picture/taps",
            Owner::Of(Feature::ImageLearning),
            axum::routing::post(verdicts::persona_taps),
        )
        // The chip (§14 step 5). The owner's only: every route here is behind
        // `owner_guard`, and no tool reaches these.
        // What is on, for the nav, Home and Settings → Features to show and
        // hide by (FEATURES-DESIGN.md §9 step 2): an inventory of the
        // install, so behind the owner guard like everything here.
        .at("/api/features", Owner::Core, get(features::list))
        // Installed dashboards, read-only (LIVE-DASHBOARD-DESIGN.md §5.1).
        // Core until the registry has a `hud` entry (§8.2): with nothing
        // installed they answer an empty list.
        .at("/api/hud", Owner::Core, get(hud::list))
        .at("/api/hud/{id}", Owner::Core, get(hud::board))
        .at("/api/hud/{id}/data/{name}", Owner::Core, get(hud::data))
        // Boards a conversation proposed (`hud_propose`, §5.3, R18): read,
        // and the owner's accept or reject — the one HUD write over the web.
        .at("/api/hud-proposals/{id}", Owner::Core, get(hud::proposal))
        .at(
            "/api/hud-proposals/{id}/data/{name}",
            Owner::Core,
            get(hud::proposal_data),
        )
        .at(
            "/api/hud-proposals/{id}/accept",
            Owner::Core,
            axum::routing::post(hud::accept),
        )
        .at(
            "/api/hud-proposals/{id}/reject",
            Owner::Core,
            axum::routing::post(hud::reject),
        )
        .at("/api/model", Owner::Core, get(model::state))
        .at(
            "/api/model/use",
            Owner::Core,
            axum::routing::post(model::switch),
        )
        .at(
            "/api/model/cancel",
            Owner::Core,
            axum::routing::post(model::cancel),
        )
        .at(
            "/api/model/add",
            Owner::Core,
            axum::routing::post(model::add),
        )
        .at("/api/outbox", Owner::Core, get(review::list))
        .at("/api/outbox/{id}", Owner::Core, get(review::detail))
        .at("/api/outbox/{id}/file", Owner::Core, get(review::file))
        // The mail program answers this one, so it is the mail feature's:
        // with mail off the gate says so, and not "install mecha-mail".
        .at(
            "/api/outbox/{id}/recipients",
            Owner::Of(Feature::Mail),
            get(review::recipients).post(review::save_recipients),
        )
        .at(
            "/api/outbox/{id}/approve",
            Owner::Core,
            axum::routing::post(review::approve),
        )
        .at(
            "/api/outbox/{id}/reject",
            Owner::Core,
            axum::routing::post(review::reject),
        )
        .at(
            "/api/outbox/{id}/edit",
            Owner::Core,
            axum::routing::post(review::edit),
        )
        .at(
            "/api/outbox/{id}/attach",
            Owner::Core,
            // Past axum's 2 MB default: the request carries the files.
            axum::routing::post(review::attach)
                .layer(axum::extract::DefaultBodyLimit::max(mail::MAX_COMPOSE_BODY)),
        )
        .at("/api/queue", Owner::Of(Feature::Graph), get(review::queue))
        .at(
            "/api/queue/classes",
            Owner::Of(Feature::Graph),
            get(review::classes),
        )
        .at(
            "/api/queue/groups",
            Owner::Of(Feature::Graph),
            get(review::groups),
        )
        .at(
            "/api/queue/items",
            Owner::Of(Feature::Graph),
            get(review::items),
        )
        .at(
            "/api/queue/sample",
            Owner::Of(Feature::Graph),
            axum::routing::post(review::sample),
        )
        .at("/api/entity", Owner::Of(Feature::Graph), get(board::entity))
        .at(
            "/api/queue/shadow",
            Owner::Of(Feature::Graph),
            get(review::shadow),
        )
        .at(
            "/api/queue/shadow/verdict",
            Owner::Of(Feature::Graph),
            axum::routing::post(review::shadow_verdict),
        )
        .at(
            "/api/queue/verdict",
            Owner::Of(Feature::Graph),
            axum::routing::post(review::verdict),
        )
        .at(
            "/api/queue/bind",
            Owner::Of(Feature::Graph),
            axum::routing::post(review::bind),
        )
        // The proposal stores: rule proposals, the
        // graph's entity proposals. One generic surface over
        // `commands::review::review_source`, so a store added to that table
        // reaches the phone without another handler.
        .at("/api/proposals", Owner::Core, get(proposals::stores))
        .at(
            "/api/proposals/{store}",
            Owner::ProposalStore,
            get(proposals::list),
        )
        .at(
            "/api/proposals/{store}/{id}",
            Owner::ProposalStore,
            get(proposals::detail),
        )
        .at(
            "/api/proposals/{store}/{id}/accept",
            Owner::ProposalStore,
            axum::routing::post(proposals::accept),
        )
        .at(
            "/api/proposals/{store}/{id}/reject",
            Owner::ProposalStore,
            axum::routing::post(proposals::reject),
        )
        .at(
            "/api/mail/rules",
            Owner::Of(Feature::MailRules),
            get(mail_rules::list),
        )
        .at(
            "/api/mail/rules/ledger",
            Owner::Of(Feature::MailRules),
            get(mail_rules::ledger),
        )
        .at(
            "/api/mail/rules/{name}",
            Owner::Of(Feature::MailRules),
            get(mail_rules::show),
        )
        .at(
            "/api/mail/rules/add",
            Owner::Of(Feature::MailRules),
            // The draft's stated budget (the child's stdin cap), at the door.
            axum::routing::post(mail_rules::add).layer(axum::extract::DefaultBodyLimit::max(
                mail_rules::MAX_DRAFT_BODY,
            )),
        )
        .at(
            "/api/mail/rules/{name}/edit",
            Owner::Of(Feature::MailRules),
            // The draft's stated budget (the child's stdin cap), at the door.
            axum::routing::post(mail_rules::edit).layer(axum::extract::DefaultBodyLimit::max(
                mail_rules::MAX_DRAFT_BODY,
            )),
        )
        .at(
            "/api/mail/rules/{name}/mode",
            Owner::Of(Feature::MailRules),
            axum::routing::post(mail_rules::mode),
        )
        .at(
            "/api/mail/rules/{name}/pause",
            Owner::Of(Feature::MailRules),
            axum::routing::post(mail_rules::pause),
        )
        .at(
            "/api/mail/rules/pause-all",
            Owner::Of(Feature::MailRules),
            axum::routing::post(mail_rules::pause_all),
        )
        .at(
            "/api/mail/rules/undo",
            Owner::Of(Feature::MailRules),
            axum::routing::post(mail_rules::undo),
        )
        .at(
            "/api/mail/rules/wrong-match",
            Owner::Of(Feature::MailRules),
            axum::routing::post(mail_rules::wrong_match),
        )
        .at(
            "/api/mail/rules/{name}/test",
            Owner::Of(Feature::MailRules),
            axum::routing::post(mail_rules::test),
        )
        .at("/api/mail", Owner::Of(Feature::Mail), get(mail::list))
        .at(
            "/api/mail/inbox",
            Owner::Of(Feature::Mail),
            get(mail::inbox),
        )
        .at(
            "/api/mail/calendars",
            Owner::Of(Feature::Mail),
            get(mail::calendars),
        )
        .at(
            "/api/calendar/events",
            Owner::Of(Feature::Mail),
            get(calendar::events),
        )
        .at(
            "/api/calendar/jobs",
            Owner::Of(Feature::Mail),
            get(calendar::job_fires),
        )
        .at(
            "/api/calendar/choice",
            Owner::Of(Feature::Mail),
            axum::routing::post(calendar::set_choice),
        )
        .at(
            "/api/calendar/event",
            Owner::Of(Feature::Mail),
            axum::routing::post(calendar::write_event),
        )
        .at(
            "/api/mail/compose",
            Owner::Of(Feature::Mail),
            // Past axum's 2 MB default: the form may carry files.
            axum::routing::post(mail::compose)
                .layer(axum::extract::DefaultBodyLimit::max(mail::MAX_COMPOSE_BODY)),
        )
        .at(
            "/api/mail/work",
            Owner::Of(Feature::Mail),
            axum::routing::post(work_row::handle),
        )
        .at(
            "/api/mail/write",
            Owner::Of(Feature::Mail),
            axum::routing::post(mail::write),
        )
        // The address book is the graph's: off with it, and the compose
        // window just offers no suggestions.
        .at(
            "/api/mail/contacts",
            Owner::Of(Feature::Graph),
            get(mail::contacts),
        )
        .at("/api/mail/read", Owner::Of(Feature::Mail), get(mail::read))
        .at(
            "/api/mail/files",
            Owner::Of(Feature::Mail),
            get(mail::files),
        )
        .at("/api/mail/file", Owner::Of(Feature::Mail), get(mail::file))
        .at(
            "/api/mail/act",
            Owner::Of(Feature::Mail),
            axum::routing::post(mail::act),
        )
        .at(
            "/api/invoices/statement",
            Owner::Of(Feature::Invoices),
            get(invoices::marked),
        )
        .at(
            "/api/invoices/statement/read",
            Owner::Of(Feature::Invoices),
            axum::routing::post(invoices::read),
        )
        .at(
            "/api/invoices/statement/mark",
            Owner::Of(Feature::Invoices),
            axum::routing::post(invoices::mark),
        )
        .at(
            "/api/invoices/statement/unmark",
            Owner::Of(Feature::Invoices),
            axum::routing::post(invoices::unmark),
        )
        .at("/api/tasks", Owner::Of(Feature::Tasks), get(board::tasks))
        .at(
            "/api/tasks/projects",
            Owner::Of(Feature::Tasks),
            get(board::projects),
        )
        .at(
            "/api/tasks/projects/create",
            Owner::Of(Feature::Tasks),
            axum::routing::post(board::project_create),
        )
        .at(
            "/api/tasks/projects/adopt",
            Owner::Of(Feature::Tasks),
            axum::routing::post(board::project_adopt),
        )
        .at(
            "/api/tasks/projects/rename",
            Owner::Of(Feature::Tasks),
            axum::routing::post(board::project_rename),
        )
        .at(
            "/api/tasks/projects/pin",
            Owner::Of(Feature::Tasks),
            axum::routing::post(board::project_pin),
        )
        .at(
            "/api/tasks/projects/unpin",
            Owner::Of(Feature::Tasks),
            axum::routing::post(board::project_unpin),
        )
        .at(
            "/api/tasks/projects/layout",
            Owner::Of(Feature::Tasks),
            axum::routing::post(board::project_layout),
        )
        .at(
            "/api/tasks/projects/archive",
            Owner::Of(Feature::Tasks),
            axum::routing::post(board::project_archive),
        )
        .at(
            "/api/tasks/projects/restore",
            Owner::Of(Feature::Tasks),
            axum::routing::post(board::project_restore),
        )
        .at(
            "/api/tasks/rename",
            Owner::Of(Feature::Tasks),
            axum::routing::post(board::task_rename),
        )
        .at(
            "/api/tasks/project",
            Owner::Of(Feature::Tasks),
            axum::routing::post(board::task_project),
        )
        .at(
            "/api/tasks/bring-back",
            Owner::Of(Feature::Tasks),
            axum::routing::post(board::task_bring_back),
        )
        .at(
            "/api/tasks/set",
            Owner::Of(Feature::Tasks),
            axum::routing::post(board::task_set),
        )
        .at(
            "/api/tasks/auto",
            Owner::Of(Feature::Tasks),
            axum::routing::get(board::task_auto).post(board::set_task_auto),
        )
        .at(
            "/api/tasks/lane",
            Owner::Of(Feature::Tasks),
            axum::routing::post(board::task_lane),
        )
        .at(
            "/api/tasks/shape",
            Owner::Of(Feature::Tasks),
            axum::routing::post(board::task_shape),
        )
        .at(
            "/api/tasks/order",
            Owner::Of(Feature::Tasks),
            axum::routing::post(board::task_order),
        )
        .at(
            "/api/tasks/work",
            Owner::Of(Feature::Tasks),
            axum::routing::post(board::task_work),
        )
        .at(
            "/api/tasks/stop",
            Owner::Of(Feature::Tasks),
            axum::routing::post(board::task_stop),
        )
        .at(
            "/api/tasks/steer",
            Owner::Of(Feature::Tasks),
            axum::routing::post(board::task_steer),
        )
        .at(
            "/api/tasks/chat",
            Owner::Of(Feature::Tasks),
            axum::routing::post(board::task_chat),
        )
        .at(
            "/api/tasks/handover",
            Owner::Of(Feature::Tasks),
            axum::routing::post(board::task_handover),
        )
        .at(
            "/api/tasks/plan",
            Owner::Of(Feature::Tasks),
            axum::routing::post(board::task_plan),
        )
        .at(
            "/api/tasks/source",
            Owner::Of(Feature::Tasks),
            axum::routing::post(board::task_source),
        )
        .at(
            "/api/tasks/add",
            Owner::Of(Feature::Tasks),
            axum::routing::post(board::task_add),
        )
        .at(
            "/api/tasks/parse",
            Owner::Of(Feature::Tasks),
            axum::routing::post(board::task_parse),
        )
        .at("/api/asks", Owner::Core, get(questions::asks))
        .at("/api/questions", Owner::Core, get(questions::list))
        // Tasks → Background: core, because triggers, follow-ups and the
        // machine's jobs are — the view opens with the board off.
        .at("/api/background", Owner::Core, get(background::list))
        // Core, like the runs they belong to: a browse from before the
        // switch went off is still on record.
        .at("/api/browser-runs", Owner::Core, get(browser_runs::list))
        .at(
            "/api/browser-runs/{id}",
            Owner::Core,
            get(browser_runs::show),
        )
        .at(
            "/api/browser-runs/{id}/live",
            Owner::Core,
            get(browser_runs::live).post(browser_runs::act),
        )
        .at(
            "/api/browser-runs/{id}/steps/{n}/picture",
            Owner::Core,
            get(browser_runs::picture),
        )
        .at(
            "/api/autopilot/pause",
            Owner::Core,
            axum::routing::post(jobs::pause),
        )
        // The bell: core, and held by the app's shell, so it is there on
        // every page whatever features are on.
        .at("/api/notifications", Owner::Core, get(notifications::list))
        .at(
            "/api/notifications/read",
            Owner::Core,
            axum::routing::post(notifications::mark_read),
        )
        .at(
            "/api/notifications/events",
            Owner::Core,
            get(notifications::events),
        )
        // Review → Results: core, as Background is — they are
        // the same runs.
        .at("/api/results", Owner::Core, get(results::list))
        .at(
            "/api/results/read",
            Owner::Core,
            axum::routing::post(results::mark_read),
        )
        // Autopilot → Schedules: the scheduled jobs, set up from the web — a thin
        // layer over the trigger store, core as Background is.
        .at("/api/jobs", Owner::Core, get(jobs::list))
        .at("/api/jobs/preview", Owner::Core, get(jobs::preview))
        .at(
            "/api/jobs/check",
            Owner::Core,
            axum::routing::post(jobs::try_check),
        )
        .at(
            "/api/jobs/save",
            Owner::Core,
            axum::routing::post(jobs::save),
        )
        .at(
            "/api/jobs/enabled",
            Owner::Core,
            axum::routing::post(jobs::set_enabled),
        )
        .at(
            "/api/jobs/run",
            Owner::Core,
            axum::routing::post(jobs::run_now),
        )
        .at(
            "/api/jobs/stop",
            Owner::Core,
            axum::routing::post(jobs::stop),
        )
        .at(
            "/api/jobs/delete",
            Owner::Core,
            axum::routing::post(jobs::delete),
        )
        .at(
            "/api/questions/answer",
            Owner::Core,
            axum::routing::post(questions::answer),
        )
        .at(
            "/api/questions/dismiss",
            Owner::Core,
            axum::routing::post(questions::dismiss),
        )
        .at(
            "/api/questions/abandon",
            Owner::Core,
            axum::routing::post(questions::abandon),
        )
        .at(
            "/api/settings/charter",
            Owner::Core,
            get(settings::charter).post(settings::charter_save),
        )
        // Settings → Vault: where the vault's own page is, never what is in it.
        .at("/api/settings/vault", Owner::Core, get(vault::show))
        // Settings → Skills: the owner's store and the drafts beside it.
        // Routes only — no tool reaches an install, an edit or a discard
        // (`skills.rs`), so each of these is the owner's act or nobody's.
        .at("/api/settings/skills", Owner::Core, get(skills::list))
        .at("/api/settings/skills/show", Owner::Core, get(skills::show))
        .at(
            "/api/settings/skills/save",
            Owner::Core,
            axum::routing::post(skills::save),
        )
        .at(
            "/api/settings/skills/create",
            Owner::Core,
            axum::routing::post(skills::create),
        )
        .at(
            "/api/settings/skills/drafts/save",
            Owner::Core,
            axum::routing::post(skills::draft_save),
        )
        .at(
            "/api/settings/skills/drafts/show",
            Owner::Core,
            get(skills::draft_show),
        )
        .at(
            "/api/settings/skills/drafts/install",
            Owner::Core,
            axum::routing::post(skills::draft_install),
        )
        .at(
            "/api/settings/skills/drafts/discard",
            Owner::Core,
            axum::routing::post(skills::draft_discard),
        )
        // Settings → GitHub, the picker (GITHUB-DASHBOARD-DESIGN.md step 6):
        // the owner's two files under ~/.mecha/github/, written on the
        // owner's click alone, each save against the digest its page read.
        .at(
            "/api/github/picker",
            Owner::Of(Feature::Github),
            get(github::read),
        )
        .at(
            "/api/github/picker/selection",
            Owner::Of(Feature::Github),
            axum::routing::post(github::save_selection),
        )
        .at(
            "/api/github/picker/packages",
            Owner::Of(Feature::Github),
            axum::routing::post(github::save_packages),
        )
        .at("/api/settings/rules", Owner::Core, get(settings::rules))
        .at(
            "/api/settings/rules/retire",
            Owner::Core,
            axum::routing::post(settings::rule_retire),
        )
        .at(
            "/api/settings/rules/restore",
            Owner::Core,
            axum::routing::post(settings::rule_restore),
        )
        .at(
            "/api/settings/reflections",
            Owner::Core,
            get(settings::reflections),
        )
        .at(
            "/api/settings/learning-report",
            Owner::Core,
            get(settings::learning_report),
        )
        .at(
            "/api/settings/reflections/show",
            Owner::Core,
            get(settings::reflection_show),
        )
        .at(
            "/api/settings/reflections/edit",
            Owner::Core,
            axum::routing::post(settings::reflection_edit),
        )
        .at(
            "/api/settings/reflections/drop",
            Owner::Core,
            axum::routing::post(settings::reflection_drop),
        )
        .at(
            "/api/settings/reflections/restore",
            Owner::Core,
            axum::routing::post(settings::reflection_restore),
        )
        .at(
            "/api/settings/voice/clone",
            Owner::Of(Feature::Cloning),
            axum::routing::post(settings::voice_clone)
                // A cloning reference is a multi-megabyte WAV by design —
                // ~50s of 48 kHz mono s16 is ~5 MB — and axum's 2 MB
                // default would cut the recording the page itself asks for
                // at ~22s, with a bare 413 instead of any of the handler's
                // own refusals. Same reasoning as upload and dictate above;
                // the handler's MAX_CLONE_BYTES is the real ceiling.
                .layer(axum::extract::DefaultBodyLimit::max(
                    settings::MAX_CLONE_BYTES + 4096,
                )),
        )
        .at(
            "/api/settings/voice/clone/delete",
            Owner::Of(Feature::Cloning),
            axum::routing::post(settings::voice_clone_delete),
        )
        .at(
            "/api/settings/voice",
            Owner::Of(Feature::Voice),
            get(settings::voice),
        )
        .at(
            "/api/library/voices",
            Owner::Of(Feature::Voice),
            get(settings::library_voices),
        )
        .at(
            "/api/library/voices/sample",
            Owner::Of(Feature::Voice),
            get(settings::library_voice_sample),
        )
        .at(
            "/api/library/voices/lock",
            Owner::Of(Feature::Voice),
            axum::routing::post(settings::library_voice_lock),
        )
        .at(
            "/api/speak",
            Owner::Of(Feature::Calls),
            axum::routing::post(settings::speak),
        )
        .at(
            "/api/library",
            Owner::Of(Feature::Library),
            get(library::list),
        )
        .at(
            "/api/library/portrait/{blob}",
            Owner::Core,
            get(library::portrait),
        )
        .at(
            "/api/library/unlock",
            Owner::Core,
            axum::routing::post(library::unlock),
        )
        .at(
            "/api/library/relock",
            Owner::Core,
            axum::routing::post(library::relock),
        )
        .at(
            "/api/settings/lock",
            Owner::Core,
            get(library::lock_settings).post(library::set_lock_settings),
        )
        .at(
            "/api/library/source",
            Owner::Of(Feature::Library),
            get(library::source),
        )
        .at(
            "/api/library/save",
            Owner::Of(Feature::Library),
            axum::routing::post(library::save), // A portrait's bytes never cross this body — the handler
                                                // reads them from the chat's jail — so the default is ample.
        )
        .at(
            "/api/library/add",
            Owner::Of(Feature::Library),
            axum::routing::post(library::add)
                // A portrait rides this body, base64: the store's cap, not
                // axum's 2 MB default, is the ceiling that should answer.
                .layer(axum::extract::DefaultBodyLimit::max(
                    library::MAX_WRITE_BODY,
                )),
        )
        .at(
            "/api/library/edit",
            Owner::Of(Feature::Library),
            axum::routing::post(library::edit).layer(axum::extract::DefaultBodyLimit::max(
                library::MAX_WRITE_BODY,
            )),
        )
        .at(
            "/api/library/reference",
            Owner::Of(Feature::Library),
            axum::routing::post(library::add_reference).layer(
                axum::extract::DefaultBodyLimit::max(library::MAX_WRITE_BODY),
            ),
        )
        .at(
            "/api/library/reference/remove",
            Owner::Of(Feature::Library),
            axum::routing::post(library::remove_reference),
        )
        .at(
            "/api/library/pending/{id}/{blob_or_action}",
            Owner::Of(Feature::Library),
            get(library::pending_picture).post(library::act_pending),
        )
        .at(
            "/api/library/{kind}/{name}/{action}",
            Owner::Of(Feature::Library),
            axum::routing::post(library::act),
        )
        .at(
            "/api/notes",
            Owner::Of(Feature::Graph),
            get(board::notes).post(board::note),
        )
        .at(
            "/api/notes/edit",
            Owner::Of(Feature::Graph),
            axum::routing::post(board::note_edit),
        )
        .at(
            "/api/frontdoor",
            Owner::Of(Feature::Frontdoor),
            get(frontdoor::list),
        )
        .at(
            "/api/frontdoor/read",
            Owner::Of(Feature::Frontdoor),
            get(frontdoor::read),
        )
        .at(
            "/api/frontdoor/act",
            Owner::Of(Feature::Frontdoor),
            axum::routing::post(frontdoor::act),
        )
        // The Factory view: the instruments the front door's requests arrive
        // through. Same feature — a factory is what the front door is the
        // door of — so one switch hides both, and no second registry entry
        // can disagree with the first about whether the factory is here.
        .at(
            "/api/factory",
            Owner::Of(Feature::Frontdoor),
            get(factory::list),
        )
        .at(
            "/api/factory/instrument",
            Owner::Of(Feature::Frontdoor),
            get(factory::instrument),
        )
        .at(
            "/api/factory/preview",
            Owner::Of(Feature::Frontdoor),
            axum::routing::post(factory::preview_hours).layer(
                axum::extract::DefaultBodyLimit::max(factory::MAX_HOURS_BODY),
            ),
        )
        .at(
            "/api/factory/hours",
            Owner::Of(Feature::Frontdoor),
            axum::routing::post(factory::save_hours).layer(axum::extract::DefaultBodyLimit::max(
                factory::MAX_HOURS_BODY,
            )),
        )
        // Forms: a draft beside what is served, a preview, and Publish.
        .at(
            "/api/factory/starters",
            Owner::Of(Feature::Frontdoor),
            get(factory::starters),
        )
        .at(
            "/api/factory/form",
            Owner::Of(Feature::Frontdoor),
            get(factory::form),
        )
        .at(
            "/api/factory/form/save",
            Owner::Of(Feature::Frontdoor),
            axum::routing::post(factory::form_save)
                .layer(axum::extract::DefaultBodyLimit::max(factory::MAX_FORM_BODY)),
        )
        .at(
            "/api/factory/form/render",
            Owner::Of(Feature::Frontdoor),
            axum::routing::post(factory::form_render),
        )
        .at(
            "/api/factory/form/new",
            Owner::Of(Feature::Frontdoor),
            axum::routing::post(factory::form_new),
        )
        .at(
            "/api/factory/form/publish",
            Owner::Of(Feature::Frontdoor),
            axum::routing::post(factory::form_publish),
        )
        .at(
            "/api/factory/form/discard",
            Owner::Of(Feature::Frontdoor),
            axum::routing::post(factory::form_discard),
        )
        .at("/api/find", Owner::Of(Feature::Graph), get(board::find))
        .at(
            "/api/related",
            Owner::Of(Feature::Graph),
            get(board::related),
        )
        .at(
            "/api/timeline",
            Owner::Of(Feature::Graph),
            get(board::timeline),
        )
        .at(
            "/api/entity/alias",
            Owner::Of(Feature::Graph),
            axum::routing::post(board::entity_alias),
        )
        .at(
            "/api/entity/unalias",
            Owner::Of(Feature::Graph),
            axum::routing::post(board::entity_unalias),
        )
        .at(
            "/api/entity/merge",
            Owner::Of(Feature::Graph),
            axum::routing::post(board::entity_merge),
        )
        .at(
            "/api/entity/create",
            Owner::Of(Feature::Graph),
            axum::routing::post(board::entity_create),
        )
        .at(
            "/api/facts",
            Owner::Of(Feature::Graph),
            axum::routing::post(board::fact),
        )
        .at(
            "/api/facts/retract",
            Owner::Of(Feature::Graph),
            axum::routing::post(board::fact_retract),
        )
        .at(
            "/api/dictate",
            Owner::Of(Feature::Dictate),
            axum::routing::post(dictate)
                // A minute of 16 kHz mono 16-bit is ~2 MB; axum's default
                // refuses at 2 MB exactly, which is the wrong place to cut
                // off a long thought.
                .layer(axum::extract::DefaultBodyLimit::max(8_388_608)),
        )
        .at(
            "/api/offer",
            Owner::Of(Feature::Calls),
            axum::routing::post(offer_proxy),
        )
}

/// The header `tailscale serve` injects for the authenticated tailnet user.
const TAILSCALE_LOGIN: &str = "tailscale-user-login";

/// Every request — static files included — must carry the owner's login.
///
/// There is deliberately no loopback exemption: everything that reaches this
/// process arrives over loopback (`tailscale serve` proxies to it), so the
/// header is the only thing distinguishing the owner's phone from anything
/// else that found the port. Fail closed on absence, not just mismatch.
#[derive(Clone, Copy)]
pub(super) struct VerifiedMutation(());

async fn owner_guard(
    State(state): State<WebState>,
    request: Request<axum::body::Body>,
    next: Next,
) -> Response {
    let presented = request
        .headers()
        .get(TAILSCALE_LOGIN)
        .and_then(|v| v.to_str().ok());
    if presented != Some(state.owner_login.as_str()) {
        return (StatusCode::FORBIDDEN, "not the owner\n").into_response();
    }
    // Authentication is ambient through the tailnet proxy. A form on an
    // unrelated site can carry it too. Require a non-simple header on every
    // mutation, including bodyless approval and raw-byte upload routes.
    // There is deliberately no CORS middleware granting that preflight.
    if !matches!(
        *request.method(),
        axum::http::Method::GET | axum::http::Method::HEAD | axum::http::Method::OPTIONS
    ) && !request_verified(request.headers())
    {
        return unverified();
    }
    let mut request = request;
    if !matches!(
        *request.method(),
        axum::http::Method::GET | axum::http::Method::HEAD | axum::http::Method::OPTIONS
    ) {
        request.extensions_mut().insert(VerifiedMutation(()));
    }
    #[cfg(feature = "memory-prototype")]
    let request = match memory_chat::guard(&state, request).await {
        Ok(request) => request,
        Err(response) => return response,
    };
    let request = match guard_native_memory_mutation(&state, request).await {
        Ok(request) => request,
        Err(response) => return response,
    };
    next.run(request).await
}

/// Marker refusal is feature-independent and uses the same directory as the
/// archive handlers even when no chat provider could be built at startup.
#[allow(clippy::result_large_err)]
async fn guard_native_memory_mutation(
    state: &WebState,
    request: axum::extract::Request,
) -> Result<axum::extract::Request, Response> {
    use axum::extract::{FromRequestParts, MatchedPath, RawPathParams};
    let template = request
        .extensions()
        .get::<MatchedPath>()
        .map(|p| p.as_str())
        .unwrap_or_default();
    if !matches!(
        template,
        "/api/sessions/{id}" | "/api/sessions/{id}/archive" | "/api/sessions/{id}/unarchive"
    ) {
        return Ok(request);
    }
    let (mut parts, body) = request.into_parts();
    let captures = RawPathParams::from_request_parts(&mut parts, &())
        .await
        .ok();
    let id = captures
        .as_ref()
        .and_then(|params| params.iter().find(|(key, _)| *key == "id"))
        .map(|(_, value)| value);
    let directory = state
        .chat
        .as_ref()
        .map(|chat| Ok(chat.sessions_dir().to_path_buf()))
        .unwrap_or_else(mecha_core::session::Session::default_dir);
    let ordinary = match (directory, id) {
        (Ok(dir), Some(id)) => matches!(chat::ordinary_mutation_source(&dir, id), Ok(true)),
        _ => false,
    };
    if !ordinary {
        return Err((
            StatusCode::CONFLICT,
            "Memory or unknown native conversations cannot be changed here",
        )
            .into_response());
    }
    Ok(axum::extract::Request::from_parts(parts, body))
}

/// Whether a request carries the page's own intent: the non-simple header a
/// cross-site form cannot send without a preflight this server never grants,
/// and no `sec-fetch-site` saying it came from elsewhere. `owner_guard` asks
/// it of every mutation; a `GET` with a side effect asks it itself, since the
/// guard lets reads through (`persona_chat::week`, which stores the days it
/// draws).
pub(super) fn request_verified(headers: &axum::http::HeaderMap) -> bool {
    headers.get("x-mecha-request").and_then(|v| v.to_str().ok()) == Some("1")
        && !headers
            .get("sec-fetch-site")
            .is_some_and(|v| v != "same-origin")
}

/// What a request that fails [`request_verified`] is answered.
pub(super) fn unverified() -> Response {
    (
        StatusCode::FORBIDDEN,
        "request verification failed — reload the page and retry\n",
    )
        .into_response()
}

/// The page renders third-party text next to buttons that will one day
/// release drafts, so the CSP is load-bearing, not hygiene: XSS here is an
/// approval clicked by script. `'unsafe-inline'` for styles only — Svelte
/// writes style attributes; scripts stay `'self'` with no exceptions, and
/// nothing may load from another origin (the page must work with no
/// internet at all — the tailnet is not the internet).
async fn security_headers(
    State(csp): State<HeaderValue>,
    request: Request<axum::body::Body>,
    next: Next,
) -> Response {
    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    headers.insert("content-security-policy", csp);
    headers.insert(
        "x-content-type-options",
        HeaderValue::from_static("nosniff"),
    );
    headers.insert("referrer-policy", HeaderValue::from_static("no-referrer"));
    headers.insert("x-frame-options", HeaderValue::from_static("DENY"));
    response
}

/// A path segment that starts an incognito key: `/` + `incognito::KEY_PREFIX`
/// (a test holds them together).
const INCOGNITO_KEY_SEGMENT: &str = "/incognito-";

/// `Cache-Control` for the built app — and the two halves take opposite
/// rules, because they are opposite kinds of file.
///
/// **The entry document is a pointer, and a cached pointer is a whole old
/// build.** `index.html` names content-hashed bundles that the next deploy's
/// `rsync --delete` removes, so a browser reusing it does not show a broken
/// page: it shows the *previous* app, rendering perfectly, missing whatever
/// shipped since. Reported 2026-08-29 as the settings page's learning
/// section being "gone" on the owner's phone, minutes after that section
/// deployed — nothing had regressed, and nothing looked wrong, which is the
/// silently-degrading shape rather than a failure anyone could act on.
///
/// It was reachable because the response carried **no `Cache-Control` at
/// all**, only `Last-Modified`, and a cache with no explicit freshness is
/// permitted to invent one (RFC 9111 §4.2.2 — conventionally a fraction of
/// the age since that date). `no-cache` is not "do not store": it is
/// "revalidate before reuse", and `ServeDir` already answers `304` to a
/// conditional request, so the cost is one round trip and no bytes.
///
/// **The hashed assets take the opposite rule for the same reason.** Their
/// names change whenever their bytes do, so they cannot go stale, and
/// leaving them unlabelled was costing a full re-download of the bundle on
/// every page load — ~200 kB of JS and ~88 kB of CSS, on a phone, over a
/// tailnet. `private` rather than `public` because every response here is
/// behind the owner guard; the browser caches either way, and a shared cache
/// has no business holding this box's bytes.
///
/// `/api/` is deliberately untouched. Those responses carry no
/// `Last-Modified` for a heuristic to work from, their freshness is the
/// store's business rather than this layer's, and a blanket header here
/// would be this middleware quietly deciding policy for every handler.
async fn cache_headers(request: Request<axum::body::Body>, next: Next) -> Response {
    // Taken before the request is consumed. Matching on "not an asset"
    // rather than on `/` alone is what catches the other unhashed entry
    // paths that do reach the server — `/index.html` itself, and
    // `/favicon.svg` out of `web/public/`. (A hash route like `/#graph`
    // arrives as plain `/`; the fragment is never sent, so it needs no help
    // from the broader match.)
    let is_asset = request.uri().path().starts_with("/assets/");
    let is_api = request.uri().path().starts_with("/api/");
    // An incognito chat's every response — its transcript, its events, the
    // pictures in it — is kept out of the browser's cache (R6, design §4.4).
    // `/api/` is otherwise left to its handlers, deliberately (below); this
    // is the one exception, keyed on the prefix every incognito key and door
    // carries.
    let is_incognito = {
        let path = request.uri().path();
        // `/api/sessions` too: the list carries an open incognito chat's
        // key, its flag and its live taint (found on review of #321).
        path.starts_with("/api/incognito")
            || path == "/api/sessions"
            || path.contains(INCOGNITO_KEY_SEGMENT)
            // A persona chat's too: a locked persona's words must not sit in
            // the browser's cache after the library relocks (§8.3).
            || path.starts_with("/api/persona")
    };
    let mut response = next.run(request).await;
    if is_api {
        if is_incognito {
            response.headers_mut().insert(
                axum::http::header::CACHE_CONTROL,
                HeaderValue::from_static("no-store"),
            );
        }
        return response;
    }
    // **Only a response that is actually the file gets a freshness policy.**
    // This layer is the outermost one, so it sees `owner_guard`'s 403 and
    // `ServeDir`'s 404 as well — and an explicit `max-age` makes any status
    // storable (RFC 9111 §3), with `immutable` telling the browser not to
    // revalidate even on a manual reload. Labelling a 404 that way pins a
    // permanently broken app for a year, past every later deploy.
    //
    // The window is opened by the other half of this very fix: once the
    // document always revalidates, a load landing mid-`rsync` gets the *new*
    // document, asks for a bundle that has not been written yet, and would
    // cache that 404 immutably — the same "looks like it is working" failure
    // this middleware exists to remove, made unrecoverable instead of
    // self-healing on the next deploy.
    if !(response.status().is_success() || response.status() == StatusCode::NOT_MODIFIED) {
        return response;
    }
    // Set on whatever came back, `304 Not Modified` included: a revalidation
    // that answered without the header would leave the next cache lookup
    // right back where it started. (`is_success()` alone would drop it —
    // 304 is not in the 2xx range.)
    response.headers_mut().insert(
        axum::http::header::CACHE_CONTROL,
        HeaderValue::from_static(match is_asset {
            true => "private, max-age=31536000, immutable",
            false => "no-cache",
        }),
    );
    response
}

async fn ping() -> &'static str {
    "ok\n"
}

/// A `reqwest::Error` with its causes, innermost last. `{e:#}` is anyhow's
/// idiom and reqwest ignores the flag: the top line says "error sending
/// request" and the one fact worth logging — `Connection refused` — is two
/// sources down.
fn error_chain(e: &dyn std::error::Error) -> String {
    let mut out = e.to_string();
    let mut cur = e.source();
    while let Some(next) = cur {
        out.push_str(": ");
        out.push_str(&next.to_string());
        cur = next.source();
    }
    out
}

/// POST /api/dictate — a WAV clip in, its words out, via the local Parakeet
/// STT (the transducer that CANNOT obey speech — see the voice research).
/// The page encodes 16 kHz mono WAV itself, so no transcoder runs here; the
/// audio never leaves the box, which is the whole argument against the
/// browser speech APIs that ship the clip to a third party.
async fn dictate(State(state): State<WebState>, body: axum::body::Bytes) -> Response {
    if body.is_empty() {
        return (StatusCode::BAD_REQUEST, "empty audio\n").into_response();
    }
    // Multipart by hand: one part, one server (`[voice] stt_url`), and the workspace's
    // reqwest deliberately carries few features. The boundary needs no
    // randomness — nothing in a WAV clip can contain it.
    let boundary = "mecha-dictate-7f3a9c51e2b8";
    let mut form: Vec<u8> = Vec::with_capacity(body.len() + 256);
    form.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; \
             filename=\"clip.wav\"\r\nContent-Type: audio/wav\r\n\r\n"
        )
        .as_bytes(),
    );
    form.extend_from_slice(&body);
    form.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    let sent = reqwest::Client::new()
        .post(format!(
            "{}/audio/transcriptions",
            state.stt_url.trim_end_matches('/')
        ))
        .header(
            "content-type",
            format!("multipart/form-data; boundary={boundary}"),
        )
        .body(form)
        .timeout(std::time::Duration::from_secs(60))
        .send()
        .await;
    match sent {
        Ok(resp) if resp.status().is_success() => match resp.bytes().await {
            Ok(bytes) => (
                StatusCode::OK,
                [("content-type", "application/json")],
                bytes.to_vec(),
            )
                .into_response(),
            Err(e) => (StatusCode::BAD_GATEWAY, format!("reading answer: {e}\n")).into_response(),
        },
        Ok(resp) => {
            // The refusal's own words travel: a 400 "empty audio" is the
            // page's fault and says so, where "stt answered 400" says only
            // that something happened somewhere behind the page.
            let status = resp.status();
            // One bounded, printable line: the STT is a loopback service of
            // our own, but its body is trusted by convention only, and this
            // reaches the journal — the same rule the worker applies to the
            // page's `link` strings.
            let detail: String = resp
                .text()
                .await
                .unwrap_or_default()
                .chars()
                .filter(|c| c.is_ascii_graphic() || *c == ' ')
                .take(200)
                .collect();
            tracing::warn!("dictate: stt answered {status}: {}", detail.trim());
            (
                StatusCode::BAD_GATEWAY,
                format!("stt answered {status}: {}\n", detail.trim()),
            )
                .into_response()
        }
        Err(e) => {
            let why = error_chain(&e);
            tracing::warn!("dictate: stt unreachable: {why}");
            (
                StatusCode::BAD_GATEWAY,
                format!("stt unreachable — is mecha-parakeet up? {why}\n"),
            )
                .into_response()
        }
    }
}

/// POST /api/offer — the page's WebRTC offer, forwarded to the loopback
/// voice runner. Same-origin for the browser (no CORS in the path at all)
/// and behind the owner guard like everything else; the runner's own
/// origin allowlist still covers its direct door. Body passed through
/// verbatim both ways — this is a pipe, not a participant.
async fn offer_proxy(State(state): State<WebState>, body: axum::body::Bytes) -> Response {
    #[cfg(feature = "memory-prototype")]
    if let (Some(chat), Ok(offer)) = (
        &state.chat,
        serde_json::from_slice::<serde_json::Value>(&body),
    ) {
        if let Some(key) = offer_session(&offer) {
            if memory_chat::is_memory(chat, &key).await {
                return memory_chat::unsupported();
            }
        }
    }
    let Some(target) = &state.offer_target else {
        return (StatusCode::NOT_FOUND, "voice offers are disabled\n").into_response();
    };
    let (body, bound) = match persona_offer(&state, target, body).await {
        Ok(ready) => ready,
        Err(refused) => return *refused,
    };
    let answered = forward_offer(target, body).await;
    // An offer the worker did not take is no call: the binding it made goes,
    // and only that one — a call a later offer placed keeps its own.
    if let (Some((key, id)), Some(chat)) = (bound, &state.chat) {
        if !answered.status().is_success() {
            chat.personas.release_offer(&key, id);
            return answered;
        }
        // One it took: the answer names the binding, for the page's hang-up
        // to release exactly this call's. An answer that cannot carry the id
        // leaves a binding no hang-up could name, so it goes now: that call
        // has no persona to speak to, which is the safe way to fail
        // (review of #483).
        let (answered, named) = with_call_id(answered, id).await;
        if !named {
            chat.personas.release_offer(&key, id);
        }
        return answered;
    }
    answered
}

/// The worker's answer with `"call": id` added — the binding a persona call
/// holds, which its hang-up names — and whether it could be added. An answer
/// that is not a JSON object passes unchanged, and the caller releases the
/// binding no hang-up could name.
async fn with_call_id(answered: Response, id: u64) -> (Response, bool) {
    let (parts, body) = answered.into_parts();
    let Ok(bytes) = axum::body::to_bytes(body, 1 << 20).await else {
        return (
            (
                StatusCode::BAD_GATEWAY,
                "reading the voice runner's answer\n",
            )
                .into_response(),
            false,
        );
    };
    let named = match serde_json::from_slice::<serde_json::Value>(&bytes) {
        Ok(serde_json::Value::Object(mut answer)) => {
            answer.insert("call".into(), serde_json::json!(id));
            serde_json::to_vec(&answer).ok()
        }
        _ => None,
    };
    let ok = named.is_some();
    let out = named.unwrap_or_else(|| bytes.to_vec());
    (Response::from_parts(parts, axum::body::Body::from(out)), ok)
}

/// A refusal of an offer, as `persona_offer` answers one.
fn offer_refused(status: StatusCode, why: impl std::fmt::Display) -> Box<Response> {
    Box::new((status, format!("{why}\n")).into_response())
}

/// An offer, as the worker may see it, when it names a persona chat
/// (PERSONA-DESIGN.md §11) — the second place serve is a participant rather
/// than a pipe, after the incognito vouch.
///
/// - **The lock.** The page offers with the unlock it holds
///   (`request_data.unlock`); a call to a persona the token does not show is
///   refused as its page is, and the token stays here (`bind`) — the worker
///   never holds it.
/// - **The voice.** Serve, not the page, says which voice the persona
///   speaks in (`persona_voice`), checked against what the worker can speak
///   before the call exists: an unknown voice refuses the call by name.
///
/// Everything is checked before anything binds, so a refused offer leaves
/// no binding and never touches a call already placed. The binding comes
/// back with its id, for `offer_proxy` to release if the worker does not
/// take the call. Any other offer passes unchanged except that a page
/// cannot name a `persona_voice` of its own.
async fn persona_offer(
    state: &WebState,
    target: &str,
    body: axum::body::Bytes,
) -> Result<(axum::body::Bytes, Option<(String, u64)>), Box<Response>> {
    let Ok(serde_json::Value::Object(mut offer)) = serde_json::from_slice(&body) else {
        // `forward_offer` refuses what it cannot read.
        return Ok((body, None));
    };
    let key = offer_session(&serde_json::Value::Object(offer.clone()));
    let Some(request) = offer
        .get_mut("request_data")
        .and_then(|r| r.as_object_mut())
    else {
        return Ok((body, None));
    };
    let page_voice = request.remove("persona_voice").is_some();
    let unlock = request.remove("unlock");
    let Some(key) = key.filter(|k| persona_chat::is_persona_key(k)) else {
        return if page_voice || unlock.is_some() {
            Ok((reencode(&offer)?, None))
        } else {
            Ok((body, None))
        };
    };
    let Some(chat) = &state.chat else {
        return Err(offer_refused(StatusCode::NOT_FOUND, "no such persona chat"));
    };
    let token = unlock.and_then(|t| t.as_str().map(str::to_string));
    let name = chat
        .personas
        .check_call(&state.library, &key, token.as_deref())
        .await
        .map_err(|r| Box::new(r.into_response()))?;
    let voice = chat
        .personas
        .call_voice(&name)
        .map_err(|why| offer_refused(StatusCode::CONFLICT, why))?;
    if let Some(voice) = &voice {
        match runner_voices(target).await {
            Ok(known) if known.iter().any(|v| v == &voice.voice) => {}
            Ok(_) => {
                return Err(offer_refused(
                    StatusCode::CONFLICT,
                    format!(
                        "voice `{}` is not one the voice server lists — record or add it first",
                        voice.voice
                    ),
                ))
            }
            Err(why) => return Err(offer_refused(StatusCode::CONFLICT, why)),
        }
        // Refused rather than defaulted: a missing or null `persona_voice`
        // reads on the worker as the default voice.
        let bound = serde_json::to_value(voice).map_err(|e| {
            offer_refused(
                StatusCode::CONFLICT,
                format!("the persona's voice would not encode: {e}"),
            )
        })?;
        let Some(request) = offer
            .get_mut("request_data")
            .and_then(|r| r.as_object_mut())
        else {
            return Err(offer_refused(
                StatusCode::INTERNAL_SERVER_ERROR,
                "the offer lost its request_data",
            ));
        };
        request.insert("persona_voice".into(), bound);
    }
    let body = reencode(&offer)?;
    // Last, once nothing can refuse: the binding this offer makes.
    let id = chat.personas.bind(&key, token);
    Ok((body, Some((key, id))))
}

/// An edited offer back to bytes — refused, never the original, which still
/// carries what was stripped from it.
fn reencode(
    offer: &serde_json::Map<String, serde_json::Value>,
) -> Result<axum::body::Bytes, Box<Response>> {
    serde_json::to_vec(offer)
        .map(axum::body::Bytes::from)
        .map_err(|e| {
            offer_refused(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("the offer would not re-encode: {e}"),
            )
        })
}

/// The voices the runner beside `target` can speak in: `GET /mecha/voices`,
/// answered `{"voices": [...]}` by a worker that binds persona voices. Every
/// other answer is "unknown", never permissive, and says which unknown it
/// is: a worker without the route needs a restart, one whose TTS could not
/// be asked (`{"voices": null}`) needs its TTS.
async fn runner_voices(target: &str) -> Result<Vec<String>, &'static str> {
    const UNREACHABLE: &str = "the voice worker did not answer which voices it has";
    let url = reqwest::Url::parse(target)
        .and_then(|t| t.join("/mecha/voices"))
        .map_err(|_| UNREACHABLE)?;
    let resp = reqwest::Client::new()
        .get(url)
        // The worker asks its TTS in turn; a server still loading its model
        // must not read as one that has no voices.
        .timeout(std::time::Duration::from_secs(15))
        .send()
        .await
        .map_err(|_| UNREACHABLE)?;
    if resp.status() == StatusCode::NOT_FOUND {
        return Err("the voice worker predates persona voices — restart it on a current checkout");
    }
    if !resp.status().is_success() {
        return Err(UNREACHABLE);
    }
    let v: serde_json::Value = resp.json().await.map_err(|_| UNREACHABLE)?;
    match v.get("voices") {
        Some(serde_json::Value::Array(list)) => list
            .iter()
            .map(|x| x.as_str().map(str::to_string))
            .collect::<Option<_>>()
            .ok_or(UNREACHABLE),
        Some(serde_json::Value::Null) => {
            Err("the voice worker could not ask its TTS server which voices it has")
        }
        _ => Err(UNREACHABLE),
    }
}

/// The pipe behind `offer_proxy`, apart from the state that switches it off.
///
/// An offer naming an incognito chat is the one exception to "a pipe, not a
/// participant" (`INCOGNITO-DESIGN.md` §6.4). The worker logs a call from the
/// moment it holds the offer unless it keeps no text of it, and a worker
/// that predates the silence would write the chat's key — and then its
/// words — before the facade's gate ever ran. So the runner is asked first
/// (`runner_keeps_no_text`), and without a yes the offer never reaches it;
/// with one, the answer says so (`unlogged`), which the page requires before
/// it lets a word through. Refused without a log line: the refusal would say
/// what kind of chat was called.
async fn forward_offer(target: &str, body: axum::body::Bytes) -> Response {
    let client = reqwest::Client::new();
    // An offer serve cannot read is not one it relays: the worker's parser
    // accepts shapes `serde_json` refuses (`NaN`, deeper nesting), so an
    // unreadable body could name an incognito chat to the worker while
    // naming nothing here (review of #376). The page only ever sends an
    // object.
    let Some(offer) = serde_json::from_slice::<serde_json::Value>(&body)
        .ok()
        .filter(|v| v.is_object())
    else {
        return (StatusCode::BAD_REQUEST, "malformed offer\n").into_response();
    };
    let incognito = offer_names_incognito(&offer);
    // The prefix decides it, and a name carrying it must also be one the
    // worker will accept: it validates to `valid_key`'s rule and would drop a
    // malformed one — and with it the chat binding and the silence — while
    // this side had vouched for the call (review of #376).
    if incognito && !offer_session(&offer).is_some_and(|s| chat::valid_key(&s)) {
        return (StatusCode::BAD_REQUEST, "malformed chat session\n").into_response();
    }
    if incognito && !runner_keeps_no_text(&client, target).await {
        return (StatusCode::CONFLICT, format!("{UNLOGGED_WORKER_WANTED}\n")).into_response();
    }
    let sent = client
        .post(target)
        .header("content-type", "application/json")
        .body(body.to_vec())
        .timeout(std::time::Duration::from_secs(15))
        .send()
        .await;
    match sent {
        Ok(resp) => {
            let status =
                StatusCode::from_u16(resp.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
            // Serve logs at `warn` by default, so until this line a call
            // that never connected left no record anywhere: the worker's
            // journal shows only offers that reached it. 2026-09-12 had two
            // calls in the journal and an afternoon of failed attempts.
            if !status.is_success() {
                tracing::warn!("voice offer: runner answered {status}");
            }
            match resp.bytes().await {
                Ok(bytes) => (
                    status,
                    [("content-type", "application/json")],
                    if incognito && status.is_success() {
                        vouched_answer(&bytes)
                    } else {
                        bytes.to_vec()
                    },
                )
                    .into_response(),
                Err(e) => {
                    (StatusCode::BAD_GATEWAY, format!("reading answer: {e}\n")).into_response()
                }
            }
        }
        Err(e) => {
            let why = error_chain(&e);
            tracing::warn!("voice offer: runner unreachable: {why}");
            (
                StatusCode::BAD_GATEWAY,
                format!("voice runner unreachable: {why}\n"),
            )
                .into_response()
        }
    }
}

/// What the page shows when a call into an incognito chat is refused at the
/// door because the voice worker cannot keep it unlogged.
const UNLOGGED_WORKER_WANTED: &str = "this voice worker keeps call logs — restart \
     mecha-voice-worker to talk in an incognito chat";

/// Whether an offer names an incognito chat (`request_data.session`, the
/// passthrough the worker reads), on the prefix as the worker decides it.
fn offer_names_incognito(offer: &serde_json::Value) -> bool {
    offer_session(offer).is_some_and(|s| incognito::is_incognito_key(&s))
}

/// The session an offer names, trimmed as the worker trims it.
fn offer_session(offer: &serde_json::Value) -> Option<String> {
    Some(
        offer
            .get("request_data")?
            .get("session")?
            .as_str()?
            .trim()
            .to_string(),
    )
}

/// Ask the runner beside `target` whether it holds its log silence for an
/// incognito call: `GET /mecha/unlogged`, answered `{"unlogged": true}` by a
/// worker that does. Anything else — a 404 from one that predates it, a
/// timeout, a body that says otherwise — is no.
async fn runner_keeps_no_text(client: &reqwest::Client, target: &str) -> bool {
    let Ok(url) = reqwest::Url::parse(target).and_then(|t| t.join("/mecha/unlogged")) else {
        return false;
    };
    let Ok(resp) = client
        .get(url)
        .timeout(std::time::Duration::from_secs(3))
        .send()
        .await
    else {
        return false;
    };
    if !resp.status().is_success() {
        return false;
    }
    resp.json::<serde_json::Value>()
        .await
        .ok()
        .and_then(|v| v.get("unlogged")?.as_bool())
        == Some(true)
}

/// The runner's answer with `"unlogged": true` added — the page's condition
/// for letting a word into an incognito call. `setRemoteDescription` ignores
/// the extra member. An answer that is not a JSON object passes unchanged,
/// and without the flag the page refuses the call.
fn vouched_answer(bytes: &[u8]) -> Vec<u8> {
    match serde_json::from_slice::<serde_json::Value>(bytes) {
        Ok(serde_json::Value::Object(mut answer)) => {
            answer.insert("unlogged".into(), serde_json::Value::Bool(true));
            serde_json::to_vec(&answer).unwrap_or_else(|_| bytes.to_vec())
        }
        _ => bytes.to_vec(),
    }
}

/// What the Home screen renders: the five queues and doctor's findings,
/// each section independently `null` when its verb could not answer —
/// "could not look" must never render as "nothing waiting".
async fn summary(State(state): State<WebState>) -> Json<serde_json::Value> {
    let (queues, doctor) = tokio::join!(
        self_cli_json(&["review", "queues", "--json"], false),
        // Doctor exits 1 *with findings on stdout* when something is wrong —
        // that is an answer, not a failure.
        self_cli_json(&["doctor", "--json"], true),
    );
    let mut errors = Vec::new();
    let queues = queues.unwrap_or_else(|e| {
        errors.push(format!("review queues: {e}"));
        serde_json::Value::Null
    });
    let doctor = doctor.unwrap_or_else(|e| {
        errors.push(format!("doctor: {e}"));
        serde_json::Value::Null
    });
    #[cfg(feature = "memory-prototype")]
    let memory_available = state
        .chat
        .as_ref()
        .is_some_and(|chat| chat.memory_profile.is_some());
    #[cfg(not(feature = "memory-prototype"))]
    let memory_available = false;
    Json(serde_json::json!({
        "chat_memory": {"available":memory_available,"mode":"episodic","max_input_bytes":2048,"typed_text_only":true},
        "owner": state.owner_login.as_str(),
        "queues": queues,
        "doctor": doctor,
        "errors": errors,
    }))
}

async fn today() -> axum::response::Response {
    use axum::response::IntoResponse;
    match self_cli_json(&["workflow", "today"], false).await {
        Ok(v) => Json(v).into_response(),
        Err(e) => (
            axum::http::StatusCode::SERVICE_UNAVAILABLE,
            format!("Today could not be read: {e:#}"),
        )
            .into_response(),
    }
}

async fn workflow_action(
    State(state): State<WebState>,
    axum::extract::Path((id, action)): axum::extract::Path<(String, String)>,
    Json(body): Json<serde_json::Value>,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    match action.as_str() {
        "verify" | "ack" | "close" | "reopen" => {
            review::verb(&state, &["workflow", &action, &id]).await
        }
        "snooze" => match body["until"].as_str() {
            Some(until) => review::verb(&state, &["workflow", "snooze", &id, until]).await,
            None => (axum::http::StatusCode::BAD_REQUEST, "snooze needs until").into_response(),
        },
        _ => (axum::http::StatusCode::NOT_FOUND, "unknown workflow action").into_response(),
    }
}

/// Run our own binary with `args` and parse its stdout as JSON.
///
/// `exit_one_ok` admits commands whose exit 1 means "findings" rather than
/// "failed" (doctor's contract). Ten seconds is generous for store reads and
/// short enough that a wedged child cannot hang the page.
async fn self_cli_json(args: &[&str], exit_one_ok: bool) -> Result<serde_json::Value> {
    let output = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        tokio::process::Command::new(crate::exe::self_exe())
            .args(args)
            .output(),
    )
    .await
    .context("timed out")?
    .context("spawning")?;

    let ok = output.status.success() || (exit_one_ok && output.status.code() == Some(1));
    if !ok {
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!(
            "exit {:?}: {}",
            output.status.code(),
            stderr.lines().next().unwrap_or("no error output")
        );
    }
    serde_json::from_slice(&output.stdout).context("parsing JSON output")
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use tower::util::ServiceExt;

    pub(super) fn test_router() -> Router {
        test_router_gated(gate::Gate::default())
    }

    /// A persona's week stores the days it draws, so its `GET` asks for the
    /// page's own header, which `owner_guard` asks only of mutations: the
    /// owner's session from another site is refused before any draw.
    #[tokio::test]
    async fn a_week_is_refused_without_the_pages_header() {
        let ask = |verified: bool, site: Option<&'static str>| {
            let mut req = Request::builder()
                .method("GET")
                .uri("/api/personas/mara/week?date=2026-10-24")
                .header("Tailscale-User-Login", "owner@example.com");
            if verified {
                req = req.header("x-mecha-request", "1");
            }
            if let Some(site) = site {
                req = req.header("sec-fetch-site", site);
            }
            req.body(Body::empty()).unwrap()
        };
        for (verified, site) in [
            (false, None),
            (false, Some("same-origin")),
            (true, Some("cross-site")),
        ] {
            let response = test_router().oneshot(ask(verified, site)).await.unwrap();
            assert_eq!(
                response.status(),
                StatusCode::FORBIDDEN,
                "{verified} {site:?}"
            );
            let body = axum::body::to_bytes(response.into_body(), 4096)
                .await
                .unwrap();
            assert!(String::from_utf8_lossy(&body).contains("request verification failed"));
        }
        // The page's own request passes the check and reaches the handler,
        // which here has no chat state to answer from.
        let response = test_router()
            .oneshot(ask(true, Some("same-origin")))
            .await
            .unwrap();
        assert_ne!(response.status(), StatusCode::FORBIDDEN);
    }

    /// `test_router` with a gate: the features its routes answer
    /// `feature_off` for.
    fn test_router_gated(gate: gate::Gate) -> Router {
        router(
            WebState {
                board: Default::default(),
                owner_login: Arc::new("owner@example.com".into()),
                chat: None,
                offer_target: None,
                voices_dir: None,
                stt_url: Arc::new(mecha_core::config::VoiceConfig::DEFAULT_STT_URL.to_string()),
                library: library::state_for_tests(
                    std::env::temp_dir()
                        .join(format!("mecha-serve-test-lib-{}", uuid::Uuid::new_v4())),
                ),
                features_at_start: Arc::default(),
                gate: Arc::new(gate),
                review: Arc::new(review::ReviewState {
                    outbox_root: std::env::temp_dir().join("mecha-serve-test-outbox"),
                    sessions_dir: None,
                }),
            },
            None,
        )
    }

    /// `test_router`'s state, for a test that builds its own router.
    pub(super) fn test_state() -> WebState {
        WebState {
            board: Default::default(),
            owner_login: Arc::new("owner@example.com".into()),
            chat: None,
            offer_target: None,
            voices_dir: None,
            stt_url: Arc::new(mecha_core::config::VoiceConfig::DEFAULT_STT_URL.to_string()),
            library: library::state_for_tests(
                std::env::temp_dir().join(format!("mecha-serve-test-lib-{}", uuid::Uuid::new_v4())),
            ),
            features_at_start: Arc::default(),
            gate: Arc::new(gate::Gate::default()),
            review: Arc::new(review::ReviewState {
                outbox_root: std::env::temp_dir().join("mecha-serve-test-outbox"),
                sessions_dir: None,
            }),
        }
    }

    /// Every route is added through `api()`'s `.at`, with its owner — none
    /// through a bare `.route`, which would add one with no owner and so no
    /// guard (FEATURES-DESIGN.md "every route belongs to exactly one feature
    /// or to the core"). And the shared routes land where ruling L1 put
    /// them: the library's lock and portraits are core, because Personas
    /// uses them; the rest of the library is the library's.
    #[test]
    fn every_route_is_registered_with_its_owner() {
        let src = include_str!("mod.rs");
        let body = |name: &str| {
            let start = src.find(name).unwrap_or_else(|| panic!("{name} not found"));
            let end = start + src[start..].find("\n}\n").unwrap();
            &src[start..end]
        };
        let api_body = body("\nfn api() -> gate::Owned {");
        // The router serve runs: `router` is the tests' delegation to it.
        let router_body = body("\nfn router_with_preview(");
        assert!(
            !api_body.contains(".route(") && !router_body.contains(".route("),
            "a route added with `.route` has no owner — use `.at`"
        );
        let (_, owners) = api().finish();
        assert_eq!(
            api_body.matches(".at(").count(),
            owners.0.len(),
            "every `.at` is one owned route"
        );
        use gate::Owner;
        use mecha_core::feature::Feature;
        for (path, owner) in [
            ("/api/library/unlock", Owner::Core),
            ("/api/library/relock", Owner::Core),
            ("/api/settings/lock", Owner::Core),
            ("/api/library/portrait/{blob}", Owner::Core),
            ("/api/library", Owner::Of(Feature::Library)),
            ("/api/queue", Owner::Of(Feature::Graph)),
            ("/api/entity/create", Owner::Of(Feature::Graph)),
            ("/api/proposals", Owner::Core),
            ("/api/proposals/{store}", Owner::ProposalStore),
            ("/api/chat/{key}/send", Owner::ChatKey),
            ("/api/asks", Owner::Core),
            ("/api/questions", Owner::Core),
            ("/api/questions/dismiss", Owner::Core),
            ("/api/background", Owner::Core),
            ("/api/browser-runs", Owner::Core),
            ("/api/browser-runs/{id}", Owner::Core),
            ("/api/browser-runs/{id}/live", Owner::Core),
            ("/api/browser-runs/{id}/steps/{n}/picture", Owner::Core),
            ("/api/autopilot/pause", Owner::Core),
            ("/api/notifications", Owner::Core),
            ("/api/notifications/read", Owner::Core),
            ("/api/notifications/events", Owner::Core),
            ("/api/results", Owner::Core),
            ("/api/results/read", Owner::Core),
            ("/api/jobs", Owner::Core),
            ("/api/jobs/preview", Owner::Core),
            ("/api/jobs/save", Owner::Core),
            ("/api/jobs/check", Owner::Core),
            ("/api/jobs/enabled", Owner::Core),
            ("/api/jobs/run", Owner::Core),
            ("/api/jobs/stop", Owner::Core),
            ("/api/jobs/delete", Owner::Core),
            ("/api/features", Owner::Core),
            ("/api/calendar/events", Owner::Of(Feature::Mail)),
            ("/api/calendar/jobs", Owner::Of(Feature::Mail)),
            ("/api/calendar/choice", Owner::Of(Feature::Mail)),
            ("/api/calendar/event", Owner::Of(Feature::Mail)),
        ] {
            assert_eq!(owners.0.get(path), Some(&owner), "{path}");
        }
    }

    /// A concrete request path for a route template, choosing the segment
    /// that puts a shared route in the feature's hands.
    fn concrete(template: &str, owner: gate::Owner) -> String {
        let mut out = template.to_string();
        let key = match owner {
            gate::Owner::ProposalStore => "entities",
            gate::Owner::ChatKey => "incognito-k",
            _ => "x",
        };
        while let Some(start) = out.find('{') {
            let end = start + out[start..].find('}').unwrap();
            out.replace_range(start..=end, key);
        }
        out
    }

    /// F4 for every route a switched-off feature owns, over the stub router —
    /// where every route answers every method with "reached", so the guard is
    /// the only thing that can say anything else: each gated feature's route
    /// answers 404 `feature_off` naming the feature and the command, and every
    /// core route is reached. The first version swept the real router, where a
    /// core route ran its real handler — `model cancel` spawned the test
    /// binary as a child (review of #451). The real router is held to the same
    /// answer below for one route of every owner kind, each refused before
    /// its handler can run. Every non-core route must refuse: a feature added
    /// with routes but its guards still to come (`gated() == false`) fails
    /// here, loudly — declare its routes with its guards, or teach this test
    /// the exception.
    #[tokio::test]
    async fn an_off_feature_s_routes_answer_feature_off_and_nothing_else_does() {
        use mecha_core::feature::{Feature, Refusal};
        let every_gated: Vec<Refusal> = Feature::ALL
            .iter()
            .filter(|f| f.gated())
            .map(|&f| Refusal {
                feature: f,
                why: "not enabled in [features]".into(),
                fix: format!("mecha features enable {}", f.switch_owner().id()),
            })
            .collect();
        let (_, owners) = api().finish();
        let mut stub = Router::new();
        for path in owners.0.keys() {
            stub = stub.route(path, axum::routing::any(|| async { "reached" }));
        }
        let stub = stub.layer(middleware::from_fn_with_state(
            (
                Arc::new(gate::Gate::refusing(every_gated.clone())),
                Arc::clone(&owners),
            ),
            gate::guard,
        ));
        let (mut refused, mut core) = (0, 0);
        for (template, owner) in &owners.0 {
            let path = concrete(template, *owner);
            let response = stub
                .clone()
                .oneshot(Request::builder().uri(&path).body(Body::empty()).unwrap())
                .await
                .unwrap();
            let status = response.status();
            let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
                .await
                .unwrap();
            let body = String::from_utf8_lossy(&bytes).into_owned();
            let feature = match owner {
                gate::Owner::Core => None,
                gate::Owner::Of(f) => Some(*f),
                gate::Owner::ProposalStore => Some(Feature::Graph),
                gate::Owner::ChatKey => Some(Feature::Incognito),
            };
            match feature {
                Some(f) => {
                    assert_eq!(status, StatusCode::NOT_FOUND, "{path}: {body}");
                    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
                    assert_eq!(v["error"], "feature_off", "{path}");
                    assert_eq!(v["feature"], f.id(), "{path}");
                    assert_eq!(
                        v["fix"],
                        format!("mecha features enable {}", f.switch_owner().id()),
                        "{path}"
                    );
                    refused += 1;
                }
                None => {
                    assert_eq!(body, "reached", "core {path}");
                    core += 1;
                }
            }
        }
        // Every feature is guarded since 3b: each non-core route refuses.
        assert_eq!(refused + core, owners.0.len());
        assert!(
            refused >= 80 && core >= 30,
            "{refused} refused, {core} core"
        );

        // The real router, layers and all: one route of every owner kind,
        // each refused before its handler runs.
        for (method, uri, id) in [
            ("POST", "/api/mail/compose", "mail"),
            ("POST", "/api/mail/write", "mail"),
            ("GET", "/api/tasks/auto", "tasks"),
            ("POST", "/api/tasks/auto", "tasks"),
            ("POST", "/api/tasks/order", "tasks"),
            ("GET", "/api/tasks/projects", "tasks"),
            ("POST", "/api/tasks/projects/create", "tasks"),
            ("POST", "/api/tasks/projects/adopt", "tasks"),
            ("POST", "/api/tasks/projects/rename", "tasks"),
            ("POST", "/api/tasks/projects/pin", "tasks"),
            ("POST", "/api/tasks/projects/unpin", "tasks"),
            ("POST", "/api/tasks/projects/layout", "tasks"),
            ("POST", "/api/tasks/projects/archive", "tasks"),
            ("POST", "/api/tasks/projects/restore", "tasks"),
            ("POST", "/api/tasks/rename", "tasks"),
            ("POST", "/api/tasks/project", "tasks"),
            ("POST", "/api/tasks/bring-back", "tasks"),
            ("GET", "/api/mail/contacts?q=a", "graph"),
            ("GET", "/api/mail/rules", "mail_rules"),
            ("POST", "/api/mail/rules/add", "mail_rules"),
            ("POST", "/api/mail/rules/notice/edit", "mail_rules"),
            ("POST", "/api/mail/rules/notice/mode", "mail_rules"),
            ("POST", "/api/mail/rules/notice/pause", "mail_rules"),
            ("POST", "/api/mail/rules/pause-all", "mail_rules"),
            ("POST", "/api/mail/rules/undo", "mail_rules"),
            ("POST", "/api/mail/rules/wrong-match", "mail_rules"),
            ("POST", "/api/mail/rules/notice/test", "mail_rules"),
            ("POST", "/api/entity/create", "graph"),
            ("GET", "/api/personas", "personas"),
            ("POST", "/api/proposals/entities/x/accept", "graph"),
            ("POST", "/api/chat/incognito-k/send", "incognito"),
            ("POST", "/api/chat/k/auto", "followups"),
            ("POST", "/api/offer", "calls"),
            ("GET", "/api/frontdoor", "frontdoor"),
            // The picker writes the owner's ~/.mecha/github files: off, it
            // reads and writes nothing.
            ("GET", "/api/github/picker", "github"),
            ("POST", "/api/github/picker/selection", "github"),
            ("POST", "/api/github/picker/packages", "github"),
        ] {
            let response = test_router_gated(gate::Gate::refusing(every_gated.clone()))
                .oneshot(
                    Request::builder()
                        .method(method)
                        .uri(uri)
                        .header("Tailscale-User-Login", "owner@example.com")
                        .header("x-mecha-request", "1")
                        .header("content-type", "application/json")
                        .body(Body::from("{}"))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::NOT_FOUND, "{uri}");
            let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
                .await
                .unwrap();
            let v: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(v["error"], "feature_off", "{uri}");
            assert_eq!(v["feature"], id, "{uri}");
        }
    }

    /// The guard alone, over a router where every owned route answers every
    /// method with "reached": with nothing refused, every route is reached;
    /// with every gated feature refused, exactly the core ones are. Against
    /// the real router a probe of the wrong method is a 405 with no body,
    /// which cannot say `feature_off` whatever the guard does (review of
    /// #451) — here the only thing that can answer anything else is the guard.
    #[tokio::test]
    async fn the_guard_lets_every_route_through_when_nothing_is_off() {
        use mecha_core::feature::{Feature, Refusal};
        let (_, owners) = api().finish();
        let stub = |gate: gate::Gate| {
            let mut r = Router::new();
            for path in owners.0.keys() {
                r = r.route(path, axum::routing::any(|| async { "reached" }));
            }
            r.layer(middleware::from_fn_with_state(
                (Arc::new(gate), Arc::clone(&owners)),
                gate::guard,
            ))
        };
        let every_gated: Vec<Refusal> = Feature::ALL
            .iter()
            .filter(|f| f.gated())
            .map(|&f| Refusal {
                feature: f,
                why: "off".into(),
                fix: "enable".into(),
            })
            .collect();
        let get = |app: Router, path: String| async move {
            let response = app
                .oneshot(Request::builder().uri(&path).body(Body::empty()).unwrap())
                .await
                .unwrap();
            let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
                .await
                .unwrap();
            String::from_utf8_lossy(&bytes).into_owned()
        };
        let (mut reached, mut kept) = (0, 0);
        for (template, owner) in &owners.0 {
            let path = concrete(template, *owner);
            assert_eq!(
                get(stub(gate::Gate::default()), path.clone()).await,
                "reached",
                "{path} refused with nothing off"
            );
            reached += 1;
            if matches!(owner, gate::Owner::Core) {
                assert_eq!(
                    get(
                        stub(gate::Gate::refusing(every_gated.clone())),
                        path.clone()
                    )
                    .await,
                    "reached",
                    "core {path} refused"
                );
                kept += 1;
            }
        }
        assert!(
            reached >= 119 && kept >= 30,
            "{reached} reached, {kept} core"
        );
    }

    /// The live gate follows the file within one process, both ways: a
    /// feature enabled while `serve` runs opens its routes at once — the
    /// start-time snapshot 404'd them while the nav already showed the tab —
    /// and one disabled stops them at once. A file that does not load refuses
    /// (review of #451). Over the stub, so no real handler — and no real
    /// `mecha-graph` — can run.
    #[tokio::test]
    async fn the_gate_follows_the_file_without_a_restart() {
        let home = crate::testenv::HomeGuard::new("serve-live-gate");
        let (_, owners) = api().finish();
        let mut stub = Router::new();
        for path in owners.0.keys() {
            stub = stub.route(path, axum::routing::any(|| async { "reached" }));
        }
        let app = stub.layer(middleware::from_fn_with_state(
            (Arc::new(gate::Gate::Live), Arc::clone(&owners)),
            gate::guard,
        ));
        let get = |uri: &'static str| {
            let app = app.clone();
            async move {
                let response = app
                    .oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap())
                    .await
                    .unwrap();
                let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
                    .await
                    .unwrap();
                String::from_utf8_lossy(&bytes).into_owned()
            }
        };
        let write = |body: &str| std::fs::write(home.dir.join("config.toml"), body).unwrap();

        write("[features]\ngraph = false\n");
        assert!(get("/api/find").await.contains("feature_off"));
        assert_eq!(
            get("/api/questions").await,
            "reached",
            "core is never asked"
        );
        write("[features]\ngraph = true\n");
        assert_eq!(get("/api/find").await, "reached", "enabled with no restart");
        write("[features]\ngraph = false\n");
        assert!(
            get("/api/find").await.contains("feature_off"),
            "disabled with no restart"
        );
        write("[features]\ngraph = true\nnot toml at all\n");
        let said = get("/api/find").await;
        assert!(
            said.contains("cannot tell whether it is switched on"),
            "{said}"
        );
    }

    /// The two owners that read a capture read it decoded, as the handler
    /// does: `%65ntities` is the graph's `entities` store and `%69ncognito-`
    /// an incognito room. Read raw, the encoded spelling walked past a graph
    /// that was off into a handler that decoded it and wrote the graph
    /// (review of #451). A core store and a core key still pass.
    #[tokio::test]
    async fn an_encoded_capture_is_read_as_the_handler_reads_it() {
        use mecha_core::feature::{Feature, Refusal};
        let refuse = |f: Feature| Refusal {
            feature: f,
            why: "off".into(),
            fix: format!("mecha features enable {}", f.id()),
        };
        let app = || {
            test_router_gated(gate::Gate::refusing([
                refuse(Feature::Graph),
                refuse(Feature::Incognito),
            ]))
        };
        for (method, uri, refused) in [
            ("POST", "/api/proposals/%65ntities/x/accept", Some("graph")),
            ("GET", "/api/proposals/%65ntities", Some("graph")),
            ("GET", "/api/proposals/entities", Some("graph")),
            ("GET", "/api/proposals/rules", None),
            // A store the table does not know fails closed.
            ("GET", "/api/proposals/nonesuch", Some("graph")),
            ("POST", "/api/chat/%69ncognito-k/send", Some("incognito")),
            ("POST", "/api/chat/incognito-k/send", Some("incognito")),
            ("POST", "/api/chat/web-k/send", None),
        ] {
            let response = app()
                .oneshot(
                    Request::builder()
                        .method(method)
                        .uri(uri)
                        .header("Tailscale-User-Login", "owner@example.com")
                        .header("x-mecha-request", "1")
                        .header("content-type", "application/json")
                        .body(Body::from("{}"))
                        .unwrap(),
                )
                .await
                .unwrap();
            let status = response.status();
            let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
                .await
                .unwrap();
            let body = String::from_utf8_lossy(&bytes);
            match refused {
                Some(id) => {
                    assert_eq!(status, StatusCode::NOT_FOUND, "{uri}: {body}");
                    assert!(
                        body.contains(&format!("\"feature\":\"{id}\"")),
                        "{uri}: {body}"
                    );
                }
                None => assert!(!body.contains("feature_off"), "{uri}: {body}"),
            }
        }
    }

    /// The feature guard answers only the owner. A probe without the header
    /// gets `owner_guard`'s 403 and learns nothing — not even that a feature
    /// is off, which would be an inventory of the install (§4.2 item 4).
    #[tokio::test]
    async fn an_off_feature_s_route_tells_a_stranger_nothing() {
        use mecha_core::feature::{Feature, Refusal};
        let app = test_router_gated(gate::Gate::refusing([Refusal {
            feature: Feature::Mail,
            why: "not enabled in [features]".into(),
            fix: "mecha features enable mail".into(),
        }]));
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/api/mail")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        assert!(!String::from_utf8_lossy(&bytes).contains("feature"));
    }

    fn request(header: Option<&str>) -> Request<Body> {
        let mut builder = Request::builder().uri("/api/ping");
        if let Some(v) = header {
            builder = builder.header("Tailscale-User-Login", v);
        }
        builder.body(Body::empty()).unwrap()
    }

    #[tokio::test]
    async fn a_request_without_the_login_header_is_refused() {
        let response = test_router().oneshot(request(None)).await.unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn a_request_with_the_wrong_login_is_refused() {
        let response = test_router()
            .oneshot(request(Some("stranger@example.com")))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
    }

    /// With a preview origin, the app's policy names exactly it in
    /// `frame-src` and nothing else changes: still framed by nobody, still
    /// `script-src 'self'` (review of #651).
    #[tokio::test]
    async fn a_preview_origin_is_named_in_frame_src_and_nowhere_else() {
        let csp = |preview: Option<&str>| {
            let app = router_with_preview(test_state(), None, preview);
            async move {
                let response = app
                    .oneshot(request(Some("owner@example.com")))
                    .await
                    .unwrap();
                response.headers()["content-security-policy"]
                    .to_str()
                    .unwrap()
                    .to_string()
            }
        };
        let plain = csp(None).await;
        let framed = csp(Some("https://box.tail.ts.net:8444")).await;
        assert_eq!(
            framed,
            format!("{plain}; frame-src https://box.tail.ts.net:8444")
        );
        assert!(framed.contains("frame-ancestors 'none'"));
        assert_eq!(framed.matches("https:").count(), 1, "{framed}");
    }

    #[tokio::test]
    async fn the_owner_gets_through_and_gets_the_security_headers() {
        let response = test_router()
            .oneshot(request(Some("owner@example.com")))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let csp = response
            .headers()
            .get("content-security-policy")
            .expect("CSP on every response")
            .to_str()
            .unwrap();
        assert!(csp.contains("default-src 'self'"));
        assert!(
            !csp.contains("https:"),
            "no external origin may ever appear in the CSP"
        );
    }

    #[tokio::test]
    async fn only_the_owner_can_dismiss_a_question() {
        for (login, expected) in [
            ("visitor@example.invalid", StatusCode::FORBIDDEN),
            ("owner@example.com", StatusCode::BAD_REQUEST),
        ] {
            let request = Request::builder()
                .method("POST")
                .uri("/api/questions/dismiss")
                .header(TAILSCALE_LOGIN, login)
                .header("x-mecha-request", "1")
                .header("content-type", "application/json")
                .body(Body::from(r#"{"question":""}"#))
                .unwrap();
            assert_eq!(
                test_router().oneshot(request).await.unwrap().status(),
                expected
            );
        }
    }

    #[tokio::test]
    async fn the_mail_routes_sit_behind_the_owner_guard() {
        // New surface, same door: a probe without the header learns nothing,
        // not even that a mail queue exists.
        for uri in [
            "/api/mail",
            "/api/mail/read?thread=t&account=a",
            "/api/mail/calendars",
            "/api/calendar/events?month=2026-12",
            "/api/mail/files?thread=t&account=a",
            "/api/mail/file?thread=t&account=a&number=1",
            "/api/mail/file?thread=t&account=a&message=0&picture=0",
        ] {
            let response = test_router()
                .oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::FORBIDDEN, "{uri}");
        }
    }

    /// `/api/features` end to end, the one seam its unit tests skip: the
    /// owner's request reaches the handler, the global file is read from
    /// the home on each request — an edit lands on the next read, no
    /// restart — and the envelope is what the page indexes.
    #[tokio::test]
    async fn the_features_route_reads_the_global_file_on_every_request() {
        let home = crate::testenv::HomeGuard::new("serve-features");
        let read = || async {
            let response = test_router()
                .oneshot(
                    Request::builder()
                        .uri("/api/features")
                        .header("Tailscale-User-Login", "owner@example.com")
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::OK);
            let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
                .await
                .unwrap();
            serde_json::from_slice::<serde_json::Value>(&bytes).unwrap()
        };
        let personas = |body: &serde_json::Value| {
            body["features"]
                .as_array()
                .unwrap()
                .iter()
                .find(|r| r["id"] == "personas")
                .cloned()
                .unwrap()
        };
        let before = read().await;
        assert_eq!(personas(&before)["shown"], false, "{before:#}");
        assert!(before["unknown_switches"].as_array().unwrap().is_empty());
        std::fs::write(
            home.dir.join("config.toml"),
            "[features]\npersonas = true\n",
        )
        .unwrap();
        let after = read().await;
        assert_eq!(personas(&after)["state"], "on", "{after:#}");
        // This test's serve loaded no switch at start: the flip is pending.
        assert_eq!(personas(&after)["pending"], true);
    }

    #[tokio::test]
    async fn the_settings_routes_sit_behind_the_owner_guard() {
        // The charter save is the only write on the web surface that lands
        // in a file every future run's prompt is built from, so it is the
        // route most worth pinning behind the door — with the reads and the
        // clone verbs beside it. A probe without the header learns nothing,
        // not even that these routes exist.
        for (method, uri) in [
            ("GET", "/api/today"),
            ("POST", "/api/workflows/test/close"),
            ("POST", "/api/workflows/test/snooze"),
            ("POST", "/api/outbox/test/reconcile"),
            ("GET", "/api/settings/charter"),
            ("POST", "/api/settings/charter"),
            // Starts a program.
            ("GET", "/api/settings/vault"),
            ("GET", "/api/settings/images"),
            ("POST", "/api/settings/images"),
            ("GET", "/api/settings/chats"),
            ("POST", "/api/settings/chats"),
            // The skill store: an install or a saved edit lands in what
            // every later run is told it may load, so these are the
            // owner's or nobody's.
            ("GET", "/api/settings/skills"),
            ("GET", "/api/settings/skills/show?name=x"),
            ("POST", "/api/settings/skills/save"),
            ("POST", "/api/settings/skills/create"),
            ("POST", "/api/settings/skills/drafts/save"),
            ("GET", "/api/settings/skills/drafts/show?name=x"),
            ("POST", "/api/settings/skills/drafts/install"),
            ("POST", "/api/settings/skills/drafts/discard"),
            // The owner's LoRA registry: names, descriptions and triggers.
            ("GET", "/api/loras/image"),
            ("POST", "/api/loras/image"),
            ("PUT", "/api/loras/image/x"),
            ("DELETE", "/api/loras/image/x"),
            ("GET", "/api/loras/image/layer/chat"),
            ("PUT", "/api/loras/image/layer/chat"),
            ("GET", "/api/loras/image/layer/persona/x"),
            ("PUT", "/api/loras/image/layer/persona/x"),
            ("GET", "/api/loras/video"),
            ("POST", "/api/loras/video"),
            ("PUT", "/api/loras/video/x"),
            ("DELETE", "/api/loras/video/x"),
            ("GET", "/api/settings/rules"),
            ("POST", "/api/settings/rules/retire"),
            ("POST", "/api/settings/rules/restore"),
            ("GET", "/api/settings/reflections"),
            ("GET", "/api/settings/learning-report"),
            ("GET", "/api/settings/reflections/show?id=x"),
            ("POST", "/api/settings/reflections/edit"),
            ("POST", "/api/settings/reflections/drop"),
            ("POST", "/api/settings/reflections/restore"),
            ("GET", "/api/settings/voice"),
            ("POST", "/api/settings/voice/clone?name=x"),
            ("POST", "/api/settings/voice/clone/delete"),
            ("GET", "/api/library/voices"),
            ("GET", "/api/library/voices/sample?name=x"),
            ("POST", "/api/library/voices/lock"),
            ("POST", "/api/speak"),
            // Every feature, its state and the command that turns it on:
            // an inventory of the install, which a probe without the
            // header must not learn (FEATURES-DESIGN.md §4.2 item 4).
            ("GET", "/api/features"),
            // What this machine records, by board and dataset.
            ("GET", "/api/hud"),
            ("GET", "/api/hud/host"),
            ("GET", "/api/hud/host/data/now"),
            ("GET", "/api/hud-proposals/x"),
            ("GET", "/api/hud-proposals/x/data/y"),
            ("POST", "/api/hud-proposals/x/accept"),
            ("POST", "/api/hud-proposals/x/reject"),
        ] {
            let response = test_router()
                .oneshot(
                    Request::builder()
                        .method(method)
                        .uri(uri)
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::FORBIDDEN, "{method} {uri}");
        }
    }

    #[tokio::test]
    async fn the_graph_routes_sit_behind_the_owner_guard() {
        // The graph tab reads the owner's whole private store — every
        // entity, fact and note — so a probe without the header learns
        // nothing, not even that a graph exists. The two new reads
        // (`related`, `timeline`) are pinned beside the ones that predate
        // them, because a route added later is exactly the one a guard
        // test written earlier cannot be covering — and the two fact
        // writes are the routes most worth pinning: they land live in the
        // store, by the owner's authority, which is exactly what a probe
        // must never borrow.
        for (method, uri) in [
            ("GET", "/api/entity?name=x"),
            ("GET", "/api/find?q=x"),
            ("GET", "/api/notes"),
            ("GET", "/api/related?name=x"),
            ("GET", "/api/timeline?name=x"),
            ("POST", "/api/facts"),
            ("POST", "/api/facts/retract"),
            ("POST", "/api/entity/alias"),
            ("POST", "/api/entity/unalias"),
            ("POST", "/api/entity/merge"),
            ("POST", "/api/entity/create"),
            ("GET", "/api/tasks/auto"),
            ("POST", "/api/tasks/auto"),
            ("GET", "/api/tasks/projects"),
            ("POST", "/api/tasks/projects/create"),
            ("POST", "/api/tasks/projects/adopt"),
            ("POST", "/api/tasks/projects/rename"),
            ("POST", "/api/tasks/projects/pin"),
            ("POST", "/api/tasks/projects/unpin"),
            ("POST", "/api/tasks/projects/layout"),
            ("POST", "/api/tasks/projects/archive"),
            ("POST", "/api/tasks/projects/restore"),
            ("POST", "/api/tasks/rename"),
            ("POST", "/api/tasks/project"),
            ("POST", "/api/tasks/bring-back"),
            // The proposal stores, and the higher-stakes half: an accept on
            // `rules` changes a prompt every future
            // run reads, and one on `entities` applies a
            // merge with no undo. The guard is a whole-router layer, so these
            // are covered today and this pins that they stay so — which is
            // this test's own argument, since a route added later is exactly
            // the one an earlier guard test cannot be covering.
            ("GET", "/api/proposals"),
            ("GET", "/api/proposals/rules"),
            ("GET", "/api/proposals/rules/1"),
            ("POST", "/api/proposals/rules/1/accept"),
            ("POST", "/api/proposals/rules/1/reject"),
        ] {
            let response = test_router()
                .oneshot(
                    Request::builder()
                        .method(method)
                        .uri(uri)
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::FORBIDDEN, "{method} {uri}");
        }
    }

    #[tokio::test]
    async fn the_model_routes_sit_behind_the_owner_guard() {
        // The chip's routes move the model every surface on the machine
        // answers with (§14, D12), so they are the owner's alone: no header
        // is a 403 on all three, and the owner's header without the
        // request-verification header is a 403 on the two that act — the
        // cross-site form the guard exists for. Covered by the whole-router
        // layer today; pinned because a route added later is exactly the
        // one an earlier guard test cannot be covering.
        for (method, uri, owner) in [
            ("GET", "/api/model", false),
            ("POST", "/api/model/use", false),
            ("POST", "/api/model/cancel", false),
            ("POST", "/api/model/add", false),
            ("POST", "/api/model/use", true),
            ("POST", "/api/model/cancel", true),
            // An install fetches tens of GB onto the machine: the owner's,
            // verified, alone (MODEL-CATALOG-DESIGN C4).
            ("POST", "/api/model/add", true),
        ] {
            let mut req = Request::builder()
                .method(method)
                .uri(uri)
                .header("content-type", "application/json");
            if owner {
                req = req.header("Tailscale-User-Login", "owner@example.com");
            }
            let response = test_router()
                .oneshot(req.body(Body::from(r#"{"name":"x"}"#)).unwrap())
                .await
                .unwrap();
            assert_eq!(
                response.status(),
                StatusCode::FORBIDDEN,
                "{method} {uri} owner={owner}"
            );
        }
        // …and the guard is guarding *these* routes: a 403 alone would pass
        // on a misspelled URI too (review, pass 3). The owner, verified,
        // reaches the handler — which refuses an empty name before it spawns
        // anything, so no switch is made against the developer's machine.
        let response = test_router()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/model/use")
                    .header("Tailscale-User-Login", "owner@example.com")
                    .header("x-mecha-request", "1")
                    .header("sec-fetch-site", "same-origin")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"name":"  "}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            response.status(),
            StatusCode::BAD_REQUEST,
            "the owner did not reach the use handler"
        );
        let response = test_router()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/model/add")
                    .header("Tailscale-User-Login", "owner@example.com")
                    .header("x-mecha-request", "1")
                    .header("sec-fetch-site", "same-origin")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"id":" "}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            response.status(),
            StatusCode::BAD_REQUEST,
            "the owner did not reach the add handler"
        );
    }

    #[tokio::test]
    async fn an_invalid_charter_save_is_refused_at_the_handler() {
        // The module doc's claim measured where it is made: a document the
        // runs' own reader refuses comes back 422 from the handler — the
        // validation happens before any path is even resolved, so a refusal
        // here is structurally a refusal to write. (A *valid* save is
        // deliberately not driven from a test: the handler writes to
        // `Charter::default_path()`, which is the developer's real home.)
        let dup =
            r#"{"raw":"[[line]]\nid = \"a\"\ntext = \"x\"\n[[line]]\nid = \"a\"\ntext = \"y\"\n"}"#;
        let response = test_router()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/settings/charter")
                    .header("Tailscale-User-Login", "owner@example.com")
                    .header("x-mecha-request", "1")
                    .header("content-type", "application/json")
                    .body(Body::from(dup))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
    }

    #[tokio::test]
    async fn a_learning_verb_without_a_real_id_is_refused_before_any_child_runs() {
        // Both learning stores resolve by *prefix*, and `starts_with("")`
        // matches every record — `LearningStore::reflexion` and
        // `rules::find_rule` each carry that guard, and this is the third.
        // The point of measuring it here rather than only in the store is
        // that it is the one that runs *before* a child process is spawned:
        // a browser cannot reach the case at all, and a 422 rather than a
        // 404 is also what pins the route as wired.
        for (uri, body) in [
            ("/api/settings/reflections/drop", r#"{"id":""}"#),
            ("/api/settings/reflections/restore", r#"{"id":""}"#),
            ("/api/settings/rules/retire", r#"{"id":""}"#),
            ("/api/settings/rules/restore", r#"{"id":""}"#),
            (
                "/api/settings/reflections/edit",
                r#"{"id":"","text":"a lesson"}"#,
            ),
            // And never a leading dash: the id is a positional argument to
            // a clap command, where one is a flag rather than a value.
            ("/api/settings/rules/retire", r#"{"id":"--help"}"#),
        ] {
            let response = test_router()
                .oneshot(
                    Request::builder()
                        .method("POST")
                        .uri(uri)
                        .header("Tailscale-User-Login", "owner@example.com")
                        .header("x-mecha-request", "1")
                        .header("content-type", "application/json")
                        .body(Body::from(body))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(
                response.status(),
                StatusCode::UNPROCESSABLE_ENTITY,
                "{uri} {body}"
            );
        }
    }

    #[tokio::test]
    async fn an_empty_lesson_is_refused_at_the_handler() {
        // `edit_reflexion` refuses it too; refusing here as well is what
        // keeps the page from spawning a child to be told so.
        let response = test_router()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/settings/reflections/edit")
                    .header("Tailscale-User-Login", "owner@example.com")
                    .header("x-mecha-request", "1")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        r#"{"id":"20260829T014200-ab12cd34","text":"   \n "}"#,
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
    }

    /// A router whose clone endpoints have somewhere to write, so the
    /// content-type boundary and the write path itself are testable — the
    /// default fixture's `voices_dir: None` refuses at the front door
    /// (correctly, and revealing nothing), which also means it cannot pin
    /// anything behind it.
    fn test_router_with_voices(dir: &std::path::Path) -> Router {
        test_router_with_voices_in(
            dir,
            std::env::temp_dir().join(format!("mecha-serve-test-lib-{}", uuid::Uuid::new_v4())),
        )
    }

    /// As [`test_router_with_voices`], with the library — where the voice
    /// locks live — at a directory the test can read.
    fn test_router_with_voices_in(dir: &std::path::Path, lib: std::path::PathBuf) -> Router {
        router(
            WebState {
                board: Default::default(),
                owner_login: Arc::new("owner@example.com".into()),
                chat: None,
                offer_target: None,
                voices_dir: Some(Arc::new(dir.to_path_buf())),
                stt_url: Arc::new(mecha_core::config::VoiceConfig::DEFAULT_STT_URL.to_string()),
                library: library::state_for_tests(lib),
                features_at_start: Arc::default(),
                gate: Arc::default(),
                review: Arc::new(review::ReviewState {
                    outbox_root: std::env::temp_dir().join("mecha-serve-test-outbox"),
                    sessions_dir: None,
                }),
            },
            None,
        )
    }

    /// A router with a built app behind it: an entry document and one
    /// content-hashed asset, which is the whole shape the cache rule is
    /// about.
    fn test_router_with_assets(dir: &std::path::Path) -> Router {
        std::fs::create_dir_all(dir.join("assets")).unwrap();
        std::fs::write(
            dir.join("index.html"),
            "<!doctype html><script src=/assets/index-abc123.js></script>",
        )
        .unwrap();
        std::fs::write(dir.join("assets/index-abc123.js"), "console.log(1)").unwrap();
        router(
            WebState {
                board: Default::default(),
                owner_login: Arc::new("owner@example.com".into()),
                chat: None,
                offer_target: None,
                voices_dir: None,
                stt_url: Arc::new(mecha_core::config::VoiceConfig::DEFAULT_STT_URL.to_string()),
                library: library::state_for_tests(
                    std::env::temp_dir()
                        .join(format!("mecha-serve-test-lib-{}", uuid::Uuid::new_v4())),
                ),
                features_at_start: Arc::default(),
                gate: Arc::default(),
                review: Arc::new(review::ReviewState {
                    outbox_root: std::env::temp_dir().join("mecha-serve-test-outbox"),
                    sessions_dir: None,
                }),
            },
            Some(dir),
        )
    }

    async fn cache_control_of(router: Router, uri: &str) -> Option<String> {
        let response = router
            .oneshot(
                Request::builder()
                    .uri(uri)
                    .header("Tailscale-User-Login", "owner@example.com")
                    .header("x-mecha-request", "1")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        response
            .headers()
            .get("cache-control")
            .map(|v| v.to_str().unwrap().to_string())
    }

    /// The entry document must revalidate and the hashed assets must not.
    ///
    /// The bug this pins: served with no `Cache-Control` at all, `index.html`
    /// is heuristically cacheable, and a browser reusing it renders the
    /// *previous* build — correctly, and missing whatever shipped since.
    /// Found on the owner's phone on 2026-08-29, minutes after a deploy, as
    /// a feature that had "gone".
    #[tokio::test]
    async fn the_entry_document_revalidates_and_the_hashed_assets_do_not() {
        let dir = std::env::temp_dir().join(format!("mecha-cache-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let router = test_router_with_assets(&dir);

        assert_eq!(
            cache_control_of(router.clone(), "/").await.as_deref(),
            Some("no-cache"),
            "the entry document names hashed files the next deploy deletes"
        );
        // The same document by its own name. A hash route (`/#graph`) never
        // reaches the server as anything but `/`, which is the case that
        // matters here; there is no SPA fallback on this router, so an
        // unknown path is a 404 from `ServeDir` rather than the document.
        assert_eq!(
            cache_control_of(router.clone(), "/index.html")
                .await
                .as_deref(),
            Some("no-cache")
        );
        assert_eq!(
            cache_control_of(router.clone(), "/assets/index-abc123.js")
                .await
                .as_deref(),
            Some("private, max-age=31536000, immutable"),
            "a content-hashed name cannot go stale"
        );
        // The API is not a static file and this layer must not invent a
        // freshness policy for it.
        assert_eq!(cache_control_of(router, "/api/ping").await, None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A response that is not the file must carry no freshness policy at
    /// all — and the 404 is the one that matters.
    ///
    /// This layer is the outermost, so it sees the owner guard's 403 and
    /// `ServeDir`'s 404 too. An explicit `max-age` makes any status storable
    /// (RFC 9111 §3) and `immutable` suppresses revalidation even on a manual
    /// reload, so a 404 labelled that way pins a broken app for a year that
    /// no later deploy can clear. The other half of this change is what opens
    /// the window: once the document always revalidates, a load landing
    /// mid-`rsync` asks for a bundle that has not been written yet.
    #[tokio::test]
    async fn a_refusal_or_a_missing_bundle_is_never_labelled_immutable() {
        let dir = std::env::temp_dir().join(format!("mecha-cache-miss-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let router = test_router_with_assets(&dir);

        // Mid-rsync: the document is new, this bundle has not landed yet.
        assert_eq!(
            cache_control_of(router.clone(), "/assets/index-not-yet.js").await,
            None,
            "a 404 cached for a year is this bug with a longer fuse"
        );

        // And the owner guard's refusal, which is not a file either.
        let refused = router
            .oneshot(
                Request::builder()
                    .uri("/assets/index-abc123.js")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(refused.status(), StatusCode::FORBIDDEN);
        assert_eq!(
            refused.headers().get("cache-control"),
            None,
            "a 403 must not be cached as though it were the bundle"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The header has to survive the revalidation it asks for. A `304` that
    /// answered without it would leave the next cache lookup exactly where
    /// this fix started.
    #[tokio::test]
    async fn a_revalidated_entry_document_still_carries_the_header() {
        let dir = std::env::temp_dir().join(format!("mecha-cache-304-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let router = test_router_with_assets(&dir);

        let first = router
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/")
                    .header("Tailscale-User-Login", "owner@example.com")
                    .header("x-mecha-request", "1")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let last_modified = first
            .headers()
            .get("last-modified")
            .expect("ServeDir dates what it serves")
            .clone();

        let again = router
            .oneshot(
                Request::builder()
                    .uri("/")
                    .header("Tailscale-User-Login", "owner@example.com")
                    .header("x-mecha-request", "1")
                    .header("If-Modified-Since", last_modified)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            again.status(),
            StatusCode::NOT_MODIFIED,
            "the no-cache round trip must cost no bytes"
        );
        assert_eq!(
            again.headers().get("cache-control").unwrap(),
            "no-cache",
            "a 304 that drops the header undoes the fix on the next lookup"
        );
        // Under tower-http 0.7 a `304` names what it confirmed whichever
        // precondition header asked — by date here, by tag in the test below
        // — so the browser can refresh both validators on the entry it holds
        // (RFC 9110 §15.4.5). Under 0.6 this `304` was bare.
        assert!(
            again.headers().get("etag").is_some(),
            "a 304 to If-Modified-Since carries the ETag validator"
        );
        assert!(
            again.headers().get("last-modified").is_some(),
            "a 304 to If-Modified-Since carries the Last-Modified validator"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The entry document revalidates by `ETag` as well as by date, and the
    /// `304` names what it confirmed.
    ///
    /// This is what tower-http 0.7 added to `ServeDir` (strong `ETag`s from
    /// size and mtime, `If-None-Match` per RFC 9110 §13.1.2) and what the
    /// `no-cache` half of `cache_headers` now rides on: a browser holding the
    /// document sends the tag back, and a `304` that carries no validators
    /// would leave it unable to update the entry it just confirmed (RFC 9110
    /// §15.4.5). Under 0.6 the response had no `ETag` at all and the `304`
    /// was bare — this test fails there at the first `expect`.
    #[tokio::test]
    async fn a_revalidation_by_etag_answers_304_with_both_validators() {
        let dir = std::env::temp_dir().join(format!("mecha-cache-etag-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let router = test_router_with_assets(&dir);

        let first = router
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/")
                    .header("Tailscale-User-Login", "owner@example.com")
                    .header("x-mecha-request", "1")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(first.status(), StatusCode::OK);
        let etag = first
            .headers()
            .get("etag")
            .expect("ServeDir tags what it serves")
            .clone();
        assert!(
            !etag.as_bytes().starts_with(b"W/"),
            "a weak tag would not satisfy If-Match or a byte-range resume"
        );
        let last_modified = first
            .headers()
            .get("last-modified")
            .expect("ServeDir dates what it serves")
            .clone();

        let again = router
            .oneshot(
                Request::builder()
                    .uri("/")
                    .header("Tailscale-User-Login", "owner@example.com")
                    .header("x-mecha-request", "1")
                    .header("If-None-Match", etag.clone())
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            again.status(),
            StatusCode::NOT_MODIFIED,
            "a matching tag must cost no bytes"
        );
        assert_eq!(
            again.headers().get("etag"),
            Some(&etag),
            "the 304 must name the tag it confirmed"
        );
        assert_eq!(
            again.headers().get("last-modified"),
            Some(&last_modified),
            "the 304 must carry the date it confirmed"
        );
        assert_eq!(
            again.headers().get("cache-control").unwrap(),
            "no-cache",
            "our own header still rides on the tag-validated 304"
        );

        // The other half of the guarantee, and the one that protects against
        // the 2026-08-29 incident: a *stale* tag must get the new document,
        // not a 304 with false confidence. The tag is `"<secs>.<nanos>-<size>"`,
        // so a rewrite of a different length changes it whatever the clock
        // granularity — no sleep, no flake. (`test_router_with_assets` writes
        // the fixture, so the rewrite comes after it.)
        let router = test_router_with_assets(&dir);
        std::fs::write(
            dir.join("index.html"),
            "<!doctype html><script src=/assets/index-def456.js></script><!-- changed -->",
        )
        .unwrap();
        let changed = router
            .oneshot(
                Request::builder()
                    .uri("/")
                    .header("Tailscale-User-Login", "owner@example.com")
                    .header("x-mecha-request", "1")
                    .header("If-None-Match", etag.clone())
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            changed.status(),
            StatusCode::OK,
            "a stale tag must fetch the changed document, not confirm the old one"
        );
        let new_tag = changed
            .headers()
            .get("etag")
            .expect("the changed document is tagged too")
            .clone();
        assert_ne!(new_tag, etag, "a changed document carries a different tag");
        let _ = std::fs::remove_dir_all(&dir);
    }

    pub(super) fn tiny_wav(rate: u32, seconds: f64) -> Vec<u8> {
        let byte_rate = rate * 2;
        let data_len = (f64::from(byte_rate) * seconds) as u32;
        let mut b = Vec::new();
        b.extend_from_slice(b"RIFF");
        b.extend_from_slice(&(36 + data_len).to_le_bytes());
        b.extend_from_slice(b"WAVEfmt ");
        b.extend_from_slice(&16u32.to_le_bytes());
        b.extend_from_slice(&1u16.to_le_bytes());
        b.extend_from_slice(&1u16.to_le_bytes());
        b.extend_from_slice(&rate.to_le_bytes());
        b.extend_from_slice(&byte_rate.to_le_bytes());
        b.extend_from_slice(&2u16.to_le_bytes());
        b.extend_from_slice(&16u16.to_le_bytes());
        b.extend_from_slice(b"data");
        b.extend_from_slice(&data_len.to_le_bytes());
        b.resize(b.len() + data_len as usize, 0);
        b
    }

    #[tokio::test]
    async fn a_valid_charter_save_lands_and_a_refused_one_leaves_the_old_bytes() {
        // The accepting half, previously untested "because the handler
        // writes to the developer's real home" — which `$MECHA_HOME` (the
        // env-locked guard) makes a non-reason. The property most worth
        // pinning is the second half: a refused save must leave the charter
        // that was already on disk byte-for-byte intact, because the module
        // doc's whole claim is that a refusal is a refusal to write.
        let home = crate::testenv::HomeGuard::new("serve-charter");
        let good = "[[line]]\nid = \"first\"\ntext = \"tell the truth early\"\n";
        let save = |raw: &str| {
            let body = serde_json::json!({ "raw": raw }).to_string();
            test_router().oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/settings/charter")
                    .header("Tailscale-User-Login", "owner@example.com")
                    .header("x-mecha-request", "1")
                    .header("content-type", "application/json")
                    .body(Body::from(body))
                    .unwrap(),
            )
        };
        let ok = save(good).await.unwrap();
        assert_eq!(ok.status(), StatusCode::OK);
        let on_disk = home.dir.join("charter.toml");
        assert_eq!(std::fs::read_to_string(&on_disk).unwrap(), good);

        let refused = save(
            "[[line]]\nid = \"first\"\ntext = \"a\"\n[[line]]\nid = \"first\"\ntext = \"b\"\n",
        )
        .await
        .unwrap();
        assert_eq!(refused.status(), StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(
            std::fs::read_to_string(&on_disk).unwrap(),
            good,
            "a refused save must leave the old charter byte-for-byte intact"
        );
    }

    /// The owner's edit from the calendar page, end to end through the
    /// router with a stand-in `mecha-mail`: the request reaches the child on
    /// its stdin with the server's zone, the cached month is dropped, the
    /// edit is recorded without the title, and a refusal changes nothing.
    #[tokio::test]
    async fn an_owner_edit_reaches_the_child_drops_the_cache_and_is_recorded() {
        use std::os::unix::fs::PermissionsExt;
        let home = crate::testenv::HomeGuard::new("serve-calendar-edit");
        struct Unpin;
        impl Drop for Unpin {
            fn drop(&mut self) {
                *super::factory::TEST_BIN_DIR.lock().unwrap() = None;
                super::calendar::forget_all();
            }
        }
        let _unpin = Unpin;
        super::calendar::forget_all();

        let bin = home.dir.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let calls = home.dir.join("calls");
        let stdin = home.dir.join("stdin");
        let path = bin.join("mecha-mail");
        std::fs::write(
            &path,
            format!(
                "#!/bin/sh\necho \"$1\" >> {calls}\n\
                 if [ \"$1\" = event ]; then\n\
                   cat > {stdin}\n\
                   if grep -q refuse-me {stdin}; then echo 'Error: the provider said no' >&2; exit 1; fi\n\
                   echo '{{\"op\":\"create\",\"event\":{{\"event_id\":\"n1\"}}}}'\n\
                 else\n\
                   echo '{{\"accounts\":[{{\"account\":\"work\",\"calendars\":[{{\"id\":\"c\",\"name\":\"Work\",\"events\":[]}}]}}]}}'\n\
                 fi\n",
                calls = calls.display(),
                stdin = stdin.display(),
            ),
        )
        .unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        *super::factory::TEST_BIN_DIR.lock().unwrap() = Some(bin.clone());

        let ask = |req: axum::http::request::Builder, body: Body| async move {
            let res = test_router()
                .oneshot(
                    req.header("Tailscale-User-Login", "owner@example.com")
                        .header("x-mecha-request", "1")
                        .header("content-type", "application/json")
                        .body(body)
                        .unwrap(),
                )
                .await
                .unwrap();
            let status = res.status();
            let bytes = axum::body::to_bytes(res.into_body(), 1 << 20)
                .await
                .unwrap();
            (status, String::from_utf8_lossy(&bytes).into_owned())
        };
        let month = || {
            ask(
                Request::builder().uri("/api/calendar/events?month=2031-05"),
                Body::empty(),
            )
        };
        let edit = |title: &'static str| {
            ask(
                Request::builder().method("POST").uri("/api/calendar/event"),
                Body::from(format!(
                    r#"{{"op":"create","account":"work","calendar_id":"c","title":"{title}","timezone":"Pacific/Auckland"}}"#
                )),
            )
        };
        let json = |text: &str| serde_json::from_str::<serde_json::Value>(text).unwrap();
        let count = |verb: &str| {
            std::fs::read_to_string(&calls)
                .unwrap_or_default()
                .lines()
                .filter(|l| *l == verb)
                .count()
        };
        let log = home.dir.join("calendar-edits.jsonl");

        month().await;
        month().await;
        assert_eq!(count("events"), 1, "the second read is the cache's");

        // A refusal is the child's own words, and nothing else happens.
        let (status, text) = edit("refuse-me").await;
        assert_eq!(status, StatusCode::BAD_GATEWAY, "{text}");
        assert!(text.contains("the provider said no"), "{text}");
        assert!(!log.exists());
        month().await;
        assert_eq!(count("events"), 1, "a refused edit keeps the cache");

        let (status, text) = edit("Lunch").await;
        assert_eq!(status, StatusCode::OK, "{text}");
        assert_eq!(json(&text)["event"]["event_id"], "n1");
        assert!(json(&text).get("record_error").is_none(), "{text}");
        // The child was told the server's zone, not the page's.
        let sent = json(&std::fs::read_to_string(&stdin).unwrap());
        assert_eq!(sent["timezone"], "UTC");
        assert_eq!(sent["title"], "Lunch");
        // The month is read again, and the edit is on record with no title.
        month().await;
        assert_eq!(count("events"), 2);
        let kept = std::fs::read_to_string(&log).unwrap();
        assert_eq!(kept.lines().count(), 1);
        assert!(
            kept.contains("\"event_id\":\"n1\"") && !kept.contains("Lunch"),
            "{kept}"
        );

        // Not the owner's door without the owner: no header, no write.
        let res = test_router()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/calendar/event")
                    .header("content-type", "application/json")
                    .body(Body::from("{}"))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert!(!res.status().is_success());
        assert_eq!(
            count("event"),
            2,
            "the stand-in that counts saw no third call"
        );

        // A `mecha-mail` from before the verb says so as clap does; the
        // page is told what it is and what to do.
        std::fs::write(
            &path,
            "#!/bin/sh\ncat > /dev/null\necho \"error: unrecognized subcommand 'event'\" >&2\necho >&2\n\
             echo 'Usage: mecha-mail [COMMAND]' >&2\necho >&2\n\
             echo \"For more information, try '--help'.\" >&2\nexit 2\n",
        )
        .unwrap();
        let (status, text) = edit("Lunch").await;
        assert_eq!(status, StatusCode::BAD_GATEWAY, "{text}");
        assert!(text.contains("same build"), "{text}");
        assert_eq!(std::fs::read_to_string(&log).unwrap().lines().count(), 1);
    }

    /// The owner's choice about a calendar, end to end through the router
    /// over a stand-in `mecha-mail` that records its arguments: a hidden
    /// calendar is still read and its month still the cache's; an excluded
    /// one drops the cached month, and the next read names it to `--skip`.
    #[tokio::test]
    async fn an_excluded_calendar_is_not_asked_for_and_a_hidden_one_is() {
        use std::os::unix::fs::PermissionsExt;
        let home = crate::testenv::HomeGuard::new("serve-calendar-choice");
        struct Unpin;
        impl Drop for Unpin {
            fn drop(&mut self) {
                *super::factory::TEST_BIN_DIR.lock().unwrap() = None;
                super::calendar::forget_all();
            }
        }
        let _unpin = Unpin;
        super::calendar::forget_all();

        let bin = home.dir.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let calls = home.dir.join("calls");
        let path = bin.join("mecha-mail");
        std::fs::write(
            &path,
            format!(
                "#!/bin/sh\necho \"$@\" >> {calls}\n\
                 echo '{{\"accounts\":[{{\"account\":\"work\",\"calendars\":[{{\"id\":\"c\",\"name\":\"Work\",\"events\":[]}}]}}]}}'\n",
                calls = calls.display(),
            ),
        )
        .unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        *super::factory::TEST_BIN_DIR.lock().unwrap() = Some(bin.clone());

        let ask = |req: axum::http::request::Builder, body: Body| async move {
            let res = test_router()
                .oneshot(
                    req.header("Tailscale-User-Login", "owner@example.com")
                        .header("x-mecha-request", "1")
                        .header("content-type", "application/json")
                        .body(body)
                        .unwrap(),
                )
                .await
                .unwrap();
            let status = res.status();
            let bytes = axum::body::to_bytes(res.into_body(), 1 << 20)
                .await
                .unwrap();
            (status, String::from_utf8_lossy(&bytes).into_owned())
        };
        let month = || {
            ask(
                Request::builder().uri("/api/calendar/events?month=2031-05"),
                Body::empty(),
            )
        };
        let choose = |state: &'static str| {
            ask(
                Request::builder()
                    .method("POST")
                    .uri("/api/calendar/choice"),
                Body::from(format!(
                    r#"{{"account":"work","id":"c","state":"{state}"}}"#
                )),
            )
        };
        let json = |text: &str| serde_json::from_str::<serde_json::Value>(text).unwrap();
        let lines = || {
            std::fs::read_to_string(&calls)
                .unwrap_or_default()
                .lines()
                .map(str::to_string)
                .collect::<Vec<_>>()
        };

        // Nothing chosen: one read, no `--skip`, and an empty list said.
        let (status, text) = month().await;
        assert_eq!(status, StatusCode::OK, "{text}");
        assert_eq!(json(&text)["choices"], serde_json::json!([]));
        assert_eq!(lines().len(), 1);
        assert!(!lines()[0].contains("--skip"), "{:?}", lines());

        // Hidden: kept and said with the month, which is still the cache's.
        let (status, text) = choose("hidden").await;
        assert_eq!(status, StatusCode::OK, "{text}");
        let (_, text) = month().await;
        assert_eq!(json(&text)["choices"][0]["state"], "hidden");
        assert_eq!(lines().len(), 1, "a hidden calendar costs no read");

        // Excluded: the cached month is dropped, and the read that follows
        // names the calendar to leave alone.
        let (status, text) = choose("excluded").await;
        assert_eq!(status, StatusCode::OK, "{text}");
        let (_, text) = month().await;
        assert_eq!(json(&text)["choices"][0]["state"], "excluded");
        assert_eq!(lines().len(), 2);
        assert!(lines()[1].ends_with("--skip work c"), "{:?}", lines());

        // Shown again: read again, with nothing skipped and nothing listed.
        let (status, _) = choose("shown").await;
        assert_eq!(status, StatusCode::OK);
        let (_, text) = month().await;
        assert_eq!(json(&text)["choices"], serde_json::json!([]));
        assert_eq!(lines().len(), 3);
        assert!(!lines()[2].contains("--skip"), "{:?}", lines());

        // A word that is not a choice is refused and nothing is written.
        let (status, _) = choose("dimmed").await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        // Choices that cannot be read are said, and every calendar is read.
        std::fs::write(home.dir.join("calendar-choices.json"), "{ not a list").unwrap();
        super::calendar::forget_all();
        let (_, text) = month().await;
        let unread = json(&text);
        assert!(unread.get("choices").is_none(), "{unread:#}");
        assert!(unread["choices_error"].as_str().is_some(), "{unread:#}");
        assert!(!lines().last().unwrap().contains("--skip"));
        // And are not written over by a tap.
        let (status, text) = choose("hidden").await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{text}");
        assert_eq!(
            std::fs::read_to_string(home.dir.join("calendar-choices.json")).unwrap(),
            "{ not a list"
        );

        // A `mecha-mail` from before `--skip` refuses the whole command
        // line as clap does, its last line a pointer to `--help`. The read
        // is asked again without the flag, so the page has its calendar
        // list to take the exclusion back from, and is told what happened
        // and what to do, not that pointer. Said every time: not cached.
        std::fs::remove_file(home.dir.join("calendar-choices.json")).unwrap();
        let (status, _) = choose("excluded").await;
        assert_eq!(status, StatusCode::OK);
        let old = |answer: &str| {
            format!(
                "#!/bin/sh\necho \"$@\" >> {calls}\n\
                 case \"$*\" in *--skip*)\n\
                 echo \"error: unexpected argument '--skip' found\" >&2\necho >&2\n\
                 echo 'Usage: mecha-mail events --from <FROM> --to <TO>' >&2\necho >&2\n\
                 echo \"For more information, try '--help'.\" >&2\nexit 2;;\nesac\n{answer}\n",
                calls = calls.display(),
            )
        };
        std::fs::write(
            &path,
            old(r#"echo '{"accounts":[{"account":"work","calendars":[{"id":"c","name":"Work","events":[]}]}]}'"#),
        )
        .unwrap();
        for _ in 0..2 {
            let before = lines().len();
            let (status, text) = month().await;
            assert_eq!(status, StatusCode::OK, "{text}");
            let body = json(&text);
            assert!(
                body["skip_error"].as_str().unwrap().contains("same build"),
                "{body:#}"
            );
            assert_eq!(body["accounts"][0]["calendars"][0]["id"], "c");
            assert_eq!(body["choices"][0]["state"], "excluded");
            let asked = lines();
            assert_eq!(asked.len(), before + 2, "{asked:?}");
            assert!(asked[before].contains("--skip"));
            assert!(!asked[before + 1].contains("--skip"));
        }
        // A read that fails without the flag too is the refusal it was.
        std::fs::write(&path, old("echo 'the provider is down' >&2\nexit 1")).unwrap();
        let (status, text) = month().await;
        assert_eq!(status, StatusCode::BAD_GATEWAY, "{text}");
        assert!(text.contains("same build"), "{text}");
        // A field no argument can carry is refused on the way in, as on
        // the way back out.
        let (status, _) = ask(
            Request::builder()
                .method("POST")
                .uri("/api/calendar/choice"),
            Body::from(r#"{"account":"a\u0000b","id":"c","state":"hidden"}"#),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }

    /// The calendar page's read, end to end through the router over a
    /// stand-in `mecha-mail`: the second ask is the cache's, a refresh reads
    /// again, and a refresh that fails answers with what was last read and
    /// says why — never an empty month, and never a 502 while there is
    /// something to show.
    #[tokio::test]
    async fn a_calendar_month_is_cached_refreshed_and_kept_past_a_failed_read() {
        use std::os::unix::fs::PermissionsExt;
        let home = crate::testenv::HomeGuard::new("serve-calendar");
        struct Unpin;
        impl Drop for Unpin {
            fn drop(&mut self) {
                *super::factory::TEST_BIN_DIR.lock().unwrap() = None;
                super::calendar::forget_all();
            }
        }
        let _unpin = Unpin;
        super::calendar::forget_all();

        let bin = home.dir.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let calls = home.dir.join("calls");
        let fail = home.dir.join("fail");
        let path = bin.join("mecha-mail");
        std::fs::write(
            &path,
            format!(
                "#!/bin/sh\necho \"$@\" >> {calls}\n\
                 if [ -e {fail} ]; then echo 'Error: the provider is down' >&2; exit 1; fi\n\
                 echo '{{\"accounts\":[{{\"account\":\"work\",\"calendars\":[{{\"id\":\"c\",\"name\":\"Work\",\"is_primary\":true,\"can_edit\":true,\"events\":[{{\"event_id\":\"e1\"}}]}}]}}]}}'\n",
                calls = calls.display(),
                fail = fail.display(),
            ),
        )
        .unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        *super::factory::TEST_BIN_DIR.lock().unwrap() = Some(bin.clone());

        let get = |query: &'static str| async move {
            let res = test_router()
                .oneshot(
                    Request::builder()
                        .uri(format!("/api/calendar/events?{query}"))
                        .header("Tailscale-User-Login", "owner@example.com")
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            let status = res.status();
            let bytes = axum::body::to_bytes(res.into_body(), 1 << 20)
                .await
                .unwrap();
            (status, String::from_utf8_lossy(&bytes).into_owned())
        };
        let json = |text: &str| serde_json::from_str::<serde_json::Value>(text).unwrap();
        let asked = || {
            std::fs::read_to_string(&calls)
                .map(|s| s.lines().count())
                .unwrap_or(0)
        };

        // The first ask reads live, in the home's zone (none set: UTC), over
        // the month padded a week each side.
        let (status, text) = get("month=2031-05").await;
        assert_eq!(status, StatusCode::OK, "{text}");
        let first = json(&text);
        assert_eq!(first["zone"], "UTC");
        assert_eq!(first["time_min"], "2031-04-24T00:00:00Z");
        assert_eq!(first["time_max"], "2031-06-08T00:00:00Z");
        assert_eq!(
            first["accounts"][0]["calendars"][0]["events"][0]["event_id"],
            "e1"
        );
        assert_eq!(asked(), 1);
        assert_eq!(
            std::fs::read_to_string(&calls).unwrap().trim(),
            "events --from 2031-04-24T00:00:00Z --to 2031-06-08T00:00:00Z"
        );

        // The second is the cache's: same read, no child.
        let (_, text) = get("month=2031-05").await;
        assert_eq!(json(&text)["read_at"], first["read_at"]);
        assert_eq!(asked(), 1);

        // A refresh right behind a read is answered by that read…
        get("month=2031-05&refresh=1").await;
        assert_eq!(asked(), 1);
        // …and one a minute on reads again.
        super::calendar::age_all(60);
        let (status, _) = get("month=2031-05&refresh=1").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(asked(), 2);

        // The provider goes down. The refresh says so and keeps the month.
        std::fs::write(&fail, "").unwrap();
        super::calendar::age_all(60);
        let (status, text) = get("month=2031-05&refresh=1").await;
        assert_eq!(status, StatusCode::OK, "{text}");
        let kept = json(&text);
        assert_eq!(kept["refresh_error"], "the provider is down");
        assert_eq!(
            kept["accounts"][0]["calendars"][0]["events"][0]["event_id"],
            "e1"
        );
        assert_eq!(asked(), 3);

        // A month never read has nothing to keep: that is a 502, with the
        // child's own words.
        let (status, text) = get("month=2031-06").await;
        assert_eq!(status, StatusCode::BAD_GATEWAY);
        assert!(text.contains("the provider is down"), "{text}");

        // And a month not written as one is refused before any child runs.
        let before = asked();
        let (status, _) = get("month=2031-6").await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(asked(), before);
    }

    /// Settings → Skills, end to end through the router over a scratch home:
    /// a draft is listed and read, installs only against the digest its page
    /// read, and a saved edit that the loader would refuse writes nothing.
    #[tokio::test]
    async fn a_skill_draft_installs_on_the_owners_request_and_an_edit_is_validated_first() {
        let home = crate::testenv::HomeGuard::new("serve-skills");
        let md = |name: &str, description: &str| {
            format!(
                "---\nname: {name}\ndescription: {description}\n---\n# Steps\n\nWrite the notes.\n"
            )
        };
        let draft = home.dir.join("skill-drafts/weekly-notes");
        std::fs::create_dir_all(draft.join("references")).unwrap();
        let text = md("weekly-notes", "Write the week's notes.");
        std::fs::write(draft.join("SKILL.md"), &text).unwrap();
        std::fs::write(draft.join("references/style.md"), "Short sentences.\n").unwrap();

        let ask = |method: &'static str, uri: &'static str, body: Option<serde_json::Value>| async move {
            let mut req = Request::builder()
                .method(method)
                .uri(uri)
                .header("Tailscale-User-Login", "owner@example.com")
                .header("x-mecha-request", "1");
            if body.is_some() {
                req = req.header("content-type", "application/json");
            }
            let body = body.map_or_else(Body::empty, |b| Body::from(b.to_string()));
            let response = test_router()
                .oneshot(req.body(body).unwrap())
                .await
                .unwrap();
            let status = response.status();
            let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
                .await
                .unwrap();
            let text = String::from_utf8_lossy(&bytes).into_owned();
            let json = serde_json::from_str::<serde_json::Value>(&text).unwrap_or_default();
            (status, json, text)
        };

        // Listed as a draft; the store is empty, because nothing loads from
        // the drafts folder.
        let (status, list, _) = ask("GET", "/api/settings/skills", None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(list["skills"], serde_json::json!([]));
        assert_eq!(list["drafts"][0]["name"], "weekly-notes");
        assert_eq!(list["drafts"][0]["problem"], serde_json::Value::Null);

        let (status, shown, _) = ask(
            "GET",
            "/api/settings/skills/drafts/show?name=weekly-notes",
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(shown["raw"], text);
        assert_eq!(shown["files"][0]["path"], "references/style.md");
        assert_eq!(shown["files"][0]["text"], "Short sentences.\n");
        let digest = shown["digest"].as_str().unwrap().to_string();

        // A yes to something other than what the page read is refused.
        let (status, _, _) = ask(
            "POST",
            "/api/settings/skills/drafts/install",
            Some(serde_json::json!({ "name": "weekly-notes", "base": "stale" })),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert!(!home.dir.join("skills/weekly-notes").exists());

        let (status, done, _) = ask(
            "POST",
            "/api/settings/skills/drafts/install",
            Some(serde_json::json!({ "name": "weekly-notes", "base": digest })),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(done["installed"], "weekly-notes");
        assert_eq!(done["state"]["skills"][0]["name"], "weekly-notes");
        assert_eq!(done["state"]["skills"][0]["carried"], true);
        assert_eq!(
            done["state"]["skills"][0]["files"][0]["path"],
            "references/style.md"
        );
        assert_eq!(done["state"]["drafts"], serde_json::json!([]));
        let installed = home.dir.join("skills/weekly-notes/SKILL.md");
        assert_eq!(std::fs::read_to_string(&installed).unwrap(), text);
        assert!(!draft.exists(), "the draft is removed once installed");

        // The editor reads the raw file, and a save is validated first.
        let (status, read, _) =
            ask("GET", "/api/settings/skills/show?name=weekly-notes", None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(read["raw"], text);
        let edited = md("weekly-notes", "Write the week's notes on Friday.");
        let (status, saved, _) = ask(
            "POST",
            "/api/settings/skills/save",
            Some(serde_json::json!({
                "name": "weekly-notes", "raw": edited, "base": read["digest"],
            })),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            saved["state"]["skills"][0]["description"],
            "Write the week's notes on Friday."
        );
        assert_eq!(std::fs::read_to_string(&installed).unwrap(), edited);

        // Refused saves: the parser's own sentence comes back, and the file
        // on disk is byte-for-byte what it was.
        let now = saved["digest"].clone();
        for raw in [
            "no frontmatter at all".to_string(),
            md("monthly-notes", "renamed in the frontmatter"),
        ] {
            let (status, _, why) = ask(
                "POST",
                "/api/settings/skills/save",
                Some(serde_json::json!({ "name": "weekly-notes", "raw": raw, "base": now })),
            )
            .await;
            assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{why}");
            assert!(!why.trim().is_empty());
            assert_eq!(std::fs::read_to_string(&installed).unwrap(), edited);
        }

        // A save with no digest is refused and writes nothing, valid or not.
        let (status, _, why) = ask(
            "POST",
            "/api/settings/skills/save",
            Some(serde_json::json!({
                "name": "weekly-notes",
                "raw": md("weekly-notes", "sent with no base"),
            })),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{why}");
        assert_eq!(std::fs::read_to_string(&installed).unwrap(), edited);

        // A name is one path component or it is refused before any lookup.
        let (status, _, _) = ask(
            "POST",
            "/api/settings/skills/save",
            Some(serde_json::json!({ "name": "../skill-drafts/x", "raw": edited, "base": now })),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        let (status, _, _) = ask(
            "GET",
            "/api/settings/skills/show?name=..%2F..%2Fcharter",
            None,
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);

        // A second draft of the same name cannot replace the installed one,
        // and a discard deletes it.
        std::fs::create_dir_all(&draft).unwrap();
        std::fs::write(draft.join("SKILL.md"), md("weekly-notes", "another")).unwrap();
        let (_, again, _) = ask(
            "GET",
            "/api/settings/skills/drafts/show?name=weekly-notes",
            None,
        )
        .await;
        let (status, _, _) = ask(
            "POST",
            "/api/settings/skills/drafts/install",
            Some(serde_json::json!({ "name": "weekly-notes", "base": again["digest"] })),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(std::fs::read_to_string(&installed).unwrap(), edited);
        let (status, gone, _) = ask(
            "POST",
            "/api/settings/skills/drafts/discard",
            Some(serde_json::json!({ "name": "weekly-notes" })),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(gone["state"]["drafts"], serde_json::json!([]));
        assert!(!draft.exists());
        assert!(installed.exists(), "a discard touches the draft alone");
    }

    /// A skill that does not load is listed by its directory with the
    /// loader's reason, and one `[skills] disabled` withholds is listed as
    /// withheld: neither is dropped.
    #[tokio::test]
    async fn the_skills_list_keeps_what_did_not_load_and_what_is_withheld() {
        let home = crate::testenv::HomeGuard::new("serve-skills-list");
        std::fs::write(
            home.dir.join("config.toml"),
            "[skills]\ndisabled = [\"daily-notes\"]\n",
        )
        .unwrap();
        for (dir, text) in [
            (
                "weekly-notes",
                "---\nname: weekly-notes\ndescription: Write the week's notes.\ntriggers: [notes]\n\
                 tools: [fs_read]\nneeds:\n  mode: ask\n  folders:\n    - path: ~/notes\n      access: write\n---\nbody\n",
            ),
            ("daily-notes", "---\nname: daily-notes\ndescription: d\n---\nbody\n"),
            ("broken-notes", "---\nname: broken-notes\n---\nbody\n"),
            // A folder whose name is not a skill name: it cannot load, and
            // it cannot be asked for by name either.
            ("Notes Folder", "---\nname: notes-folder\ndescription: d\n---\nbody\n"),
        ] {
            let at = home.dir.join("skills").join(dir);
            std::fs::create_dir_all(&at).unwrap();
            std::fs::write(at.join("SKILL.md"), text).unwrap();
        }
        let response = test_router()
            .oneshot(
                Request::builder()
                    .uri("/api/settings/skills")
                    .header("Tailscale-User-Login", "owner@example.com")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let list: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        let by = |name: &str| {
            list["skills"]
                .as_array()
                .unwrap()
                .iter()
                .find(|s| s["name"] == name)
                .unwrap_or_else(|| panic!("{name} missing from {list:#}"))
                .clone()
        };
        assert_eq!(by("weekly-notes")["carried"], true);
        assert_eq!(by("weekly-notes")["triggers"], serde_json::json!(["notes"]));
        assert_eq!(by("weekly-notes")["tools"], serde_json::json!(["fs_read"]));
        assert_eq!(
            by("weekly-notes")["needs"],
            serde_json::json!({
                "mode": "ask",
                "folders": [{ "path": "~/notes", "access": "write" }],
            })
        );
        assert_eq!(list["dir_error"], serde_json::Value::Null);
        assert_eq!(by("daily-notes")["carried"], false);
        assert_eq!(by("daily-notes")["tools"], serde_json::Value::Null);
        let failed = |name: &str| {
            list["errors"]
                .as_array()
                .unwrap()
                .iter()
                .find(|e| e["name"] == name)
                .unwrap_or_else(|| panic!("{name} missing from {list:#}"))
                .clone()
        };
        assert!(failed("broken-notes")["error"]
            .as_str()
            .unwrap()
            .contains("description"));
        assert_eq!(failed("broken-notes")["openable"], true);
        assert_eq!(failed("Notes Folder")["openable"], false);
    }

    /// Settings → Skills, the two acts added after the first: a skill
    /// created from text typed in the page, and a draft's `SKILL.md` edited
    /// before it is installed. Each is validated first and each refusal
    /// writes nothing.
    #[tokio::test]
    async fn a_skill_is_created_from_the_page_and_a_draft_is_edited_before_install() {
        let home = crate::testenv::HomeGuard::new("serve-skills-create");
        let md = |name: &str, description: &str| {
            format!(
                "---\nname: {name}\ndescription: {description}\n---\n# Steps\n\nWrite the notes.\n"
            )
        };
        let ask = |method: &'static str, uri: &'static str, body: Option<serde_json::Value>| async move {
            let mut req = Request::builder()
                .method(method)
                .uri(uri)
                .header("Tailscale-User-Login", "owner@example.com")
                .header("x-mecha-request", "1");
            if body.is_some() {
                req = req.header("content-type", "application/json");
            }
            let body = body.map_or_else(Body::empty, |b| Body::from(b.to_string()));
            let response = test_router()
                .oneshot(req.body(body).unwrap())
                .await
                .unwrap();
            let status = response.status();
            let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
                .await
                .unwrap();
            let text = String::from_utf8_lossy(&bytes).into_owned();
            let json = serde_json::from_str::<serde_json::Value>(&text).unwrap_or_default();
            (status, json, text)
        };
        let store = home.dir.join("skills");

        // The starter the page opens on is refused until its description is
        // the owner's own, and the refusal says why.
        let (_, list, _) = ask("GET", "/api/settings/skills", None).await;
        let placeholder = list["placeholder_description"]
            .as_str()
            .unwrap()
            .to_string();
        let (status, _, why) = ask(
            "POST",
            "/api/settings/skills/create",
            Some(serde_json::json!({
                "name": "weekly-notes", "text": md("weekly-notes", &placeholder),
            })),
        )
        .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{why}");
        assert!(why.contains("all a run sees"), "{why}");
        // Text that does not parse, another name in the frontmatter, and a
        // name that is a path: none of them leaves a directory.
        for (name, text, want) in [
            (
                "weekly-notes",
                "no frontmatter".to_string(),
                StatusCode::UNPROCESSABLE_ENTITY,
            ),
            (
                "weekly-notes",
                md("monthly-notes", "d"),
                StatusCode::UNPROCESSABLE_ENTITY,
            ),
            (
                "../charter",
                md("weekly-notes", "d"),
                StatusCode::BAD_REQUEST,
            ),
        ] {
            let (status, _, why) = ask(
                "POST",
                "/api/settings/skills/create",
                Some(serde_json::json!({ "name": name, "text": text })),
            )
            .await;
            assert_eq!(status, want, "{name}: {why}");
        }
        assert!(!store.exists(), "a refused create makes nothing");

        let text = md("weekly-notes", "Write the week's notes.");
        let (status, made, why) = ask(
            "POST",
            "/api/settings/skills/create",
            Some(serde_json::json!({ "name": "weekly-notes", "text": text })),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{why}");
        assert_eq!(made["created"], "weekly-notes");
        assert_eq!(made["state"]["skills"][0]["name"], "weekly-notes");
        let installed = store.join("weekly-notes/SKILL.md");
        assert_eq!(std::fs::read_to_string(&installed).unwrap(), text);
        // A second create of the name is refused and the first stands.
        let (status, _, _) = ask(
            "POST",
            "/api/settings/skills/create",
            Some(
                serde_json::json!({ "name": "weekly-notes", "text": md("weekly-notes", "again") }),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(std::fs::read_to_string(&installed).unwrap(), text);

        // A draft's SKILL.md is edited before it is installed.
        let draft = home.dir.join("skill-drafts/daily-notes");
        std::fs::create_dir_all(&draft).unwrap();
        let first = md("daily-notes", "as it arrived");
        std::fs::write(draft.join("SKILL.md"), &first).unwrap();
        let (_, shown, _) = ask(
            "GET",
            "/api/settings/skills/drafts/show?name=daily-notes",
            None,
        )
        .await;
        let read = shown["digest"].clone();
        let edited = md("daily-notes", "as the owner wants it");
        // No digest, a stale one, and text an install would refuse.
        for (body, want) in [
            (
                serde_json::json!({ "name": "daily-notes", "text": edited }),
                StatusCode::BAD_REQUEST,
            ),
            (
                serde_json::json!({ "name": "daily-notes", "text": edited, "base": "stale" }),
                StatusCode::CONFLICT,
            ),
            (
                serde_json::json!({ "name": "daily-notes", "text": "no frontmatter", "base": read }),
                StatusCode::UNPROCESSABLE_ENTITY,
            ),
        ] {
            let (status, _, why) =
                ask("POST", "/api/settings/skills/drafts/save", Some(body)).await;
            assert_eq!(status, want, "{why}");
            assert_eq!(
                std::fs::read_to_string(draft.join("SKILL.md")).unwrap(),
                first
            );
        }
        let (status, _, why) = ask(
            "POST",
            "/api/settings/skills/drafts/save",
            Some(serde_json::json!({ "name": "daily-notes", "text": edited, "base": read })),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{why}");
        assert_eq!(
            std::fs::read_to_string(draft.join("SKILL.md")).unwrap(),
            edited
        );
        assert!(
            !store.join("daily-notes").exists(),
            "a draft save installs nothing"
        );
        // The digest the page read before the edit no longer installs; the
        // one it reads after does, and what lands is the edited text.
        let (status, _, _) = ask(
            "POST",
            "/api/settings/skills/drafts/install",
            Some(serde_json::json!({ "name": "daily-notes", "base": read })),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT);
        let (_, again, _) = ask(
            "GET",
            "/api/settings/skills/drafts/show?name=daily-notes",
            None,
        )
        .await;
        assert_eq!(again["raw"], edited);
        let (status, _, why) = ask(
            "POST",
            "/api/settings/skills/drafts/install",
            Some(serde_json::json!({ "name": "daily-notes", "base": again["digest"] })),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{why}");
        assert_eq!(
            std::fs::read_to_string(store.join("daily-notes/SKILL.md")).unwrap(),
            edited
        );
    }

    /// The loader reads a store it cannot list as an empty one. The page's
    /// list says so instead, and a store that is not there yet stays quiet.
    #[tokio::test]
    async fn a_skill_store_that_cannot_be_listed_is_said_and_never_shown_as_empty() {
        let home = crate::testenv::HomeGuard::new("serve-skills-unreadable");
        let list = || async {
            let response = test_router()
                .oneshot(
                    Request::builder()
                        .uri("/api/settings/skills")
                        .header("Tailscale-User-Login", "owner@example.com")
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::OK);
            let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
                .await
                .unwrap();
            serde_json::from_slice::<serde_json::Value>(&bytes).unwrap()
        };
        // No store yet: no skills, and nothing wrong.
        let none = list().await;
        assert_eq!(none["skills"], serde_json::json!([]));
        assert_eq!(none["dir_error"], serde_json::Value::Null);
        // `[skills] dir` names something that is not a directory.
        let not_a_dir = home.dir.join("skilz");
        std::fs::write(&not_a_dir, "x").unwrap();
        std::fs::write(
            home.dir.join("config.toml"),
            format!("[skills]\ndir = {:?}\n", not_a_dir.display().to_string()),
        )
        .unwrap();
        let broken = list().await;
        assert_eq!(broken["skills"], serde_json::json!([]));
        assert!(
            broken["dir_error"]
                .as_str()
                .is_some_and(|why| why.contains("not a directory")),
            "{broken:#}"
        );
    }

    /// The Factory page's hours save, end to end through the router, over a
    /// scratch home and stand-in children — never the developer's own
    /// `factory-publish`, which pushes to a real box. The headline claim is
    /// the first: a save the push fails after still stands, and says so.
    #[tokio::test]
    async fn a_factory_hours_save_stands_past_its_push_and_refuses_what_it_should() {
        use std::os::unix::fs::PermissionsExt;
        let home = crate::testenv::HomeGuard::new("serve-factory");
        let types = home.dir.join("factory").join("types");
        std::fs::create_dir_all(&types).unwrap();
        let manifest = "# the owner's note\nid = \"book\"\nversion = 1\nkind = \"booking\"\n\
                        title = \"Book a meeting\"\n\n[availability]\n\
                        timezone = \"America/New_York\"\ndurations = [30]\n\n\
                        [[availability.windows]]\nday = \"tue\"\nstart = \"13:00\"\nend = \"17:00\"\n";
        let book = types.join("book.toml");
        std::fs::write(&book, manifest).unwrap();
        std::fs::write(
            types.join("letter.toml"),
            "id = \"letter\"\ntitle = \"A letter\"\n",
        )
        .unwrap();

        // Stand-ins: the factory checks and previews, and the push fails.
        let bin = home.dir.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let script = |name: &str, body: &str| {
            let path = bin.join(name);
            std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        };
        script(
            "factory-publish",
            r#"case "$1 $2" in
  "type check") exit 0 ;;
  "slots preview") echo '{"instrument":"book","timezone":"America/New_York","horizon_days":60,"busy_generated_at":"2026-11-02T00:00:00Z","busy_age_seconds":1,"last_pushed_at":"2026-11-02T00:00:00Z","held_slots":0,"slots":[]}' ;;
  "slots push")
    # `book` refuses before reading, as the real one does on an id mismatch;
    # `talk` reads its stdin to the end first, which only finishes if the
    # server closes the pipe — the normal save's path.
    if [ "$3" = "talk" ]; then n=$(wc -c); echo "Error: the box is down after $n bytes" >&2; exit 1; fi
    echo "Error: the box is down" >&2; exit 1 ;;
  *) echo "unexpected: $*" >&2; exit 9 ;;
esac"#,
        );
        // More busy time than a pipe holds (64 KiB on Linux), so the write to
        // the push's stdin always outlives a push that refuses without reading
        // it — as the real one does on an id mismatch. The refusal must still
        // reach the page, not "Broken pipe" (CI found this on #816's merge).
        script(
            "mecha-mail",
            r#"printf '{"generated_at":"2026-11-02T00:00:00Z","time_min":"2026-11-02T00:00:00Z","time_max":"2027-01-02T00:00:00Z","pad":"'
head -c 200000 /dev/zero | tr '\0' 'x'
printf '","busy":[]}\n'"#,
        );
        *super::factory::TEST_BIN_DIR.lock().unwrap() = Some(bin.clone());
        struct Unpin;
        impl Drop for Unpin {
            fn drop(&mut self) {
                *super::factory::TEST_BIN_DIR.lock().unwrap() = None;
            }
        }
        let _unpin = Unpin;

        let post = |body: serde_json::Value| {
            test_router().oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/factory/hours")
                    .header("Tailscale-User-Login", "owner@example.com")
                    .header("x-mecha-request", "1")
                    .header("content-type", "application/json")
                    .body(Body::from(body.to_string()))
                    .unwrap(),
            )
        };
        let hours = |end: &str| {
            serde_json::json!({
                "timezone": "America/New_York", "durations": [30], "buffer_minutes": 0,
                "min_notice_hours": 24, "horizon_days": 60, "per_day_cap": null,
                "windows": [{"day": "tue", "start": "13:00", "end": end}], "overrides": [],
            })
        };
        let base = mecha_core::instrument::digest(manifest);

        // The save stands past a failed push, and the reply says both.
        let res = post(serde_json::json!({"id": "book", "base": base, "hours": hours("16:00")}))
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        let out: serde_json::Value = serde_json::from_slice(
            &axum::body::to_bytes(res.into_body(), 1 << 20)
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(out["saved"], true, "{out}");
        assert_eq!(out["pushed"], false, "{out}");
        assert!(
            out["push_error"]
                .as_str()
                .unwrap_or("")
                .contains("box is down"),
            "{out}"
        );
        let written = std::fs::read_to_string(&book).unwrap();
        assert!(written.contains("end = \"16:00\""), "{written}");
        assert!(written.starts_with("# the owner's note"), "{written}");

        // A push that reads its whole stdin first — the real path — sees EOF
        // once the write is done and answers at once, past a payload larger
        // than the pipe; a pipe left open would hold it to the 120 s timeout.
        let talk = manifest.replace("id = \"book\"", "id = \"talk\"");
        std::fs::write(types.join("talk.toml"), &talk).unwrap();
        let began = std::time::Instant::now();
        let res = post(serde_json::json!({
            "id": "talk", "base": mecha_core::instrument::digest(&talk), "hours": hours("16:00")
        }))
        .await
        .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        let out: serde_json::Value = serde_json::from_slice(
            &axum::body::to_bytes(res.into_body(), 1 << 20)
                .await
                .unwrap(),
        )
        .unwrap();
        let said = out["push_error"].as_str().unwrap_or("");
        assert!(
            said.contains("after") && !said.contains("after 0 "),
            "{out}"
        );
        assert!(
            began.elapsed() < std::time::Duration::from_secs(20),
            "the child waited for an EOF"
        );
        assert_eq!(
            out["instrument"]["timer_pushes"], false,
            "only book is the timer's: {out}"
        );

        // The page's old digest is now stale: 409, and the file is left.
        let res = post(serde_json::json!({"id": "book", "base": base, "hours": hours("15:00")}))
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::CONFLICT);
        assert_eq!(std::fs::read_to_string(&book).unwrap(), written);

        // Unknown id, a form, and an oversized manifest: refused before any child.
        let now = mecha_core::instrument::digest(&written);
        let res = post(serde_json::json!({"id": "nope", "base": now, "hours": hours("15:00")}))
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::NOT_FOUND);
        let res = post(serde_json::json!({"id": "letter", "base": now, "hours": hours("15:00")}))
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::BAD_REQUEST);
        let huge = format!(
            "{written}\n# {}\n",
            "x".repeat(mecha_core::instrument::MAX_MANIFEST_BYTES)
        );
        std::fs::write(&book, &huge).unwrap();
        let res = post(serde_json::json!({
            "id": "book", "base": mecha_core::instrument::digest(&huge), "hours": hours("15:00")
        }))
        .await
        .unwrap();
        assert_eq!(res.status(), StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(
            std::fs::read_to_string(&book).unwrap(),
            huge,
            "a refused save writes nothing"
        );
    }

    /// A form is drafted beside what is served, previewed without scripts,
    /// and published by push — never written in place. Over a scratch home
    /// with stand-in children (the test bin dir), never the real factory.
    #[tokio::test]
    async fn a_form_is_drafted_previewed_and_published_never_written_in_place() {
        use std::os::unix::fs::PermissionsExt;
        let home = crate::testenv::HomeGuard::new("serve-forms");
        let types = home.dir.join("factory").join("types");
        std::fs::create_dir_all(&types).unwrap();
        let letter = "# a note\nid = \"letter\"\nversion = 1\ntitle = \"Request a letter\"\n\n\
                      [[fields]]\nname = \"email\"\nlabel = \"Your email\"\nkind = \"email\"\nrequired = true\n";
        let served = types.join("letter.toml");
        std::fs::write(&served, letter).unwrap();
        let bin = home.dir.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let fp = bin.join("factory-publish");
        std::fs::write(
            &fp,
            format!(
                r#"#!/bin/sh
case "$1 $2" in
  "type check") if grep -q REFUSE_ME "$3"; then echo "Error: the factory refuses this" >&2; exit 1; fi; exit 0 ;;
  "type starters") printf 'meeting\tRequest a meeting\n' ;;
  "type new") printf '# from the starter\nid = "%s"\nversion = 1\ntitle = "Request a meeting"\n\n[[fields]]\nname = "email"\nlabel = "Email"\nkind = "email"\n' "$5" ;;
  "type render") echo '{{"id":"letter","kind":"request","html":"<html><head><link rel=\"stylesheet\" href=\"form.css\"></head><body><form>Q</form><script src=\"form.js\"></script></body></html>","style":"body{{color:red}}"}}' ;;
  "type push") id=$(sed -n 's/^id = "\(.*\)"$/\1/p' "$3" | head -1); cp "$3" "{types}/$id.toml" ;;
  *) echo "unexpected: $*" >&2; exit 9 ;;
esac
"#,
                types = types.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&fp, std::fs::Permissions::from_mode(0o755)).unwrap();
        *super::factory::TEST_BIN_DIR.lock().unwrap() = Some(bin.clone());
        struct Unpin;
        impl Drop for Unpin {
            fn drop(&mut self) {
                *super::factory::TEST_BIN_DIR.lock().unwrap() = None;
            }
        }
        let _unpin = Unpin;
        let req = |method: &str, uri: &str, body: Option<serde_json::Value>| {
            let mut b = Request::builder()
                .method(method)
                .uri(uri.to_string())
                .header("Tailscale-User-Login", "owner@example.com")
                .header("x-mecha-request", "1");
            if body.is_some() {
                b = b.header("content-type", "application/json");
            }
            test_router().oneshot(
                b.body(body.map_or(Body::empty(), |v| Body::from(v.to_string())))
                    .unwrap(),
            )
        };
        let json = |res: axum::response::Response| async move {
            let status = res.status();
            let bytes = axum::body::to_bytes(res.into_body(), 1 << 20)
                .await
                .unwrap();
            (
                status,
                serde_json::from_slice::<serde_json::Value>(&bytes).unwrap_or_else(|_| {
                    serde_json::Value::String(String::from_utf8_lossy(&bytes).into_owned())
                }),
            )
        };

        // Read: the served copy, no draft yet.
        let (st, form) = json(
            req("GET", "/api/factory/form?id=letter", None)
                .await
                .unwrap(),
        )
        .await;
        assert_eq!(st, StatusCode::OK, "{form}");
        assert_eq!(form["draft"], false);
        // Save: the draft takes the edit; the served copy does not move.
        let mut edit = form["form"].clone();
        edit["title"] = "A letter, please".into();
        let (st, saved) = json(
            req(
                "POST",
                "/api/factory/form/save",
                Some(serde_json::json!({"id": "letter", "base": form["digest"], "form": edit})),
            )
            .await
            .unwrap(),
        )
        .await;
        assert_eq!(st, StatusCode::OK, "{saved}");
        assert_eq!(saved["draft"], true);
        assert_eq!(
            std::fs::read_to_string(&served).unwrap(),
            letter,
            "the served copy is never the edit target"
        );
        let draft = home.dir.join("factory").join("drafts").join("letter.toml");
        let drafted = std::fs::read_to_string(&draft).unwrap();
        assert!(
            drafted.contains("A letter, please") && drafted.starts_with("# a note"),
            "{drafted}"
        );
        // A raw edit may not move the id: it names the URL.
        let (st, _) = json(
            req("POST", "/api/factory/form/save", Some(serde_json::json!({
                "id": "letter", "base": saved["digest"], "raw": drafted.replace("id = \"letter\"", "id = \"other\"")
            })))
            .await
            .unwrap(),
        )
        .await;
        assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
        // A draft the factory refuses never lands; nor does one that is not
        // TOML, and that one is said as such rather than as a moved id.
        let before = std::fs::read_to_string(&draft).unwrap();
        let (st, refused) = json(
            req(
                "POST",
                "/api/factory/form/save",
                Some(serde_json::json!({"id": "letter", "base": saved["digest"], "raw": format!("{drafted}\n# REFUSE_ME\n")})),
            )
            .await
            .unwrap(),
        )
        .await;
        assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
        assert!(
            refused
                .as_str()
                .unwrap_or("")
                .contains("factory would refuse"),
            "{refused}"
        );
        let (st, broken) = json(
            req(
                "POST",
                "/api/factory/form/save",
                Some(
                    serde_json::json!({"id": "letter", "base": saved["digest"], "raw": "id = [\n"}),
                ),
            )
            .await
            .unwrap(),
        )
        .await;
        assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(
            broken.as_str().unwrap_or("").contains("not valid TOML"),
            "{broken}"
        );
        assert_eq!(
            std::fs::read_to_string(&draft).unwrap(),
            before,
            "a refused save writes nothing"
        );
        // Preview: the page, with its style inlined and no script or link.
        let (st, pv) = json(
            req(
                "POST",
                "/api/factory/form/render",
                Some(serde_json::json!({"id": "letter"})),
            )
            .await
            .unwrap(),
        )
        .await;
        assert_eq!(st, StatusCode::OK, "{pv}");
        let html = pv["html"].as_str().unwrap();
        assert!(
            html.contains("<style>body{color:red}</style>") && html.contains("<form>Q</form>"),
            "{html}"
        );
        assert!(
            !html.contains("<script") && !html.contains("<link"),
            "{html}"
        );
        // Publish: pushed, now served, and the draft has done its job.
        let (st, out) = json(
            req(
                "POST",
                "/api/factory/form/publish",
                Some(serde_json::json!({"id": "letter", "base": saved["digest"]})),
            )
            .await
            .unwrap(),
        )
        .await;
        assert_eq!(st, StatusCode::OK, "{out}");
        assert!(std::fs::read_to_string(&served)
            .unwrap()
            .contains("A letter, please"));
        assert!(!draft.exists(), "a published draft is removed");
        // New: from a starter, listed as unpublished; an id in use is refused.
        let (st, made) = json(
            req(
                "POST",
                "/api/factory/form/new",
                Some(serde_json::json!({"starter": "meeting", "id": "office-hours"})),
            )
            .await
            .unwrap(),
        )
        .await;
        assert_eq!(st, StatusCode::OK, "{made}");
        assert_eq!(made["published"], false);
        let (_, listed) = json(req("GET", "/api/factory", None).await.unwrap()).await;
        let row = listed["instruments"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["id"] == "office-hours")
            .cloned();
        assert_eq!(
            row.map(|r| r["draft_only"].clone()),
            Some(serde_json::Value::Bool(true)),
            "{listed}"
        );
        let (st, _) = json(
            req(
                "POST",
                "/api/factory/form/new",
                Some(serde_json::json!({"starter": "meeting", "id": "letter"})),
            )
            .await
            .unwrap(),
        )
        .await;
        assert_eq!(st, StatusCode::CONFLICT);
        // Discard: refused with no draft, refused on a stale page, and for a
        // form never published it is a delete that says nothing remains.
        let (st, _) = json(
            req(
                "POST",
                "/api/factory/form/discard",
                Some(serde_json::json!({"id": "letter", "base": "x"})),
            )
            .await
            .unwrap(),
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "letter has no draft now");
        let (st, _) = json(
            req(
                "POST",
                "/api/factory/form/discard",
                Some(serde_json::json!({"id": "office-hours", "base": "stale"})),
            )
            .await
            .unwrap(),
        )
        .await;
        assert_eq!(st, StatusCode::CONFLICT);
        let office = home
            .dir
            .join("factory")
            .join("drafts")
            .join("office-hours.toml");
        assert!(office.exists(), "a refused discard leaves the draft");
        let (st, gone) = json(
            req(
                "POST",
                "/api/factory/form/discard",
                Some(serde_json::json!({"id": "office-hours", "base": made["digest"]})),
            )
            .await
            .unwrap(),
        )
        .await;
        assert_eq!(st, StatusCode::OK, "{gone}");
        assert_eq!(gone["form_remains"], false);
        assert!(!office.exists());
    }

    /// The list editor's save: rows set in place in the file on disk, so a
    /// comment among the lines survives a re-rank and an edit, which the JS
    /// serialiser it replaced could not do — and a page that read a charter
    /// changed since is refused, not written over.
    #[tokio::test]
    async fn a_list_save_edits_the_charter_in_place_and_refuses_a_stale_page() {
        let home = crate::testenv::HomeGuard::new("serve-charter-rows");
        let on_disk = home.dir.join("charter.toml");
        let start = "# Mine.\n\n[[line]]\n# the one that matters\nid = \"first\"\ntext = \"tell the truth early\"\n\n[[line]]\nid = \"second\"\ntext = \"rest\"\n";
        std::fs::write(&on_disk, start).unwrap();
        let post = |body: serde_json::Value| {
            test_router().oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/settings/charter")
                    .header("Tailscale-User-Login", "owner@example.com")
                    .header("x-mecha-request", "1")
                    .header("content-type", "application/json")
                    .body(Body::from(body.to_string()))
                    .unwrap(),
            )
        };
        let base = mecha_core::charter::digest(start);
        let rows = serde_json::json!([
            {"id": "second", "text": "rest well", "sensor": null},
            {"id": "first", "text": "tell the truth early", "sensor": null},
        ]);
        let ok = post(serde_json::json!({ "changes": { "line": rows }, "base": base }))
            .await
            .unwrap();
        assert_eq!(ok.status(), StatusCode::OK);
        let now = std::fs::read_to_string(&on_disk).unwrap();
        assert!(now.starts_with("# Mine."), "{now}");
        assert!(now.contains("# the one that matters"), "{now}");
        let parsed = mecha_core::charter::Charter::parse(&now).unwrap();
        let ids: Vec<&str> = parsed.lines().iter().map(|l| l.id.as_str()).collect();
        assert_eq!(ids, ["second", "first"], "{now}");

        // The same base again is stale now: refused, the file as it was.
        let stale = post(serde_json::json!({ "changes": { "line": [] }, "base": base }))
            .await
            .unwrap();
        assert_eq!(stale.status(), StatusCode::CONFLICT);
        assert_eq!(std::fs::read_to_string(&on_disk).unwrap(), now);

        // A row the form does not offer, and a result the charter refuses,
        // are both 422 and write nothing.
        let fresh = mecha_core::charter::digest(&now);
        for bad in [
            serde_json::json!([{"id": "x", "text": "y", "rank": 1}]),
            serde_json::json!([{"id": "has space", "text": "y", "sensor": null}]),
        ] {
            let refused = post(serde_json::json!({ "changes": { "line": bad }, "base": fresh }))
                .await
                .unwrap();
            assert_eq!(refused.status(), StatusCode::UNPROCESSABLE_ENTITY);
            assert_eq!(std::fs::read_to_string(&on_disk).unwrap(), now);
        }
        // Every line deleted: the save lands, the header and the comments
        // stay, and what is on disk is a charter with no lines (review of
        // #439: this path reached disk untested end to end).
        let emptied = post(serde_json::json!({ "changes": { "line": [] }, "base": fresh }))
            .await
            .unwrap();
        assert_eq!(emptied.status(), StatusCode::OK);
        let bare = std::fs::read_to_string(&on_disk).unwrap();
        assert!(bare.starts_with("# Mine."), "{bare}");
        assert!(bare.contains("# the one that matters"), "{bare}");
        assert!(!bare.contains("[[line]]"), "{bare}");
        assert!(mecha_core::charter::Charter::parse(&bare)
            .unwrap()
            .lines()
            .is_empty());

        // Neither, or both, is a malformed request.
        let neither = post(serde_json::json!({})).await.unwrap();
        assert_eq!(neither.status(), StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn a_clone_without_the_wav_content_type_is_refused_before_the_write() {
        // The owner guard already checks request intent. The handler also
        // requires the declared audio format: text/plain must fail with 415
        // and write nothing, even when the bytes happen to be a valid WAV.
        let dir = std::env::temp_dir().join(format!("mecha-clone-ct-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let response = test_router_with_voices(&dir)
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/settings/voice/clone?name=x")
                    .header("Tailscale-User-Login", "owner@example.com")
                    .header("x-mecha-request", "1")
                    .header("content-type", "text/plain")
                    .body(Body::from(tiny_wav(16_000, 6.0)))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);
        assert!(
            std::fs::read_dir(&dir).unwrap().next().is_none(),
            "a refused clone left something in the store"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_valid_clone_lands_and_an_invalid_one_leaves_no_trace() {
        let dir = std::env::temp_dir().join(format!("mecha-clone-ok-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // Too short: refused by the duration check, nothing written.
        let short = test_router_with_voices(&dir)
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/settings/voice/clone?name=guest")
                    .header("Tailscale-User-Login", "owner@example.com")
                    .header("x-mecha-request", "1")
                    .header("content-type", "audio/wav")
                    .body(Body::from(tiny_wav(16_000, 2.0)))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(short.status(), StatusCode::UNPROCESSABLE_ENTITY);
        assert!(std::fs::read_dir(&dir).unwrap().next().is_none());
        // Long enough: lands as <name>.wav, byte for byte.
        let ok = test_router_with_voices(&dir)
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/settings/voice/clone?name=guest")
                    .header("Tailscale-User-Login", "owner@example.com")
                    .header("x-mecha-request", "1")
                    .header("content-type", "audio/wav")
                    .body(Body::from(tiny_wav(16_000, 6.0)))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(ok.status(), StatusCode::OK);
        assert_eq!(
            std::fs::read(dir.join("guest.wav")).unwrap(),
            tiny_wav(16_000, 6.0)
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A clip saved with the lock box ticked is locked before it lands, so
    /// no listing without an unlock ever names it; deleting it needs the
    /// unlock too, and takes the flag with it.
    #[tokio::test]
    async fn a_clone_saved_locked_is_never_listed_in_the_open() {
        let id = uuid::Uuid::new_v4();
        let dir = std::env::temp_dir().join(format!("mecha-clone-locked-{id}"));
        let lib = std::env::temp_dir().join(format!("mecha-clone-locked-lib-{id}"));
        std::fs::create_dir_all(&dir).unwrap();
        let send = |method: &str, uri: &str, ct: &str, body: Body| {
            test_router_with_voices_in(&dir, lib.clone()).oneshot(
                Request::builder()
                    .method(method)
                    .uri(uri)
                    .header("Tailscale-User-Login", "owner@example.com")
                    .header("x-mecha-request", "1")
                    .header("content-type", ct)
                    .body(body)
                    .unwrap(),
            )
        };
        for (name, uri) in [
            (
                "hidden",
                "/api/settings/voice/clone?name=hidden&locked=true",
            ),
            ("open", "/api/settings/voice/clone?name=open"),
        ] {
            let saved = send("POST", uri, "audio/wav", Body::from(tiny_wav(16_000, 6.0)))
                .await
                .unwrap();
            assert_eq!(saved.status(), StatusCode::OK, "{name}");
            let answer = axum::body::to_bytes(saved.into_body(), usize::MAX)
                .await
                .unwrap();
            // The answer a save returns is a listing too.
            assert!(!String::from_utf8_lossy(&answer).contains("hidden"));
        }
        assert_eq!(
            mecha_core::imagelib::locked_voices(&lib)
                .unwrap()
                .into_iter()
                .collect::<Vec<_>>(),
            ["hidden"]
        );
        let listed = send(
            "GET",
            "/api/library/voices",
            "application/json",
            Body::empty(),
        )
        .await
        .unwrap();
        assert_eq!(listed.headers()["cache-control"], "no-store");
        let listed = axum::body::to_bytes(listed.into_body(), usize::MAX)
            .await
            .unwrap();
        let listed = String::from_utf8_lossy(&listed);
        assert!(
            listed.contains("\"open\"") && !listed.contains("hidden"),
            "{listed}"
        );
        // A flag that outlived its voice does not hide a clip saved unticked
        // under that name (review of #701, pass 5).
        mecha_core::imagelib::set_voice_locked(&lib, "stale", true).unwrap();
        let fresh = send(
            "POST",
            "/api/settings/voice/clone?name=stale",
            "audio/wav",
            Body::from(tiny_wav(16_000, 6.0)),
        )
        .await
        .unwrap();
        assert_eq!(fresh.status(), StatusCode::OK);
        let fresh = axum::body::to_bytes(fresh.into_body(), usize::MAX)
            .await
            .unwrap();
        assert!(String::from_utf8_lossy(&fresh).contains("\"stale\""));
        assert!(!mecha_core::imagelib::locked_voices(&lib)
            .unwrap()
            .contains("stale"));
        // Missing to a locked page, word for word, and still on disk.
        let gone = send(
            "POST",
            "/api/settings/voice/clone/delete",
            "application/json",
            Body::from(r#"{"name":"hidden"}"#),
        )
        .await
        .unwrap();
        assert_eq!(gone.status(), StatusCode::NOT_FOUND);
        assert!(dir.join("hidden.wav").is_file());
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&lib);
    }

    #[tokio::test]
    async fn an_unknown_mail_verb_is_refused_before_an_argv_exists() {
        // The closed-verb match is the boundary: even the owner cannot make
        // this route spell a verb the match does not name. (`purge`, not
        // `trash`: trash became a verb on 2026-12-01, and a permanent delete
        // is the one the set must never grow.)
        let response = test_router()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/mail/act")
                    .header("Tailscale-User-Login", "owner@example.com")
                    .header("x-mecha-request", "1")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"verb":"purge","thread":"t","account":"a"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn even_a_missing_route_is_refused_before_it_is_a_404() {
        // The guard wraps everything, static fallback included: an
        // unauthenticated probe learns nothing about what exists.
        let response = test_router()
            .oneshot(
                Request::builder()
                    .uri("/does-not-exist")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
    }
}

#[cfg(test)]
mod boundary_tests {
    use super::*;
    use axum::body::{to_bytes, Body};
    use tower::util::ServiceExt;

    fn app(chat: Arc<chat::ChatState>) -> Router {
        app_with_optional_chat(Some(chat))
    }
    fn app_with_optional_chat(chat: Option<Arc<chat::ChatState>>) -> Router {
        router(
            WebState {
                board: Default::default(),
                owner_login: Arc::new("owner@example.com".into()),
                chat,
                features_at_start: Arc::default(),
                gate: Arc::default(),
                review: Arc::new(review::ReviewState {
                    outbox_root: PathBuf::new(),
                    sessions_dir: None,
                }),
                offer_target: None,
                voices_dir: None,
                stt_url: Arc::new(mecha_core::config::VoiceConfig::DEFAULT_STT_URL.to_string()),
                library: library::state_for_tests(
                    std::env::temp_dir()
                        .join(format!("mecha-serve-test-lib-{}", uuid::Uuid::new_v4())),
                ),
            },
            None,
        )
    }
    fn post(uri: &str, body: &'static str) -> Request<Body> {
        Request::builder()
            .method("POST")
            .uri(uri)
            .header(TAILSCALE_LOGIN, "owner@example.com")
            .header("x-mecha-request", "1")
            .body(Body::from(body))
            .unwrap()
    }
    async fn body(response: Response) -> serde_json::Value {
        serde_json::from_slice(&to_bytes(response.into_body(), 100_000).await.unwrap()).unwrap()
    }

    /// Every file under `dir` whose bytes contain `needle`.
    fn files_containing(dir: &std::path::Path, needle: &str) -> Vec<PathBuf> {
        let mut hits = Vec::new();
        let mut stack = vec![dir.to_path_buf()];
        while let Some(d) = stack.pop() {
            let Ok(read) = std::fs::read_dir(&d) else {
                continue;
            };
            for entry in read.flatten() {
                let path = entry.path();
                let Ok(meta) = std::fs::symlink_metadata(&path) else {
                    continue;
                };
                if meta.is_dir() {
                    stack.push(path);
                } else if meta.is_file()
                    && (path
                        .file_name()
                        .is_some_and(|n| n.to_string_lossy().contains(needle))
                        || std::fs::read(&path)
                            .is_ok_and(|b| b.windows(needle.len()).any(|w| w == needle.as_bytes())))
                {
                    // A name is a copy too.
                    hits.push(path);
                }
            }
        }
        hits
    }

    /// Point `XDG_RUNTIME_DIR` at a fresh directory on `/dev/shm` for the
    /// guard's lifetime; `None` where `/dev/shm` is not tmpfs, and the caller
    /// skips. Under the `HomeGuard` lock, which serialises every test that
    /// moves process environment.
    struct RuntimeDir(PathBuf, Option<std::ffi::OsString>);
    impl RuntimeDir {
        fn new() -> Option<Self> {
            let shm = PathBuf::from("/dev/shm");
            let dir = shm.join(format!("mecha-incognito-test-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir(&dir).ok()?;
            let previous = std::env::var_os("XDG_RUNTIME_DIR");
            std::env::set_var("XDG_RUNTIME_DIR", &dir);
            if let Err(e) = super::incognito::rooms_root() {
                match &previous {
                    Some(v) => std::env::set_var("XDG_RUNTIME_DIR", v),
                    None => std::env::remove_var("XDG_RUNTIME_DIR"),
                }
                let _ = std::fs::remove_dir_all(&dir);
                // In CI a skipped test reads exactly like a passing one.
                assert!(
                    std::env::var_os("MECHA_TEST_REQUIRE_BACKENDS").is_none(),
                    "MECHA_TEST_REQUIRE_BACKENDS is set and no RAM-backed room can be made: {e:#}"
                );
                eprintln!("skipped: no RAM-backed room here ({e:#})");
                return None;
            }
            Some(RuntimeDir(dir, previous))
        }
    }
    impl Drop for RuntimeDir {
        fn drop(&mut self) {
            match &self.1 {
                Some(v) => std::env::set_var("XDG_RUNTIME_DIR", v),
                None => std::env::remove_var("XDG_RUNTIME_DIR"),
            }
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn json_post(uri: &str, json: String) -> Request<Body> {
        Request::builder()
            .method("POST")
            .uri(uri)
            .header(TAILSCALE_LOGIN, "owner@example.com")
            .header("x-mecha-request", "1")
            .header("content-type", "application/json")
            .body(Body::from(json))
            .unwrap()
    }

    fn get(uri: &str) -> Request<Body> {
        Request::builder()
            .uri(uri)
            .header(TAILSCALE_LOGIN, "owner@example.com")
            .body(Body::empty())
            .unwrap()
    }

    #[tokio::test]
    async fn the_owner_cannot_post_a_result_verdict() {
        let _home = crate::testenv::HomeGuard::new("removed-verdict");
        let response = app_with_optional_chat(None)
            .oneshot(json_post(
                "/api/results/verdict",
                r#"{"id":"brief","verdict":"useful"}"#.into(),
            ))
            .await
            .unwrap();
        assert!(matches!(
            response.status(),
            StatusCode::NOT_FOUND | StatusCode::METHOD_NOT_ALLOWED
        ));
    }

    fn scheduled_results() -> mecha_core::results::VerdictStore {
        use mecha_core::results::VerdictStore;
        use mecha_core::trigger::{RunRecord, RunStatus, TriggerStore};
        let triggers = TriggerStore::open(TriggerStore::default_root().unwrap()).unwrap();
        for (name, session, minutes) in [
            ("brief", "older", 30),
            ("other", "other", 20),
            ("brief", "current", 10),
            ("brief", "newer", 5),
        ] {
            let mut run = RunRecord::started(name, None, false);
            run.started_at = chrono::Utc::now() - chrono::Duration::minutes(minutes);
            run.finished_at = Some(run.started_at);
            run.status = RunStatus::Ok;
            run.session_id = Some(session.into());
            triggers.append_run(&run).unwrap();
        }
        VerdictStore::open(VerdictStore::default_root().unwrap()).unwrap()
    }

    #[tokio::test]
    async fn reading_a_run_clears_only_earlier_unread_runs_of_its_schedule() {
        let _home = crate::testenv::HomeGuard::new("read-schedule");
        let store = scheduled_results();
        let app = app_with_optional_chat(None);
        let response = app
            .clone()
            .oneshot(json_post("/api/results/read", r#"{"id":"current"}"#.into()))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let ids = store.read_ids().unwrap().0;
        assert_eq!(ids, ["current".into(), "older".into()].into());
        assert!(!store.root().join("verdicts.jsonl").exists());
        // A pending draft can still be found after the result leaves Review.
        let response = app
            .oneshot(get("/api/results?schedule_run=current"))
            .await
            .unwrap();
        assert_eq!(body(response).await["cards"][0]["id"], "current");
    }

    /// The feed is the only producer of Autopilot's unread mark and of the
    /// id Mark read sends. Without `row.result` every run reads as read.
    #[tokio::test]
    async fn the_run_feed_carries_each_finished_runs_unread_mark() {
        let _home = crate::testenv::HomeGuard::new("feed-unread");
        let store = scheduled_results();
        let app = app_with_optional_chat(None);
        let feed = || async {
            let v = body(app.clone().oneshot(get("/api/background")).await.unwrap()).await;
            let rows = v["triggers"]["rows"].as_array().unwrap().clone();
            let of = |id: &str| {
                rows.iter()
                    .find(|r| r["session"] == id)
                    .map(|r| r["result"].clone())
                    .unwrap()
            };
            (v["results_error"].clone(), of("current"), of("newer"))
        };
        let (error, current, newer) = feed().await;
        assert_eq!(error, false);
        assert_eq!(
            current,
            serde_json::json!({"id": "current", "unread": true})
        );
        assert_eq!(newer["unread"], true);
        store
            .mark_read(&["current".into()], chrono::Utc::now())
            .unwrap();
        let (_, current, newer) = feed().await;
        assert_eq!(current["unread"], false);
        assert_eq!(newer["unread"], true);
        // An unreadable history says so and marks nothing as unread or read.
        std::fs::create_dir(store.root().join("verdicts.jsonl")).unwrap();
        let (error, current, _) = feed().await;
        assert_eq!(error, true);
        assert!(current.is_null());
    }

    #[tokio::test]
    async fn reading_a_run_succeeds_even_when_the_earlier_runs_lookup_fails() {
        let _home = crate::testenv::HomeGuard::new("read-broken-history");
        let store = scheduled_results();
        std::fs::create_dir(store.root().join("verdicts.jsonl")).unwrap();
        assert!(results::history().is_err());
        let response = app_with_optional_chat(None)
            .oneshot(json_post("/api/results/read", r#"{"id":"current"}"#.into()))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(body(response).await["ok"], true);
        assert_eq!(store.read_ids().unwrap().0, ["current".into()].into());
    }

    /// Send `text` into `key` and wait for the answer to land.
    async fn converse(app: &Router, key: &str, text: &str) {
        let sent = app
            .clone()
            .oneshot(json_post(
                &format!("/api/chat/{key}/send"),
                serde_json::json!({ "text": text }).to_string(),
            ))
            .await
            .unwrap();
        assert!(sent.status().is_success(), "{}", sent.status());
        for _ in 0..200 {
            let t = app
                .clone()
                .oneshot(get(&format!("/api/chat/{key}")))
                .await
                .unwrap();
            let v = body(t).await;
            if v["running"] == false && v["held_by_run"] == false {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
        panic!("the turn in {key} never finished");
    }

    fn png(w: u32, h: u32) -> Vec<u8> {
        let mut out = Vec::new();
        image::RgbImage::from_pixel(w, h, image::Rgb([10, 200, 90]))
            .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
            .unwrap();
        out
    }

    /// Upload each of `files`, send `text` naming them the way the page
    /// does, and return the last user message the model was sent.
    async fn send_with_attachments(
        vision: bool,
        files: &[(&str, Vec<u8>)],
        extra: &[&str],
    ) -> (mecha_core::message::Message, serde_json::Value) {
        let (chat, seen) = chat::test_chat_seeing(vision);
        let app = app(chat);
        let mut paths = Vec::new();
        for (name, bytes) in files {
            let up = app
                .clone()
                .oneshot(
                    Request::builder()
                        .method("POST")
                        .uri(format!("/api/chat/pix/upload?name={name}"))
                        .header(TAILSCALE_LOGIN, "owner@example.com")
                        .header("x-mecha-request", "1")
                        .body(Body::from(bytes.clone()))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(up.status(), StatusCode::OK);
            paths.push(body(up).await["path"].as_str().unwrap().to_string());
        }
        paths.extend(extra.iter().map(|p| p.to_string()));
        let text = paths
            .iter()
            .map(|p| format!("Attached file at {p}"))
            .collect::<Vec<_>>()
            .join("\n");
        let sent = app
            .clone()
            .oneshot(json_post(
                "/api/chat/pix/send",
                serde_json::json!({ "text": text, "attachments": paths }).to_string(),
            ))
            .await
            .unwrap();
        assert!(sent.status().is_success(), "{}", sent.status());
        let reply = body(sent).await;
        for _ in 0..200 {
            if let Some(req) = seen.lock().unwrap().first() {
                return (req.messages.last().unwrap().clone(), reply);
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
        panic!("the model was never asked");
    }

    fn images(m: &mecha_core::message::Message) -> Vec<Option<String>> {
        m.content
            .iter()
            .filter_map(|b| match b {
                mecha_core::message::Block::Image { source, .. } => Some(source.clone()),
                _ => None,
            })
            .collect()
    }

    /// D6's second half: a picture uploaded from the page rides on the turn
    /// as pixels beside the path the text names; a non-image rides as its
    /// path alone. Fails on the old door, which put only the text on the turn.
    #[tokio::test]
    async fn an_uploaded_picture_rides_on_the_turn_for_a_model_that_can_see() {
        let _home = crate::testenv::HomeGuard::new("web-attach-pixels");
        let (user, reply) = send_with_attachments(
            true,
            &[("shot.png", png(40, 20)), ("notes.txt", b"hello".to_vec())],
            &[],
        )
        .await;
        assert_eq!(images(&user), vec![Some("inbox/shot.png".to_string())]);
        assert_eq!(reply["pictures_not_shown"], 0, "{reply}");
        assert!(user.text().contains("Attached file at inbox/shot.png"));
        assert!(user.text().contains("Attached file at inbox/notes.txt"));
    }

    /// A blind model gets the paths and nothing else, and a path the page
    /// names outside the jail attaches nothing and fails nothing.
    #[tokio::test]
    async fn a_blind_model_or_an_escaping_path_gets_no_pixels() {
        let home = crate::testenv::HomeGuard::new("web-attach-blind");
        let (user, reply) = send_with_attachments(false, &[("shot.png", png(8, 8))], &[]).await;
        assert!(images(&user).is_empty(), "{:?}", user.content);
        // Said to the page, which cleared the chip on send (found on review
        // of #366): one picture named, none shown, and why.
        assert_eq!(reply["pictures_not_shown"], 1, "{reply}");
        assert_eq!(reply["model_sees"], false, "{reply}");

        // One real upload beside the escaping paths, so the session and its
        // workspace exist: without it `send` has no workspace to read and
        // the escapes are never resolved at all — passing for the wrong
        // reason (found on review of #366).
        let outside = home.dir.join("outside.png");
        std::fs::write(&outside, png(8, 8)).unwrap();
        let (user, reply) = send_with_attachments(
            true,
            &[("inside.png", png(8, 8))],
            &["../../../outside.png", outside.to_str().unwrap()],
        )
        .await;
        assert_eq!(images(&user), vec![Some("inbox/inside.png".to_string())]);
        assert_eq!(reply["pictures_not_shown"], 2, "{reply}");
    }

    /// An upload survives the chat leaving the map before the send — a
    /// `serve` restart, a handover — and still rides as pixels, read from the
    /// directory the send re-creates the session in. Fails on the first-look
    /// lookup alone, which found no session and dropped them silently.
    #[tokio::test]
    async fn an_upload_still_rides_after_its_chat_left_the_map() {
        let _home = crate::testenv::HomeGuard::new("web-attach-restart");
        let (chat, seen) = chat::test_chat_seeing(true);
        let app = app(Arc::clone(&chat));
        let up = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/chat/pix/upload?name=shot.png")
                    .header(TAILSCALE_LOGIN, "owner@example.com")
                    .header("x-mecha-request", "1")
                    .body(Body::from(png(8, 8)))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(up.status(), StatusCode::OK);
        chat::test_forget_session(&chat, "pix").await;
        let sent = app
            .clone()
            .oneshot(json_post(
                "/api/chat/pix/send",
                serde_json::json!({
                    "text": "Attached file at inbox/shot.png",
                    "attachments": ["inbox/shot.png"],
                })
                .to_string(),
            ))
            .await
            .unwrap();
        assert!(sent.status().is_success(), "{}", sent.status());
        for _ in 0..200 {
            if let Some(req) = seen.lock().unwrap().first() {
                let user = req.messages.last().unwrap();
                assert_eq!(images(user), vec![Some("inbox/shot.png".to_string())]);
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
        panic!("the model was never asked");
    }

    /// The web door's agent carries the owner's skills, and what one chat
    /// loads is that chat's alone.
    #[tokio::test]
    async fn a_web_chat_loads_a_skill_of_its_own() {
        let _home = crate::testenv::HomeGuard::new("web-skill");
        let (chat, skill) = chat::test_chat_loading_skill("notes");
        let app = app(Arc::clone(&chat));
        converse(&app, "plain", "lay the notes out").await;
        let of = |k: &str| mecha_core::tool::ConversationKey::Conversation(k.to_string());
        assert_eq!(skill.loaded_in(&of("plain")), ["notes"]);
        assert!(skill.loaded_in(&of("other")).is_empty());
        let got = chat::test_first_result(&chat, "plain").await.unwrap();
        assert!(got.contains("the notes procedure"), "{got}");
    }

    /// An incognito chat may load one too (the owner's ruling, 2026-12-12),
    /// and closing it drops the load with the room, leaving the others'.
    #[tokio::test]
    async fn an_incognito_chat_loads_a_skill_and_forgets_it_at_close() {
        let _home = crate::testenv::HomeGuard::new("incognito-skill");
        let Some(_runtime) = RuntimeDir::new() else {
            return;
        };
        let (chat, skill) = chat::test_chat_loading_skill("notes");
        let app = app(Arc::clone(&chat));
        let of = |k: &str| mecha_core::tool::ConversationKey::Conversation(k.to_string());
        converse(&app, "plain", "lay the notes out").await;
        let key = chat.open_incognito().await.unwrap();
        converse(&app, &key, "lay the notes out").await;
        let got = chat::test_first_result(&chat, &key).await.unwrap();
        assert!(
            got.contains("the notes procedure"),
            "the room was refused its skill: {got}"
        );
        assert_eq!(skill.loaded_in(&of(&key)), ["notes"]);

        assert!(chat.close_incognito(&key).await);
        assert!(
            skill.loaded_in(&of(&key)).is_empty(),
            "a closed room's load outlived it"
        );
        assert_eq!(skill.loaded_in(&of("plain")), ["notes"]);
    }

    #[tokio::test]
    async fn an_incognito_chat_leaves_no_trace_and_an_ordinary_one_does() {
        let home = crate::testenv::HomeGuard::new("incognito-trace");
        let Some(runtime) = RuntimeDir::new() else {
            return;
        };
        const CANARY: &str = "KUMQUAT-7731";
        let chat = chat::test_chat_answering("noted", true);
        let app = app(Arc::clone(&chat));
        // Anywhere a trace could land: the moved home, and the door's own.
        let door = chat.sessions_dir().parent().unwrap().to_path_buf();
        let traces = |needle: &str| {
            let mut found = files_containing(&home.dir, needle);
            found.extend(files_containing(&door, needle));
            found
        };

        // Open through its own door.
        let opened = app
            .clone()
            .oneshot(post("/api/incognito", ""))
            .await
            .unwrap();
        assert_eq!(opened.status(), StatusCode::OK);
        assert_eq!(
            opened
                .headers()
                .get(axum::http::header::CACHE_CONTROL)
                .map(|v| v.to_str().unwrap()),
            Some("no-store")
        );
        let key = body(opened).await["key"].as_str().unwrap().to_string();
        assert!(key.starts_with(incognito::KEY_PREFIX), "{key}");

        // A turn and an upload, both carrying the canary.
        converse(&app, &key, &format!("remember {CANARY} for me")).await;
        let uploaded = app
            .clone()
            .oneshot(json_post(
                &format!("/api/chat/{key}/upload?name={CANARY}.txt"),
                CANARY.to_string(),
            ))
            .await
            .unwrap();
        assert!(uploaded.status().is_success(), "{}", uploaded.status());
        let read = app
            .clone()
            .oneshot(get(&format!("/api/chat/{key}")))
            .await
            .unwrap();
        assert_eq!(
            read.headers()
                .get(axum::http::header::CACHE_CONTROL)
                .map(|v| v.to_str().unwrap()),
            Some("no-store")
        );
        let v = body(read).await;
        assert_eq!(v["incognito"], true);
        assert!(
            v.to_string().contains(CANARY),
            "the conversation is live in memory"
        );

        // While open: nothing in the mecha home, everything in the room.
        assert!(traces(CANARY).is_empty(), "{:?}", traces(CANARY));
        assert!(
            !files_containing(&runtime.0, CANARY).is_empty(),
            "the upload is in the room"
        );

        // End: the room goes, and the key is dead.
        let ended = app
            .clone()
            .oneshot(post(&format!("/api/incognito/{key}/end"), ""))
            .await
            .unwrap();
        assert_eq!(ended.status(), StatusCode::NO_CONTENT);
        assert!(
            files_containing(&runtime.0, CANARY).is_empty(),
            "the room is gone"
        );
        assert!(traces(CANARY).is_empty());
        let reopened = app
            .clone()
            .oneshot(json_post(
                &format!("/api/chat/{key}/send"),
                serde_json::json!({ "text": "still there?" }).to_string(),
            ))
            .await
            .unwrap();
        assert_eq!(
            reopened.status(),
            StatusCode::GONE,
            "a closed key does not reopen"
        );
        let revived = app
            .clone()
            .oneshot(post(&format!("/api/chat/{key}"), ""))
            .await
            .unwrap();
        assert_eq!(
            revived.status(),
            StatusCode::GONE,
            "nor through the ordinary door"
        );

        // The vacuity check: the same turn in an ordinary chat is recorded,
        // so the scan above was looking where a trace would be.
        converse(&app, "main", &format!("remember {CANARY} for me")).await;
        assert!(
            !traces(CANARY).is_empty(),
            "an ordinary chat's transcript carries the canary"
        );
    }

    #[tokio::test]
    async fn an_idle_incognito_chat_closes_itself_and_a_recent_one_does_not() {
        let _home = crate::testenv::HomeGuard::new("incognito-idle");
        let Some(runtime) = RuntimeDir::new() else {
            return;
        };
        let chat = chat::test_chat_answering("noted", true);
        let stale = chat.open_incognito().await.unwrap();
        let fresh = chat.open_incognito().await.unwrap();
        let stale_room = chat.room_of(&stale).await.unwrap();
        stale_room.backdate(incognito::IDLE + std::time::Duration::from_secs(1));
        assert_eq!(chat.reap_idle_incognito().await, 1);
        assert!(!stale_room.root.exists(), "the idle room is gone");
        assert!(chat.room_of(&stale).await.is_none());
        assert!(
            chat.room_of(&fresh).await.is_some(),
            "a recent chat stays open"
        );
        assert!(chat.close_incognito(&fresh).await);
        drop(runtime);
    }

    /// A stand-in runner: `/api/offer` counts what reaches it and answers an
    /// SDP-shaped object; `/mecha/unlogged` exists only when `vouches`.
    async fn stub_runner(vouches: bool) -> (String, Arc<std::sync::atomic::AtomicUsize>) {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let offers = Arc::new(AtomicUsize::new(0));
        let seen = offers.clone();
        let mut app = Router::new().route(
            "/api/offer",
            axum::routing::post(move || {
                let seen = seen.clone();
                async move {
                    seen.fetch_add(1, Ordering::SeqCst);
                    Json(serde_json::json!({"sdp": "v=0", "type": "answer", "pc_id": "pc-1"}))
                }
            }),
        );
        if vouches {
            app = app.route(
                "/mecha/unlogged",
                axum::routing::get(|| async { Json(serde_json::json!({"unlogged": true})) }),
            );
        }
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.ok() });
        (format!("http://{addr}/api/offer"), offers)
    }

    /// `serve` wires `[voice]` — read, not the old literals — and each flag
    /// overrides its key for the run; an empty `--offer-target` reaches no worker,
    /// and one off this machine refuses the start (review of #503, pass 4:
    /// nothing measured this read, only the handler downstream of it).
    #[test]
    fn serve_wires_the_voice_table_and_flags_override_it() {
        let args = |argv: &[&str]| {
            // Serve options may require inherited global flags. Exercise the
            // actual command tree rather than an incomplete flattened parser.
            let cli = <crate::Cli as clap::Parser>::try_parse_from(
                ["mecha", "serve"].into_iter().chain(argv.iter().copied()),
            )
            .unwrap();
            let crate::Command::Serve(args) = cli.command else {
                unreachable!("parsed the serve command")
            };
            args
        };
        let mut config = mecha_core::config::Config::default();
        config.voice.stt_url = Some("http://127.0.0.1:1111/v1".into());
        config.voice.offer_target = Some("http://127.0.0.1:2222/api/offer".into());
        config.voice.voice_port = Some(3333);

        let w = VoiceWiring::of(&args(&[]), &config).unwrap();
        assert_eq!(w.stt_url.as_str(), "http://127.0.0.1:1111/v1");
        assert_eq!(
            w.offer_target.as_deref().map(String::as_str),
            Some("http://127.0.0.1:2222/api/offer")
        );
        assert_eq!(w.voice_port, 3333);

        let w = VoiceWiring::of(
            &args(&[
                "--offer-target",
                "http://localhost:4444/api/offer",
                "--voice-port",
                "0",
            ]),
            &config,
        )
        .unwrap();
        assert_eq!(
            w.offer_target.as_deref().map(String::as_str),
            Some("http://localhost:4444/api/offer")
        );
        assert_eq!(w.voice_port, 0);
        let w = VoiceWiring::of(&args(&["--offer-target", ""]), &config).unwrap();
        assert_eq!(w.offer_target, None, "empty reaches no worker");

        let err = VoiceWiring::of(
            &args(&["--offer-target", "http://10.0.0.5:7860/api/offer"]),
            &config,
        )
        .unwrap_err();
        assert!(format!("{err:#}").contains("--offer-target"), "{err:#}");
    }

    /// Dictation posts the clip to `[voice] stt_url` — the address that is
    /// the reason `[voice]` is operator-only and loopback-checked — and
    /// relays the server's answer. A stand-in speech server records what
    /// reached it (review of #503, pass 3: nothing measured that the address
    /// was read rather than the old literal).
    #[tokio::test]
    async fn dictation_posts_the_clip_to_the_configured_stt_url() {
        let heard = Arc::new(std::sync::Mutex::new(Vec::<u8>::new()));
        let got = heard.clone();
        let stt = Router::new().route(
            "/v1/audio/transcriptions",
            axum::routing::post(move |body: axum::body::Bytes| {
                let got = got.clone();
                async move {
                    *got.lock().unwrap() = body.to_vec();
                    Json(serde_json::json!({"text": "heard you"}))
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, stt).await.ok() });

        let state = WebState {
            board: Default::default(),
            owner_login: Arc::new("owner@example.com".into()),
            chat: None,
            features_at_start: Arc::default(),
            gate: Arc::default(),
            review: Arc::new(review::ReviewState {
                outbox_root: PathBuf::new(),
                sessions_dir: None,
            }),
            offer_target: None,
            voices_dir: None,
            stt_url: Arc::new(format!("http://{addr}/v1/")),
            library: library::state_for_tests(
                std::env::temp_dir().join(format!("mecha-serve-test-lib-{}", uuid::Uuid::new_v4())),
            ),
        };
        let clip = b"RIFF-a-clip-of-audio".to_vec();
        let (status, body) =
            answer_of(dictate(State(state), axum::body::Bytes::from(clip.clone())).await).await;
        assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&body));
        assert!(String::from_utf8_lossy(&body).contains("heard you"));
        let sent = heard.lock().unwrap().clone();
        assert!(
            sent.windows(clip.len()).any(|w| w == clip.as_slice()),
            "the clip did not reach the configured server"
        );
    }

    async fn answer_of(resp: Response) -> (StatusCode, Vec<u8>) {
        let status = resp.status();
        let body = axum::body::to_bytes(resp.into_body(), usize::MAX)
            .await
            .unwrap();
        (status, body.to_vec())
    }

    /// An incognito offer reaches the runner only if it keeps no text of the
    /// call, and the page learns so from the answer; an ordinary one is the
    /// pipe it always was (review of #376: the facade's gate came after the
    /// worker had logged).
    #[tokio::test]
    async fn an_incognito_offer_reaches_only_a_runner_that_keeps_no_text() {
        use std::sync::atomic::Ordering;
        let incognito = axum::body::Bytes::from(
            r#"{"sdp":"x","type":"offer","request_data":{"session":"incognito-0123456789abcdef012345"}}"#,
        );
        let ordinary = axum::body::Bytes::from(
            r#"{"sdp":"x","type":"offer","request_data":{"session":"main"}}"#,
        );

        let (old, offers) = stub_runner(false).await;
        let (status, body) = answer_of(forward_offer(&old, incognito.clone()).await).await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert!(String::from_utf8_lossy(&body).contains("restart mecha-voice-worker"));
        assert_eq!(
            offers.load(Ordering::SeqCst),
            0,
            "an old worker was handed the offer"
        );
        let (status, body) = answer_of(forward_offer(&old, ordinary.clone()).await).await;
        assert_eq!(status, StatusCode::OK, "an ordinary call needs no vouch");
        let answer: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert!(
            answer.get("unlogged").is_none(),
            "an ordinary answer was vouched for"
        );

        let (new, offers) = stub_runner(true).await;
        // A name with the prefix that the worker would refuse is refused
        // here, vouch or no: the worker would drop it, and the silence with it.
        for bad in [
            r#"{"request_data":{"session":"incognito-0123456789abcdef0123456789"}}"#,
            r#"{"request_data":{"session":"incognito-ABC"}}"#,
        ] {
            let (status, _) = answer_of(forward_offer(&new, bad.into()).await).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}");
        }
        assert_eq!(
            offers.load(Ordering::SeqCst),
            0,
            "a malformed name was forwarded"
        );
        let (status, body) = answer_of(forward_offer(&new, incognito).await).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(offers.load(Ordering::SeqCst), 1);
        let answer: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(answer["unlogged"], serde_json::Value::Bool(true));
        assert_eq!(answer["sdp"], "v=0", "the answer itself passes through");
    }

    #[test]
    fn only_an_offer_naming_an_incognito_chat_is_one() {
        let named = |body: &str| offer_names_incognito(&serde_json::from_str(body).unwrap());
        assert!(named(
            r#"{"request_data":{"session":"incognito-0123456789abcdef012345"}}"#
        ));
        for body in [
            r#"{"request_data":{"session":"main"}}"#,
            r#"{"request_data":{"uplink":"channel"}}"#,
            r#"{"sdp":"x"}"#,
        ] {
            assert!(!named(body));
        }
    }

    /// An offer serve cannot read never reaches the runner: the worker's
    /// parser takes shapes this one refuses, and could find a chat in it.
    #[tokio::test]
    async fn an_offer_serve_cannot_read_is_not_relayed() {
        use std::sync::atomic::Ordering;
        let (target, offers) = stub_runner(false).await;
        for body in [
            "not json",
            r#"{"request_data":{"session":"incognito-0123456789abcdef012345"},"x":NaN}"#,
            "[1, 2]",
        ] {
            let (status, _) = answer_of(forward_offer(&target, body.into()).await).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        }
        assert_eq!(offers.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn the_no_store_needle_is_the_key_prefix() {
        assert_eq!(INCOGNITO_KEY_SEGMENT, format!("/{}", incognito::KEY_PREFIX));
    }

    /// The prefix has two copies outside Rust, and each decides something:
    /// the page's whether a switch hangs up a call, the worker's whether a
    /// call holds the log silence (review of #376). Pinned to the one here.
    #[test]
    fn every_copy_of_the_incognito_prefix_is_the_servers() {
        let page = include_str!("../../../../web/src/lib/Chat.svelte");
        let worker = include_str!("../../../../scripts/voice/worker.py");
        let want = incognito::KEY_PREFIX;
        assert!(
            page.contains(&format!("const INCOGNITO_PREFIX = '{want}';")),
            "Chat.svelte's INCOGNITO_PREFIX is not {want:?}"
        );
        assert!(
            worker.contains(&format!("\nINCOGNITO_PREFIX = \"{want}\"\n")),
            "worker.py's INCOGNITO_PREFIX is not {want:?}"
        );
    }

    #[tokio::test]
    async fn the_session_list_is_not_cached() {
        let _home = crate::testenv::HomeGuard::new("incognito-list");
        let app = app(chat::test_chat());
        let list = app.clone().oneshot(get("/api/sessions")).await.unwrap();
        assert_eq!(
            list.headers()
                .get(axum::http::header::CACHE_CONTROL)
                .map(|v| v.to_str().unwrap()),
            Some("no-store")
        );
    }

    #[tokio::test]
    async fn stopping_the_server_closes_every_incognito_chat() {
        let _home = crate::testenv::HomeGuard::new("incognito-stop");
        let Some(_runtime) = RuntimeDir::new() else {
            return;
        };
        let chat = chat::test_chat_answering("noted", true);
        let key = chat.open_incognito().await.unwrap();
        let room = chat.room_of(&key).await.unwrap();
        chat.stop().await;
        assert!(!room.root.exists(), "the room is gone at shutdown");
        // Out of the map as well, so a run still finishing sees it closed
        // and removes whatever it spilled on the way out.
        assert!(chat.room_of(&key).await.is_none());
    }

    #[tokio::test]
    async fn a_run_in_flight_at_shutdown_keeps_its_room_until_it_is_done() {
        let _home = crate::testenv::HomeGuard::new("incognito-stop-live");
        let Some(_runtime) = RuntimeDir::new() else {
            return;
        };
        let go = Arc::new(tokio::sync::Notify::new());
        let chat = chat::test_chat_waiting(go.clone());
        let app = app(chat.clone());
        let key = chat.open_incognito().await.unwrap();
        let room = chat.room_of(&key).await.unwrap();
        let sent = app
            .clone()
            .oneshot(json_post(
                &format!("/api/chat/{key}/send"),
                serde_json::json!({ "text": "hello" }).to_string(),
            ))
            .await
            .unwrap();
        assert!(sent.status().is_success(), "{}", sent.status());
        chat.stop().await;
        // Still there: a forced drain from here on must leave the room — and
        // its image trail — for the next start's sweep.
        assert!(
            room.root.exists(),
            "the room of a run in flight went at stop"
        );
        // The run finishes; on its way out it finds its chat closed and
        // removes the room itself.
        go.notify_one();
        tokio::time::timeout(std::time::Duration::from_secs(5), chat.drain())
            .await
            .expect("the run never finished");
        assert!(!room.root.exists(), "the run left its room behind");
    }

    /// A steer the run never read — here, every one: the provider answers
    /// in words, so the run has no tool round to fold one into — gets a
    /// turn of its own once the run ends, one turn each, in the order typed.
    /// It used to come back "arrived too late — send again", so a second
    /// picture asked for mid-reply never queued (owner, 2026-10-21).
    #[tokio::test]
    async fn a_steer_the_run_never_read_gets_its_own_turn() {
        let _home = crate::testenv::HomeGuard::new("steer-own-turn");
        let go = Arc::new(tokio::sync::Notify::new());
        let (chat, asked) = chat::test_chat_waiting_counted(go.clone());
        let app = app(chat.clone());
        let key = "ownturn";
        let send = |text: &str, id: &str| {
            json_post(
                &format!("/api/chat/{key}/send"),
                serde_json::json!({ "text": text, "request_id": id }).to_string(),
            )
        };
        let sent = body(app.clone().oneshot(send("first", "r-0")).await.unwrap()).await;
        assert_eq!(sent["started"], true, "{sent}");
        // Steered once the request is in flight, past the loop's last read.
        in_flight(&asked, 1).await;
        for (text, id) in [("also this", "r-1"), ("and this", "r-2")] {
            let steered = body(app.clone().oneshot(send(text, id)).await.unwrap()).await;
            assert_eq!(steered["steered"], true, "{steered}");
        }
        // A reloaded page still sees them, in order.
        let v = body(
            app.clone()
                .oneshot(get(&format!("/api/chat/{key}")))
                .await
                .unwrap(),
        )
        .await;
        let waiting: Vec<&str> = v["waiting"]
            .as_array()
            .unwrap()
            .iter()
            .map(|w| w["request_id"].as_str().unwrap())
            .collect();
        assert_eq!(waiting, ["r-1", "r-2"], "{v}");
        // Let each request answer until the line is empty.
        let mut last = serde_json::Value::Null;
        for _ in 0..300 {
            go.notify_one();
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            last = body(
                app.clone()
                    .oneshot(get(&format!("/api/chat/{key}")))
                    .await
                    .unwrap(),
            )
            .await;
            if last["running"] == false
                && last["waiting"] == serde_json::json!([])
                && last["entries"].as_array().is_some_and(|e| e.len() == 6)
            {
                break;
            }
        }
        let texts: Vec<&str> = last["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["text"].as_str().unwrap_or(""))
            .collect();
        assert_eq!(
            texts,
            ["first", "late", "also this", "late", "and this", "late"],
            "each waits for a turn of its own, in order: {last}"
        );
    }

    /// While the line drains, a newly typed message goes behind the ones
    /// still waiting rather than into the run a waiting message started —
    /// a run with a tool round would read it ahead of them (review of #731,
    /// pass 4).
    #[tokio::test]
    async fn a_message_typed_while_the_line_drains_keeps_its_place() {
        let _home = crate::testenv::HomeGuard::new("drain-order");
        let go = Arc::new(tokio::sync::Notify::new());
        let (chat, asked) = chat::test_chat_waiting_counted(go.clone());
        let app = app(chat.clone());
        let key = "drainorder";
        let send = |text: &str, id: &str| {
            json_post(
                &format!("/api/chat/{key}/send"),
                serde_json::json!({ "text": text, "request_id": id }).to_string(),
            )
        };
        body(app.clone().oneshot(send("first", "r-0")).await.unwrap()).await;
        in_flight(&asked, 1).await;
        for (text, id) in [("second", "r-1"), ("third", "r-2")] {
            let steered = body(app.clone().oneshot(send(text, id)).await.unwrap()).await;
            assert_eq!(steered["steered"], true, "{steered}");
        }
        // The first run ends; "second" gets its turn, "third" still waits.
        go.notify_one();
        // Waited for on the page's own read, not on the count of requests alone:
        // the first run's end also asks the model for the chat's name, and
        // that request can be the second one while "second" is still on its
        // way out of the line. On a slow runner the count then let the test
        // through before the turn had started (the macOS job, 2026-12-18).
        in_flight(&asked, 2).await;
        let mut started = false;
        for _ in 0..500 {
            let v = body(
                app.clone()
                    .oneshot(get(&format!("/api/chat/{key}")))
                    .await
                    .unwrap(),
            )
            .await;
            started = v["running"] == true
                && v["waiting"]
                    .as_array()
                    .is_some_and(|w| w.iter().all(|m| m["request_id"] != "r-1"));
            if started {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert!(started, "\"second\" never got its turn");
        let typed = body(app.clone().oneshot(send("fourth", "r-3")).await.unwrap()).await;
        assert_eq!(
            typed["waiting"], true,
            "steered ahead of a waiting message: {typed}"
        );
        let v = body(
            app.clone()
                .oneshot(get(&format!("/api/chat/{key}")))
                .await
                .unwrap(),
        )
        .await;
        let waiting: Vec<&str> = v["waiting"]
            .as_array()
            .unwrap()
            .iter()
            .map(|w| w["request_id"].as_str().unwrap())
            .collect();
        assert_eq!(waiting, ["r-2", "r-3"], "{v}");
        let mut last = serde_json::Value::Null;
        for _ in 0..300 {
            go.notify_one();
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            last = body(
                app.clone()
                    .oneshot(get(&format!("/api/chat/{key}")))
                    .await
                    .unwrap(),
            )
            .await;
            if last["running"] == false
                && last["waiting"] == serde_json::json!([])
                && last["entries"].as_array().is_some_and(|e| e.len() == 8)
            {
                break;
            }
        }
        let owner: Vec<&str> = last["entries"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| e["kind"] == "user")
            .map(|e| e["text"].as_str().unwrap_or(""))
            .collect();
        assert_eq!(owner, ["first", "second", "third", "fourth"], "{last}");
    }

    /// The owner's Stop ends the messages waiting behind the run too — a
    /// Stop that let the next one start at once would not have stopped
    /// anything.
    #[tokio::test]
    async fn a_stop_does_not_send_the_waiting_messages() {
        let _home = crate::testenv::HomeGuard::new("stop-waiting");
        let go = Arc::new(tokio::sync::Notify::new());
        let (chat, asked) = chat::test_chat_waiting_counted(go.clone());
        let app = app(chat.clone());
        let key = "stopwait";
        for (text, id) in [("first", "r-0"), ("also this", "r-1")] {
            if id == "r-1" {
                in_flight(&asked, 1).await;
            }
            let sent = app
                .clone()
                .oneshot(json_post(
                    &format!("/api/chat/{key}/send"),
                    serde_json::json!({ "text": text, "request_id": id }).to_string(),
                ))
                .await
                .unwrap();
            assert!(sent.status().is_success(), "{}", sent.status());
        }
        let stopped = body(
            app.clone()
                .oneshot(json_post(&format!("/api/chat/{key}/cancel"), "{}".into()))
                .await
                .unwrap(),
        )
        .await;
        assert_eq!(stopped["cancelled"], true, "{stopped}");
        for _ in 0..300 {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            let v = body(
                app.clone()
                    .oneshot(get(&format!("/api/chat/{key}")))
                    .await
                    .unwrap(),
            )
            .await;
            if v["running"] == false {
                break;
            }
        }
        // Let anything that did start answer, so a wrong turn would show.
        for _ in 0..5 {
            go.notify_one();
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        let last = body(
            app.clone()
                .oneshot(get(&format!("/api/chat/{key}")))
                .await
                .unwrap(),
        )
        .await;
        assert_eq!(last["running"], false, "{last}");
        assert_eq!(last["waiting"], serde_json::json!([]), "{last}");
        let texts: Vec<&str> = last["entries"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| e["kind"] == "user")
            .map(|e| e["text"].as_str().unwrap_or(""))
            .collect();
        assert!(
            !texts.contains(&"also this"),
            "a stopped run's steer was sent: {last}"
        );
        assert_eq!(
            asked.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "no second turn started"
        );
    }

    /// Wait until the model has been sent `n` requests.
    async fn in_flight(asked: &std::sync::atomic::AtomicUsize, n: usize) {
        for _ in 0..500 {
            if asked.load(std::sync::atomic::Ordering::SeqCst) >= n {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        panic!("the model was never sent {n} request(s)");
    }

    /// A page that loads while a run holds the conversation — or a phone
    /// whose stream reconnected mid-run — replaces its transcript with this
    /// read. It used to be empty, and the whole history vanished from the
    /// page for as long as the run lasted (an image edit, on a phone: until
    /// a manual reload after it finished).
    #[tokio::test]
    async fn a_transcript_read_mid_run_returns_the_history_the_run_started_from() {
        let _home = crate::testenv::HomeGuard::new("mid-run-history");
        let go = Arc::new(tokio::sync::Notify::new());
        let chat = chat::test_chat_waiting(go.clone());
        let app = app(chat.clone());
        let key = "midrun";

        // One finished turn: the provider answers once it is let go.
        go.notify_one();
        converse(&app, key, "first question").await;

        // A second turn, held in flight.
        let sent = app
            .clone()
            .oneshot(json_post(
                &format!("/api/chat/{key}/send"),
                serde_json::json!({ "text": "second question" }).to_string(),
            ))
            .await
            .unwrap();
        assert!(sent.status().is_success(), "{}", sent.status());
        let v = body(
            app.clone()
                .oneshot(get(&format!("/api/chat/{key}")))
                .await
                .unwrap(),
        )
        .await;
        assert_eq!(
            v["held_by_run"], true,
            "the second run is not in flight: {v}"
        );
        let texts: Vec<&str> = v["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["text"].as_str().unwrap_or(""))
            .collect();
        assert_eq!(
            texts,
            ["first question", "late", "second question"],
            "a mid-run read must carry the history up to this run's own input"
        );
        // With its taint: history without the chip reads as clean.
        assert!(
            v["taint"].is_object(),
            "a mid-run read dropped the taint: {v}"
        );
        assert_eq!(v["grants"], serde_json::json!([]), "{v}");
        // And with a grant the run announced since it began: a page that
        // reloads mid-run must not get the pre-run set back and lose the
        // grant it was just shown (review of #716).
        chat.announce_for_test(
            key,
            vec![chat::GrantWire {
                path: "/data/papers".into(),
                access: "read",
                source: "approved",
            }],
        )
        .await;
        let v = body(
            app.clone()
                .oneshot(get(&format!("/api/chat/{key}")))
                .await
                .unwrap(),
        )
        .await;
        assert_eq!(
            v["grants"],
            serde_json::json!([{"path": "/data/papers", "access": "read", "source": "approved"}]),
            "a mid-run read served the grants as the run took them: {v}"
        );

        // Released until drained: the first turn's title generation waits on
        // the same provider, and either may take a single permit.
        let release = tokio::spawn(async move {
            loop {
                go.notify_one();
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        });
        let mut settled = None;
        for _ in 0..200 {
            let v = body(
                app.clone()
                    .oneshot(get(&format!("/api/chat/{key}")))
                    .await
                    .unwrap(),
            )
            .await;
            if v["running"] == false && v["held_by_run"] == false {
                settled = Some(v);
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
        release.abort();
        // And once it is over, the read is the whole conversation again —
        // the one the page's re-read at `done` relies on.
        let v = settled.expect("the second run never finished");
        assert_eq!(v["entries"].as_array().unwrap().len(), 4, "{v}");
    }

    /// The chip beside a mid-run history answers for that history: an image
    /// in it arms `private` even though the loop has not yet armed the
    /// conversation for it (it does that inside the run, after `Live` was
    /// built), or the page would draw `[image]` under a clean chip.
    #[tokio::test]
    async fn a_mid_run_read_is_tainted_by_the_history_it_carries() {
        let _home = crate::testenv::HomeGuard::new("mid-run-taint");
        let go = Arc::new(tokio::sync::Notify::new());
        let chat = chat::test_chat_waiting(go.clone());
        let app = app(chat.clone());
        let key = "midrun-taint";

        go.notify_one();
        converse(&app, key, "first question").await;
        chat::test_plant_image(&chat, key).await;

        let sent = app
            .clone()
            .oneshot(json_post(
                &format!("/api/chat/{key}/send"),
                serde_json::json!({ "text": "what is in it?" }).to_string(),
            ))
            .await
            .unwrap();
        assert!(sent.status().is_success(), "{}", sent.status());
        let v = body(
            app.clone()
                .oneshot(get(&format!("/api/chat/{key}")))
                .await
                .unwrap(),
        )
        .await;
        assert_eq!(v["held_by_run"], true, "the run is not in flight: {v}");
        assert!(
            v["entries"].to_string().contains("[image]"),
            "the history does not carry the image: {v}"
        );
        assert_eq!(
            v["taint"]["private"], true,
            "an image under a clean chip: {v}"
        );

        let release = tokio::spawn(async move {
            loop {
                go.notify_one();
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        });
        for _ in 0..200 {
            let v = body(
                app.clone()
                    .oneshot(get(&format!("/api/chat/{key}")))
                    .await
                    .unwrap(),
            )
            .await;
            if v["running"] == false && v["held_by_run"] == false {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
        release.abort();
    }

    /// A reopened transcript runs in the workspace of the chat it was
    /// recorded in, beside that chat's new conversation — and each shows its
    /// own plan. Fails on the old behaviour: keyed by the shared directory,
    /// main's plan was the reopened chat's, and the reverse (2026-10-19).
    #[tokio::test]
    async fn a_reopened_chat_and_main_in_one_workspace_show_their_own_plans() {
        let _home = crate::testenv::HomeGuard::new("plan-reopened");
        let todo = Arc::new(mecha_core::tool::todo::TodoTool::new());
        let chat = chat::test_chat_planned("noted", todo.clone());
        let app = app(chat.clone());
        converse(&app, "main", "an earlier conversation").await;
        let rail = body(app.clone().oneshot(get("/api/sessions")).await.unwrap()).await;
        let earlier = rail["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["key"] == "main")
            .and_then(|r| r["id"].as_str())
            .unwrap()
            .to_string();
        // A restart, then a new conversation under `main`, with a plan.
        chat::test_forget_session(&chat, "main").await;
        converse(&app, "main", "a new conversation").await;
        todo.set_plan_in(
            &mecha_core::tool::todo::PlanKey::Conversation("main".into()),
            mecha_core::tool::todo::Plan {
                goal: None,
                items: vec![mecha_core::tool::todo::TodoItem::new(
                    "main's step",
                    mecha_core::tool::todo::Status::InProgress,
                )],
            },
        );

        let r = app
            .clone()
            .oneshot(json_post(
                "/api/resume",
                serde_json::json!({ "id": earlier }).to_string(),
            ))
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        let reopened = body(r).await["key"].as_str().unwrap().to_string();
        assert_ne!(reopened, "main");
        assert_eq!(
            chat::test_workspace(&chat, &reopened).await,
            chat::test_workspace(&chat, "main").await,
            "the premise: one directory, two conversations"
        );

        let plan_of = |key: String| {
            let app = app.clone();
            async move {
                body(
                    app.oneshot(get(&format!("/api/chat/{key}/todo")))
                        .await
                        .unwrap(),
                )
                .await["todo"]
                    .clone()
            }
        };
        assert_eq!(
            plan_of(reopened.clone()).await,
            serde_json::json!([]),
            "main's plan showed in the reopened chat"
        );
        assert_eq!(plan_of("main".into()).await[0]["content"], "main's step");
    }

    /// The page re-reads the plan on every `todo` result a run streams; this
    /// read is the plan and nothing else, so a mid-run revision does not pay
    /// for the history the transcript read now carries.
    #[tokio::test]
    async fn the_plan_read_carries_the_plan_and_not_the_history() {
        let _home = crate::testenv::HomeGuard::new("plan-read");
        let todo = Arc::new(mecha_core::tool::todo::TodoTool::new());
        let chat = chat::test_chat_planned("noted", todo.clone());
        let app = app(chat.clone());
        converse(&app, "planned", "first question").await;
        // One step, under this session's key and nowhere else: a read that
        // looked the plan up by any other key — its jail included — would
        // come back empty.
        todo.set_plan_in(
            &mecha_core::tool::todo::PlanKey::Conversation("planned".into()),
            mecha_core::tool::todo::Plan {
                goal: None,
                items: vec![mecha_core::tool::todo::TodoItem::new(
                    "draft the reply",
                    mecha_core::tool::todo::Status::InProgress,
                )],
            },
        );

        let plan = body(
            app.clone()
                .oneshot(get("/api/chat/planned/todo"))
                .await
                .unwrap(),
        )
        .await;
        let whole = body(app.clone().oneshot(get("/api/chat/planned")).await.unwrap()).await;
        assert_eq!(
            plan["todo"], whole["todo"],
            "the two reads disagree on the plan"
        );
        assert_eq!(
            plan["todo"][0]["content"], "draft the reply",
            "the plan read did not find the session's plan: {plan}"
        );
        assert_eq!(
            plan.as_object().unwrap().keys().collect::<Vec<_>>(),
            ["todo"],
            "the plan read carries more than the plan: {plan}"
        );

        let missing = app
            .clone()
            .oneshot(get("/api/chat/nobody-here/todo"))
            .await
            .unwrap();
        assert_eq!(missing.status(), StatusCode::NOT_FOUND);
        // An incognito key not open has closed: gone, like the transcript
        // read, and never a 404 that reads as a chat that never existed.
        let closed = app
            .clone()
            .oneshot(get(&format!(
                "/api/chat/{}0123456789abcdef012345/todo",
                super::incognito::KEY_PREFIX
            )))
            .await
            .unwrap();
        assert_eq!(closed.status(), StatusCode::GONE);
    }

    #[tokio::test]
    async fn incognito_refuses_a_model_that_is_not_on_this_machine() {
        let _home = crate::testenv::HomeGuard::new("incognito-cloud");
        let Some(_runtime) = RuntimeDir::new() else {
            return;
        };
        let app = app(chat::test_chat_answering("noted", false));
        let opened = app
            .clone()
            .oneshot(post("/api/incognito", ""))
            .await
            .unwrap();
        assert_eq!(opened.status(), StatusCode::CONFLICT);
        let why = String::from_utf8(to_bytes(opened.into_body(), 10_000).await.unwrap().to_vec())
            .unwrap();
        assert!(why.contains("local model"), "{why}");
    }

    /// A conversation that crosses a switch says which model answered each
    /// run (`follow::Bound::generation`): the corpus pairs an outcome with the
    /// config record before it, so without the second record every turn after
    /// a switch would be credited to the model the chat opened on.
    #[tokio::test]
    async fn a_conversation_that_crosses_a_switch_records_the_model_of_each_turn() {
        let _home = crate::testenv::HomeGuard::new("follow-crossing");
        let chat = chat::test_chat_answering("noted", true);
        let app = app(Arc::clone(&chat));
        converse(&app, "crossing", "first").await;
        chat::test_switch(&chat, "noted", "test-b", true);
        converse(&app, "crossing", "second").await;
        converse(&app, "crossing", "third").await;

        let dir = chat.sessions_dir().to_path_buf();
        let recorded: Vec<Vec<String>> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .filter(|e| e.path().extension().is_some_and(|x| x == "jsonl"))
            .map(|e| {
                mecha_core::session::Session::run_configs(&e.path())
                    .unwrap()
                    .into_iter()
                    .map(|c| c.model)
                    .collect()
            })
            .collect();
        assert_eq!(
            recorded,
            vec![vec!["test".to_string(), "test-b".to_string()]],
            "one record on open, one at the switch — and none for a turn on the same binding"
        );
    }

    /// A chat opened after an outside switch is headed with the model that
    /// will answer it: the page opens a chat (`POST /api/chat/{key}`) before
    /// its first turn follows, and that path headed the session — and wrote
    /// its first record — from `current()`, the model from before the switch
    /// (review of #347).
    #[tokio::test]
    async fn a_chat_opened_after_an_outside_switch_is_headed_with_the_new_model() {
        let _home = crate::testenv::HomeGuard::new("follow-open-header");
        let chat = chat::test_chat_answering("noted", true);
        chat::test_switch_unseen(&chat, "noted", "test-b");
        let app = app(Arc::clone(&chat));
        let opened = app
            .clone()
            .oneshot(post("/api/chat/opened-late", ""))
            .await
            .unwrap();
        assert!(opened.status().is_success(), "{}", opened.status());

        let dir = chat.sessions_dir().to_path_buf();
        let path = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .find(|p| p.extension().is_some_and(|x| x == "jsonl"))
            .expect("opening created a session");
        let header = mecha_core::session::Session::load(&path).unwrap().0;
        assert_eq!(
            header.model, "test-b",
            "headed with the model from before the switch"
        );
        let configs: Vec<String> = mecha_core::session::Session::run_configs(&path)
            .unwrap()
            .into_iter()
            .map(|c| c.model)
            .collect();
        assert_eq!(configs, vec!["test-b".to_string()]);
    }

    /// Incognito's gates are re-derived from the binding each turn runs on,
    /// not kept from the one it opened on: a switch onto a model behind a
    /// cloud URL stops the next turn, as `open_incognito` would have refused it.
    #[tokio::test]
    async fn an_incognito_turn_is_regated_against_the_binding_it_runs_on() {
        let _home = crate::testenv::HomeGuard::new("follow-incognito-regate");
        let Some(_runtime) = RuntimeDir::new() else {
            return;
        };
        let chat = chat::test_chat_answering("noted", true);
        let app = app(Arc::clone(&chat));
        let opened = app
            .clone()
            .oneshot(post("/api/incognito", ""))
            .await
            .unwrap();
        assert_eq!(opened.status(), StatusCode::OK);
        let key = body(opened).await["key"].as_str().unwrap().to_string();
        converse(&app, &key, "first").await;

        chat::test_switch(&chat, "noted", "cloud-model", false);
        let sent = app
            .clone()
            .oneshot(json_post(
                &format!("/api/chat/{key}/send"),
                serde_json::json!({ "text": "second" }).to_string(),
            ))
            .await
            .unwrap();
        assert!(!sent.status().is_success(), "{}", sent.status());
        let why =
            String::from_utf8(to_bytes(sent.into_body(), 10_000).await.unwrap().to_vec()).unwrap();
        assert!(why.contains("local model"), "{why}");
    }

    /// A ComfyUI stand-in for the image leg: answers what `image_generate`
    /// asks, writes the preview into `temp` when a job is submitted (as the
    /// real server does), and records every request — and every file it
    /// wrote, so the test knows the deletion it checks was not vacuous.
    async fn fake_image_server(temp: PathBuf) -> (String, Arc<std::sync::Mutex<Vec<String>>>) {
        use axum::extract::Path as UrlPath;
        use axum::routing::{get, post};
        const PREVIEW: &str = "c_temp_00001_.png";
        let seen = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let log = |seen: &Arc<std::sync::Mutex<Vec<String>>>, line: String| {
            seen.lock().unwrap().push(line);
        };
        let record = move |id: &str| {
            serde_json::json!({ id: {
                "status": {"status_str": "success", "completed": true},
                "outputs": {"out": {"images": [
                    {"filename": PREVIEW, "subfolder": "", "type": "temp"}
                ]}}
            }})
        };
        let (s1, s2, s3, s4) = (seen.clone(), seen.clone(), seen.clone(), seen.clone());
        let app = Router::new()
            .route(
                "/object_info/{node}",
                get(|UrlPath(node): UrlPath<String>| async move {
                    let files = |input: &str, name: &str| {
                        serde_json::json!({ node.clone(): {"input": {"required": {input: [[name], {}]}}}})
                    };
                    axum::Json(match node.as_str() {
                        "UNETLoader" => files("unet_name", mecha_core::sampling::standard_model()),
                        "UnetLoaderGGUF" => files("unet_name", "Qwen-Image-2.1-Q4.gguf"),
                        "CLIPLoader" => files("clip_name", "qwen3vl_8b_w4a8.safetensors"),
                        "VAELoader" => files("vae_name", "qwen_image_2.1_vae_bf16.safetensors"),
                        _ => serde_json::json!({ node.clone(): {"input": {}} }),
                    })
                }),
            )
            .route(
                "/prompt",
                post(move |body: String| async move {
                    log(&s1, format!("POST /prompt {body}"));
                    std::fs::write(temp.join(PREVIEW), b"\x89PNG\r\n\x1a\nfake").unwrap();
                    log(&s1, format!("wrote {PREVIEW}"));
                    let id = serde_json::from_str::<serde_json::Value>(&body)
                        .ok()
                        .and_then(|v| v["prompt_id"].as_str().map(str::to_string))
                        .unwrap_or_else(|| "job-1".into());
                    axum::Json(serde_json::json!({ "prompt_id": id }))
                }),
            )
            .route(
                "/history/{id}",
                get(move |UrlPath(id): UrlPath<String>| async move { axum::Json(record(&id)) }),
            )
            .route(
                "/history",
                post(move |body: String| async move {
                    log(&s2, format!("POST /history {body}"));
                    axum::Json(serde_json::json!({}))
                }),
            )
            .route(
                "/queue",
                get(|| async {
                    axum::Json(serde_json::json!({"queue_running": [], "queue_pending": []}))
                })
                .post(move |body: String| async move {
                    log(&s3, format!("POST /queue {body}"));
                    axum::Json(serde_json::json!({}))
                }),
            )
            .route(
                "/view",
                get(|| async {
                    (
                        [(axum::http::header::CONTENT_TYPE, "image/png")],
                        b"\x89PNG\r\n\x1a\nfake".to_vec(),
                    )
                }),
            )
            .route(
                "/free",
                post(move |body: String| async move {
                    log(&s4, format!("POST /free {body}"));
                    axum::Json(serde_json::json!({}))
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.ok() });
        (url, seen)
    }

    /// What the process logs at the default level (`warn`), captured.
    #[derive(Clone, Default)]
    struct Captured(Arc<std::sync::Mutex<Vec<u8>>>);
    impl std::io::Write for Captured {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    /// `$TMPDIR` pointed at a fresh directory for the guard's life (under
    /// the `HomeGuard` lock, which serialises every test that moves process
    /// environment), so what this process stages there can be scanned.
    struct TmpDir(PathBuf, Option<std::ffi::OsString>);
    impl TmpDir {
        fn new(at: PathBuf) -> Self {
            std::fs::create_dir_all(&at).unwrap();
            let previous = std::env::var_os("TMPDIR");
            std::env::set_var("TMPDIR", &at);
            TmpDir(at, previous)
        }
    }
    impl Drop for TmpDir {
        fn drop(&mut self) {
            match &self.1 {
                Some(v) => std::env::set_var("TMPDIR", v),
                None => std::env::remove_var("TMPDIR"),
            }
        }
    }

    /// The most recent attempt kept, once there are `count` of them.
    fn kept_after(
        store: &mecha_core::attempts::Store,
        count: usize,
    ) -> mecha_core::attempts::Attempt {
        let kept = store.load().unwrap();
        assert_eq!(kept.attempts.len(), count, "{kept:?}");
        kept.attempts.last().unwrap().clone()
    }

    /// An embeddings server for a test: one dimension a word of a small
    /// vocabulary, so two texts are alike by the words they share.
    async fn word_embeddings() -> (String, Arc<std::sync::atomic::AtomicUsize>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let asked = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counted = Arc::clone(&asked);
        const VOCAB: [&str; 6] = ["harbour", "berth", "notice", "fender", "crane", "tide"];
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    return;
                };
                let counted = Arc::clone(&counted);
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut chunk = [0u8; 8192];
                    let body = loop {
                        let n = sock.read(&mut chunk).await.unwrap_or(0);
                        buf.extend_from_slice(&chunk[..n]);
                        let text = String::from_utf8_lossy(&buf).to_string();
                        if let Some(at) = text.find("\r\n\r\n") {
                            let len: usize = text
                                .lines()
                                .find_map(|l| {
                                    l.to_ascii_lowercase()
                                        .strip_prefix("content-length:")
                                        .map(|v| v.trim().parse().unwrap())
                                })
                                .unwrap_or(0);
                            if buf.len() >= at + 4 + len {
                                break text[at + 4..].to_string();
                            }
                        }
                        if n == 0 {
                            return;
                        }
                    };
                    // Which model is served, asked first: a stranger's
                    // name, so the inputs are worded the Qwen3/harrier way.
                    if buf.starts_with(b"GET ") {
                        let reply = r#"{"data":[{"id":"word-embeddings"}]}"#;
                        let _ = sock
                            .write_all(format!("HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{reply}", reply.len()).as_bytes())
                            .await;
                        return;
                    }
                    // Only embedding requests are counted as asked.
                    counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
                    let data: Vec<serde_json::Value> = v["input"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|s| {
                            let text = s.as_str().unwrap().to_lowercase();
                            let mut e: Vec<f32> = VOCAB
                                .iter()
                                .map(|w| if text.contains(w) { 1.0 } else { 0.0 })
                                .collect();
                            e.push(0.1);
                            serde_json::json!({ "embedding": e })
                        })
                        .collect();
                    let reply = serde_json::json!({ "data": data }).to_string();
                    let _ = sock
                        .write_all(format!("HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{reply}", reply.len()).as_bytes())
                        .await;
                });
            }
        });
        (format!("http://127.0.0.1:{port}"), asked)
    }

    #[cfg(feature = "memory-prototype")]
    fn work_entry(
        session: &str,
        name: &str,
        text: &str,
        untrusted: bool,
    ) -> mecha_core::work_notes::Pass {
        use mecha_core::{
            agent::Taint,
            message::Message,
            session::Record,
            work_notes::{Kept, Writer},
        };
        let transcript = [
            Record::Message(Message::user("Check the gate.")),
            Record::Taint(Taint {
                private: false,
                untrusted,
            }),
        ]
        .map(|r| serde_json::to_string(&r).unwrap())
        .join("\n");
        Writer::new(session,&transcript,&Kept::default()).unwrap().finish(
            &serde_json::json!({"operations":[{"op":"add","name":name,"kind":"open","text":text,"source":{"message":0}}]}).to_string(),
            chrono::Utc::now())
    }

    #[cfg(feature = "memory-prototype")]
    #[tokio::test]
    async fn work_notes_never_make_a_clean_chat_untrusted() {
        use mecha_core::{
            memory_home, memory_session::SessionMemory, session::Session, tool::spans,
        };
        mecha_core::session::ignore_kind_env_for_tests();
        let home = crate::testenv::HomeGuard::new("notes-clean");
        let memory =
            SessionMemory::open_for_recovery(&memory_home::initialize(&home.dir).unwrap()).unwrap();
        memory
            .retain_notes(&work_entry(
                "old",
                "Harbour berth",
                "Repair the stone gate",
                true,
            ))
            .unwrap();
        let (embed, _) = word_embeddings().await;
        let chat = chat::test_chat_recalling("Noted.", &embed, true, true);
        chat::test_recall_refreshed(&chat).await;
        let app = app(chat.clone());
        converse(&app, "main", "check the harbour berth").await;
        let path = chat::test_transcript(&chat, "main").await;
        let first = Session::load(&path).unwrap().1;
        assert!(!first.taint.untrusted && !first.taint.private);
        assert!(!first
            .messages
            .iter()
            .any(|m| m.text().contains("stone gate")));
        let counts = spans::standing(chat.sessions_dir().parent().unwrap())
            .unwrap()
            .unwrap();
        assert_eq!(counts.notes_withheld, Some(1));
        memory
            .retain_notes(&work_entry(
                "clean",
                "Crane tide",
                "Check the silver pin",
                false,
            ))
            .unwrap();
        chat::test_recall_refreshed(&chat).await;
        converse(&app, "main", "check the crane tide").await;
        let second = Session::load(&path).unwrap().1;
        assert!(!second.taint.untrusted && second.taint.private);
        assert!(second.messages.iter().flat_map(|m|&m.content).any(|b|matches!(b,
            mecha_core::message::Block::Text{text} if text.starts_with(spans::OWN_DELIVERY_STEM) && text.contains("silver pin") && !text.contains("untrusted-content"))));
    }

    #[cfg(feature = "memory-prototype")]
    #[tokio::test]
    async fn work_notes_use_live_taint_at_both_web_searches() {
        use mecha_core::{
            memory_home, memory_session::SessionMemory, session::Session, tool::spans,
        };
        mecha_core::session::ignore_kind_env_for_tests();
        let home = crate::testenv::HomeGuard::new("notes-web");
        let memory =
            SessionMemory::open_for_recovery(&memory_home::initialize(&home.dir).unwrap()).unwrap();
        memory
            .retain_notes(&work_entry(
                "old",
                "Harbour berth",
                "Repair the stone gate",
                true,
            ))
            .unwrap();
        memory
            .retain_notes(&work_entry(
                "second",
                "Crane tide",
                "Fit the copper latch",
                true,
            ))
            .unwrap();
        let (embed, _) = word_embeddings().await;
        let chat = chat::test_lookup(false, Some(&embed));
        chat::test_recall_refreshed(&chat).await;
        let app = app(chat.clone());
        let ask = "check the harbour berth";
        converse(&app, "main", ask).await;
        let path = chat::test_transcript(&chat, "main").await;
        let read = || Session::load(&path).unwrap().1;
        let first = read();
        let delivery = |c: &mecha_core::agent::Conversation, stem: &str, body: &str| {
            c.messages.iter().flat_map(|m| &m.content).any(|block|matches!(block,
                mecha_core::message::Block::Text{text} if text.starts_with(stem) &&
                text.contains("<untrusted-content") && text.contains(body) && text.contains("</untrusted-content>")))
        };
        assert!(!first
            .messages
            .iter()
            .any(|m| m.text().contains("stone gate")));
        assert!(
            delivery(&first, spans::CUE_STEM, "copper latch"),
            "{:?}",
            first.messages
        );
        assert!(first.taint.untrusted && first.taint.private);
        converse(&app, "main", ask).await;
        let second = read();
        assert!(
            delivery(&second, spans::DELIVERY_STEM, "stone gate"),
            "{:?}",
            second.messages
        );
        assert!(second.taint.untrusted && second.taint.private);
        assert_eq!(
            second
                .messages
                .iter()
                .filter(|m| m.text().contains("copper latch"))
                .count(),
            1
        );
        // The same post-call search in an already untrusted conversation.
        memory
            .retain_notes(&work_entry(
                "third",
                "Crane tide",
                "Inspect the glass panel",
                true,
            ))
            .unwrap();
        chat::test_recall_refreshed(&chat).await;
        converse(&app, "main", "any updates").await;
        assert!(delivery(&read(), spans::CUE_STEM, "glass panel"));
    }

    #[cfg(feature = "memory-prototype")]
    #[tokio::test]
    async fn work_notes_follow_live_switches_and_the_encrypted_fold_without_refresh() {
        use mecha_core::{
            feature::{set_switch, Feature},
            memory_home,
            memory_session::SessionMemory,
            session::{Mark, MarkAction, Marks, Session},
            tool::{spans, Tool, ToolCtx},
        };
        let home = crate::testenv::HomeGuard::new("notes-fold");
        let (embed, _) = word_embeddings().await;
        let index = spans::Spans::shared(
            spans::dir_in(&home.dir),
            home.dir.join("sessions"),
            mecha_core::embed::Embedder::new(&embed).unwrap(),
        );
        let mut cfg = mecha_core::config::Config::default();
        for f in [Feature::Memory, Feature::WorkNotes, Feature::Recall] {
            set_switch(&mut cfg, f, true);
        }
        let memory =
            SessionMemory::open_for_recovery(&memory_home::initialize(&home.dir).unwrap()).unwrap();
        let old = work_entry("early", "Harbour berth", "Replace the timber panel", false);
        let id = old.records[0].entry.id.clone();
        memory.retain_notes(&old).unwrap();
        chat::configure_notes(&index, &cfg);
        index.refresh().await.unwrap();
        let found = || async {
            let input = spans::from_the_door(
                spans::delivery_input("harbour berth"),
                &Session::new_id(),
                Default::default(),
            );
            index
                .call(input, &ToolCtx::default())
                .await
                .unwrap()
                .content
                .contains("timber panel")
        };
        assert!(found().await);
        for switch in [Feature::Recall, Feature::WorkNotes, Feature::Memory] {
            for on in [false, true] {
                set_switch(&mut cfg, switch, on);
                chat::configure_notes(&index, &cfg);
                assert_eq!(found().await, on, "{switch:?}");
            }
        }
        for action in [MarkAction::Experiment, MarkAction::Unmark] {
            Marks::append(
                &Session::default_dir().unwrap(),
                &Mark {
                    session_id: "early".into(),
                    action,
                    at: chrono::Utc::now(),
                    reason: None,
                },
            )
            .unwrap();
            assert_eq!(found().await, action == MarkAction::Unmark);
        }
        for close in [false, true] {
            let session = if close { "close" } else { "replace" };
            let mut next = work_entry(session, "Harbour berth", "New panel now fitted", false);
            let entry = &mut next.records[0].entry;
            if close {
                entry.closes = Some(id.clone());
            } else {
                entry.supersedes = Some(id.clone());
            }
            memory.retain_notes(&next).unwrap();
            assert!(!found().await, "close={close}");
            memory.forget_session(session).unwrap();
            assert!(found().await);
        }
        memory.forget_session("early").unwrap();
        assert!(!found().await);
    }

    /// Recall, end to end through the web chat's own turn: what the owner
    /// said in one chat is handed to a later chat whose ask is close to it,
    /// in that turn's own message, as the harness speaking and on record;
    /// a chat is not handed its own words; and with the switch off none of
    /// it happens.
    #[tokio::test]
    async fn what_was_said_in_one_chat_is_handed_to_a_later_one_that_bears_on_it() {
        use mecha_core::tool::spans;
        // Measured the same in a suite run under the test mark: a chat
        // recorded as a test is not history, and the test would otherwise
        // stop after finding nothing indexed.
        mecha_core::session::ignore_kind_env_for_tests();
        let _home = crate::testenv::HomeGuard::new("recall");
        let handed = |path: &std::path::Path| -> Vec<String> {
            mecha_core::session::Session::messages_ever(&std::fs::read_to_string(path).unwrap())
                .iter()
                .flat_map(|m| m.content.clone())
                .filter_map(|b| match b {
                    mecha_core::message::Block::Text { text }
                        if text.starts_with(spans::OWN_DELIVERY_STEM) =>
                    {
                        Some(text)
                    }
                    _ => None,
                })
                .collect()
        };
        for on in [true, false] {
            // A server, and its count, of each half's own. Shared, the pass
            // and searches the first half spawned and does not wait on could
            // still be asking it while the second half counts, and "no
            // warming with the switch off" failed on work the switch-on half
            // left running (CI on #892 and #893, 2026-11-17).
            let (embed, asked) = word_embeddings().await;
            let chat = chat::test_chat_recalling("Noted.", &embed, on, false);
            let app = app(chat.clone());
            // A page opening a chat has the embeddings server asked for
            // before anything is written, and only with the switch on.
            let before = asked.load(std::sync::atomic::Ordering::SeqCst);
            let _ = app.clone().oneshot(get("/api/chat/first")).await.unwrap();
            for _ in 0..100 {
                if asked.load(std::sync::atomic::Ordering::SeqCst) > before {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
            assert_eq!(
                asked.load(std::sync::atomic::Ordering::SeqCst) > before,
                on,
                "warming with the switch {on}"
            );
            converse(
                &app,
                "first",
                "the harbour berth notice says the fender line is condemned",
            )
            .await;
            let first = chat::test_transcript(&chat, "first").await;
            // Nothing earlier to be handed, and never its own words.
            assert!(handed(&first).is_empty());
            // An earlier chat that read something from outside, closer to the
            // later ask than the owner's own words are: its record must not
            // reach a chat, which is the door's to see to and not only the
            // tool's.
            {
                use mecha_core::message::{Block, Message};
                use mecha_core::session::{Record, Session, SessionKind, SessionMeta};
                let read = Session::create(
                    chat.sessions_dir(),
                    SessionMeta {
                        id: Session::new_id(),
                        created_at: chrono::Utc::now(),
                        provider: "fixture".into(),
                        model: "fixture".into(),
                        workspace: chat.sessions_dir().to_path_buf(),
                        title: None,
                        kind: Some(SessionKind::Web),
                    },
                )
                .unwrap();
                for message in [
                    Message::user("look up the tide"),
                    Message::assistant(vec![Block::ToolUse {
                        id: "t1".into(),
                        name: "fetch_page".into(),
                        input: serde_json::json!({}),
                    }]),
                    Message::tool_results(vec![Block::ToolResult {
                        tool_use_id: "t1".into(),
                        content: "harbour berth notice: tide gauge crane closed".into(),
                        is_error: false,
                    }]),
                ] {
                    read.append(&Record::Message(message)).unwrap();
                }
                read.append(&Record::Taint(mecha_core::agent::Taint {
                    private: false,
                    untrusted: true,
                }))
                .unwrap();
            }
            let (covered, _) = chat::test_recall_refreshed(&chat).await;
            assert_eq!(covered, 2);
            converse(&app, "second", "which harbour berth had a notice").await;
            let second = chat::test_transcript(&chat, "second").await;
            let got = handed(&second);
            if on {
                assert_eq!(got.len(), 1, "{got:?}");
                assert!(got[0].contains("the fender line is condemned"), "{got:?}");
                assert!(!got[0].contains("tide gauge"), "{got:?}");
                // The owner's own words, out of a chat nothing from outside
                // entered: handed over without an envelope, and the chat it
                // went to is none the less clean for it.
                assert!(!got[0].contains("untrusted-content"), "{got:?}");
                let (_, after) = mecha_core::session::Session::load(&second).unwrap();
                assert!(!after.taint.untrusted && after.taint.private);
                // The chat that was told nothing is left as it was: asking
                // the index is not what marks a conversation.
                let (_, before) = mecha_core::session::Session::load(&first).unwrap();
                assert!(
                    !before.taint.private,
                    "an empty search marked the chat private"
                );
            } else {
                assert!(got.is_empty(), "{got:?}");
            }
        }
    }

    /// Corrections, end to end through the web chat's own turn: a turn that
    /// used a tool is kept as an attempt; once the owner has judged it, a
    /// later turn with a like ask is told when it has used the same tool,
    /// in the message carrying that tool's result; what it was told is on
    /// record; and with the switch off none of it happens.
    #[tokio::test]
    async fn a_judged_attempt_is_named_in_a_later_turn_that_retraces_it() {
        use mecha_core::attempts;
        let _home = crate::testenv::HomeGuard::new("corrections");
        let chat = chat::test_chat_looking_up(true);
        let off = chat::test_chat_looking_up(false);
        let silent = app(off.clone());
        let app = app(chat.clone());
        converse(&app, "main", "when does the harbour office berth open").await;
        let store = attempts::Store::in_dir(chat.attempts_dir());
        let kept = store.load().unwrap();
        // A session marked as a test is not the owner's work: nothing of it
        // is kept, which is all there is to check under the mark.
        if mecha_core::session::SessionKind::test_override().is_some() {
            assert!(kept.attempts.is_empty(), "{kept:?}");
            return;
        }
        assert_eq!(kept.attempts.len(), 1, "{kept:?}");
        let first = kept.attempts[0].clone();
        assert_eq!(first.calls.len(), 1);
        assert_eq!(first.calls[0].tool, "schedule_lookup");
        // Nobody has judged it: a like ask is told nothing.
        converse(&app, "main", "when does the harbour office crane open").await;
        let path = chat::test_transcript(&chat, "main").await;
        let cues = |path: &std::path::Path| {
            std::fs::read_to_string(path)
                .unwrap()
                .matches("has now used the tools an earlier attempt used")
                .count()
        };
        assert_eq!(cues(&path), 0);

        // A judged attempt whose ask is like this one, in a chat that never
        // reaches the point it was judged at (it had also used a tool this
        // chat does not have): the chat is told nothing, so it holds
        // nothing of the owner's from elsewhere and is not marked private.
        let second = kept_after(&store, 2);
        store
            .judge(&[attempts::Verdict {
                key: second.key.clone(),
                session: second.session.clone(),
                turn: second.turn,
                good: false,
                source: attempts::Source::Steer,
                tool: None,
                why: Some("radio the pilot boat first".into()),
                before: vec!["schedule_lookup".into(), "harbour_radio".into()],
                about: "message:6".into(),
                when: "t".into(),
            }])
            .unwrap();
        converse(&app, "side", "when does the harbour office gate open").await;
        let side = chat::test_transcript(&chat, "side").await;
        let side_text = std::fs::read_to_string(&side).unwrap();
        assert!(
            !side_text.contains("radio the pilot boat first"),
            "{side_text}"
        );
        let side = mecha_core::session::Session::read(&side).unwrap();
        assert!(
            !side.convo.taint.private,
            "a chat that matched and was told nothing is marked private"
        );

        // The owner's verdict on the first attempt, as an act of theirs
        // would be joined: against the call that had worked by then.
        store
            .judge(&[attempts::Verdict {
                key: first.key.clone(),
                session: first.session.clone(),
                turn: first.turn,
                good: false,
                source: attempts::Source::Steer,
                tool: None,
                why: Some("ask the harbour master, not the schedule".into()),
                before: vec!["schedule_lookup".into()],
                about: "message:2".into(),
                when: "t".into(),
            }])
            .unwrap();
        converse(&app, "main", "when does the harbour office slip open").await;
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(cues(&path), 1, "{text}");
        assert!(
            text.contains("ask the harbour master, not the schedule"),
            "{text}"
        );
        // Beside the result of the call that retraced it, and the
        // conversation now holds the owner's earlier words: private.
        let t = mecha_core::session::Session::read(&path).unwrap();
        let told = t
            .convo
            .messages
            .iter()
            .find(|m| {
                m.content.iter().any(|b| {
                    matches!(b, mecha_core::message::Block::Text { text }
                        if text.starts_with(attempts::CUE_STEM))
                })
            })
            .expect("the cue is in no message");
        assert!(told
            .content
            .iter()
            .any(|b| matches!(b, mecha_core::message::Block::ToolResult { .. })));
        assert!(t.convo.taint.private && !t.convo.taint.untrusted);
        // What was handed over is on record, and the cue is never mined as
        // the owner's own turn.
        let kept = store.load().unwrap();
        assert_eq!(
            (kept.attempts.len(), kept.handed),
            (4, 1),
            "{kept:?}\n{text}"
        );
        assert!(kept.attempts.iter().all(|a| !a.asked.contains("harness")));

        // Switched off: nothing is kept and nothing is said.
        converse(&silent, "main", "when does the harbour office berth open").await;
        assert!(attempts::Store::in_dir(off.attempts_dir())
            .load()
            .unwrap()
            .attempts
            .is_empty());
    }

    /// A kept chat's picture is drawn past its turn (§5.4): the turn answers
    /// "being made" and ends, the picture lands where its call is, on file,
    /// and the next turn takes the note that it arrived.
    #[tokio::test]
    async fn a_kept_chats_picture_lands_after_its_turn() {
        let _home = crate::testenv::HomeGuard::new("late-picture");
        let server_temp = std::env::temp_dir().join(format!("mecha-late-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&server_temp).unwrap();
        let (url, _) = fake_image_server(server_temp.clone()).await;
        let chat = chat::test_chat_drawing(
            "a lighthouse",
            mecha_core::imagegen::ImageConfig {
                url,
                min_available_mb: 0,
                unload_after_secs: 0,
                server_temp_dir: Some(server_temp.clone()),
                ..Default::default()
            },
        );
        let app = app(chat.clone());
        converse(&app, "main", "draw a lighthouse").await;
        let path = chat::test_transcript(&chat, "main").await;
        let result = |path: &std::path::Path| {
            mecha_core::session::Session::read(path)
                .unwrap()
                .convo
                .messages
                .iter()
                .flat_map(|m| m.content.clone())
                .find_map(|b| match b {
                    mecha_core::message::Block::ToolResult { content, .. } => Some(content),
                    _ => None,
                })
                .unwrap()
        };
        let mut landed = String::new();
        for _ in 0..400 {
            landed = result(&path);
            if landed.starts_with("image: ") {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
        assert!(landed.starts_with("image: images/"), "{landed}");
        let t = mecha_core::session::Session::read(&path).unwrap();
        assert_eq!(t.pending_notes.len(), 1, "the next turn is owed the news");

        converse(&app, "main", "is it done?").await;
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(
            text.contains(r#""record":"notes""#)
                && text.contains("has finished since your last reply"),
            "the next turn was not told"
        );
        let after = mecha_core::session::Session::read(&path).unwrap();
        assert!(after.pending_notes.is_empty(), "{:?}", after.pending_notes);
        std::fs::remove_dir_all(server_temp).ok();
    }

    /// The assistant chat's queue panel, through its routes: the transcript
    /// carries the line, a reorder moves the waiting pictures and returns the
    /// line, and a stale order changes nothing (review of #607).
    #[tokio::test]
    async fn the_assistant_chats_queue_is_read_and_reordered_through_its_routes() {
        let _home = crate::testenv::HomeGuard::new("queue-routes");
        let chat = chat::test_chat_answering("hi", true);
        let app = app(chat.clone());
        converse(&app, "main", "hello").await;
        let stops: Vec<_> = ["c1", "c2", "c3"]
            .into_iter()
            .map(|id| chat::test_job_out_as(&chat, "main", id))
            .collect();
        let ids = |v: &serde_json::Value| -> Vec<String> {
            v.as_array()
                .unwrap()
                .iter()
                .map(|i| i["call_id"].as_str().unwrap().to_string())
                .collect()
        };
        let t = body(app.clone().oneshot(get("/api/chat/main")).await.unwrap()).await;
        assert_eq!(ids(&t["queue"]), ["c1", "c2", "c3"]);
        let moved = body(
            app.clone()
                .oneshot(json_post(
                    "/api/chat/main/jobs/order",
                    serde_json::json!({ "order": ["c3", "c2"] }).to_string(),
                ))
                .await
                .unwrap(),
        )
        .await;
        assert_eq!(moved["moved"], true);
        assert_eq!(ids(&moved["queue"]), ["c1", "c3", "c2"]);
        let stale = body(
            app.clone()
                .oneshot(json_post(
                    "/api/chat/main/jobs/order",
                    serde_json::json!({ "order": ["c2"] }).to_string(),
                ))
                .await
                .unwrap(),
        )
        .await;
        assert_eq!(stale["moved"], false);
        assert_eq!(ids(&stale["queue"]), ["c1", "c3", "c2"]);
        for stop in stops {
            stop.cancel();
        }
    }

    /// A conversation whose picture is still being drawn is not let go of —
    /// archived, deleted or handed over — until it lands or is stopped: the
    /// result lands in this process's copy (review of #583).
    #[tokio::test]
    async fn a_chat_with_a_picture_out_is_not_released() {
        let _home = crate::testenv::HomeGuard::new("release-with-job");
        let chat = chat::test_chat_answering("hi", true);
        let app = app(chat.clone());
        converse(&app, "main", "hello").await;
        let id = mecha_core::session::Session::read(&chat::test_transcript(&chat, "main").await)
            .unwrap()
            .meta
            .id;
        let stop = chat::test_job_out(&chat, "main");
        assert!(chat.release_recorded(&id).await.is_err());
        stop.cancel();
        for _ in 0..200 {
            if chat.release_recorded(&id).await.is_ok() {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        panic!("released only while the picture was out");
    }

    #[tokio::test]
    async fn an_incognito_picture_leaves_nothing_here_or_on_the_image_server() {
        let home = crate::testenv::HomeGuard::new("incognito-image");
        let Some(runtime) = RuntimeDir::new() else {
            return;
        };
        const CANARY: &str = "KUMQUAT-9911";
        let tmp = TmpDir::new(runtime.0.join("tmpdir"));
        // The image server's temp directory, in RAM as comfyui.service's is.
        let server_temp = runtime.0.join("comfy-temp");
        std::fs::create_dir_all(&server_temp).unwrap();
        let (url, seen) = fake_image_server(server_temp.clone()).await;
        // The default level, as journald gets it.
        let logs = Captured::default();
        let writer = logs.clone();
        let _logging = tracing::subscriber::set_default(
            tracing_subscriber::fmt()
                .with_max_level(tracing::Level::WARN)
                .with_ansi(false)
                .with_writer(move || writer.clone())
                .finish(),
        );

        let chat = chat::test_chat_drawing(
            &format!("a shop sign that reads {CANARY}"),
            mecha_core::imagegen::ImageConfig {
                url,
                min_available_mb: 0,
                unload_after_secs: 0,
                server_temp_dir: Some(server_temp.clone()),
                ..Default::default()
            },
        );
        let app = app(chat.clone());
        let opened = app
            .clone()
            .oneshot(post("/api/incognito", ""))
            .await
            .unwrap();
        assert_eq!(opened.status(), StatusCode::OK);
        let key = body(opened).await["key"].as_str().unwrap().to_string();
        converse(&app, &key, "draw the sign").await;
        // Drawn inside the turn, never deferred: an incognito chat keeps no
        // record to land a late result in, so its run gets no sink (§2.5) —
        // deferred, this would read "being made" for good.
        let drawn = chat::test_first_result(&chat, &key).await.unwrap();
        assert!(drawn.starts_with("image: images/"), "{drawn}");

        // While open: the picture is in the room, and the server has already
        // been asked to forget the job and has lost its preview.
        let room = chat.room_of(&key).await.unwrap();
        let files: Vec<String> = std::fs::read_dir(room.workspace.join("images"))
            .map(|d| {
                d.flatten()
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default();
        let pictures: Vec<&String> = files.iter().filter(|n| n.ends_with(".png")).collect();
        assert_eq!(
            pictures.len(),
            1,
            "the picture landed in the room: {files:?}"
        );
        // Its manifest is in the room beside it — and goes with the room,
        // which the close below checks for every file, not just the picture.
        assert_eq!(files.len(), 2, "the picture and its manifest: {files:?}");
        let seen = seen.lock().unwrap().clone();
        let submitted = seen.iter().find(|l| l.starts_with("POST /prompt")).unwrap();
        assert!(
            submitted.contains(CANARY),
            "the drawing reached the server: {submitted}"
        );
        let id = serde_json::from_str::<serde_json::Value>(
            submitted.trim_start_matches("POST /prompt "),
        )
        .unwrap()["prompt_id"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(
            seen.iter()
                .any(|l| l.starts_with("POST /history") && l.contains(&id)),
            "the job's record, prompt and all, stayed on the server: {seen:?}"
        );
        assert!(
            seen.iter().any(|l| l == "wrote c_temp_00001_.png"),
            "the server never wrote a preview, so its deletion proves nothing"
        );
        assert!(
            !server_temp.join("c_temp_00001_.png").exists(),
            "the server's preview stayed in its temp directory"
        );
        assert!(
            mecha_core::imagegen::read_trail(&room.image_trail)
                .contains(&mecha_core::imagegen::TrailEntry::Job(id.clone())),
            "the job was not recorded where a sweep would find it"
        );

        // End: nothing anywhere this process writes, at any level journald sees.
        let ended = app
            .clone()
            .oneshot(post(&format!("/api/incognito/{key}/end"), ""))
            .await
            .unwrap();
        assert_eq!(ended.status(), StatusCode::NO_CONTENT);
        assert!(!room.root.exists(), "the room, picture and trail, is gone");
        for (what, dir) in [
            ("the mecha home", &home.dir),
            ("$TMPDIR", &tmp.0),
            ("the runtime directory", &runtime.0),
        ] {
            assert!(
                files_containing(dir, CANARY).is_empty(),
                "{what} holds the canary: {:?}",
                files_containing(dir, CANARY)
            );
        }
        // The capture is live — a warning from this thread lands in it — so
        // its silence about the canary means something.
        tracing::warn!("capture-probe");
        let logged = String::from_utf8_lossy(&logs.0.lock().unwrap()).to_string();
        assert!(
            logged.contains("capture-probe"),
            "the log capture saw nothing"
        );
        assert!(
            !logged.contains(CANARY),
            "the default log level carries it: {logged}"
        );
    }

    #[tokio::test]
    async fn an_open_page_keeps_the_chat_and_a_closed_chat_answers_gone() {
        let _home = crate::testenv::HomeGuard::new("incognito-alive");
        let Some(_runtime) = RuntimeDir::new() else {
            return;
        };
        let chat = chat::test_chat_answering("noted", true);
        let app = app(chat.clone());
        let opened = app
            .clone()
            .oneshot(post("/api/incognito", ""))
            .await
            .unwrap();
        let key = body(opened).await["key"].as_str().unwrap().to_string();
        // Aged past the idle limit, then pinged by the open page: kept.
        let room = chat.room_of(&key).await.unwrap();
        room.backdate(incognito::IDLE + std::time::Duration::from_secs(60));
        let alive = app
            .clone()
            .oneshot(post(&format!("/api/incognito/{key}/alive"), ""))
            .await
            .unwrap();
        assert_eq!(alive.status(), StatusCode::NO_CONTENT);
        assert_eq!(
            chat.reap_idle_incognito().await,
            0,
            "a pinged chat is in use"
        );
        // Ended: the ping says so, and so does every ordinary door.
        app.clone()
            .oneshot(post(&format!("/api/incognito/{key}/end"), ""))
            .await
            .unwrap();
        for uri in [
            format!("/api/incognito/{key}/alive"),
            format!("/api/chat/{key}"),
        ] {
            let r = app.clone().oneshot(post(&uri, "")).await.unwrap();
            assert_eq!(r.status(), StatusCode::GONE, "{uri}");
        }
        // The read too, so the page shows the gone screen rather than an error.
        let read = app
            .clone()
            .oneshot(get(&format!("/api/chat/{key}")))
            .await
            .unwrap();
        assert_eq!(read.status(), StatusCode::GONE);
        let ordinary = app
            .clone()
            .oneshot(post("/api/incognito/main/alive", ""))
            .await
            .unwrap();
        assert_eq!(ordinary.status(), StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn end_is_only_for_an_open_incognito_chat() {
        let _home = crate::testenv::HomeGuard::new("incognito-end");
        let app = app(chat::test_chat());
        let ordinary = app
            .clone()
            .oneshot(post("/api/incognito/main/end", ""))
            .await
            .unwrap();
        assert_eq!(ordinary.status(), StatusCode::BAD_REQUEST);
        let unknown = app
            .clone()
            .oneshot(post(
                &format!("/api/incognito/{}/end", incognito::new_key()),
                "",
            ))
            .await
            .unwrap();
        assert_eq!(unknown.status(), StatusCode::GONE);
    }

    #[tokio::test]
    async fn mutations_require_a_non_simple_header_before_any_handler_runs() {
        let _home = crate::testenv::HomeGuard::new("web-csrf");
        let chat = chat::test_chat();
        let app = app(Arc::clone(&chat));
        for uri in [
            "/api/chat/main/upload?name=x.txt",
            "/api/outbox/known-id/approve",
            "/api/chat/main/cancel",
            "/api/settings/charter",
        ] {
            let mut req = post(uri, "forged");
            req.headers_mut().remove("x-mecha-request");
            req.headers_mut()
                .insert("content-type", HeaderValue::from_static("text/plain"));
            req.headers_mut().insert(
                "origin",
                HeaderValue::from_static("https://untrusted.example"),
            );
            req.headers_mut()
                .insert("sec-fetch-site", HeaderValue::from_static("cross-site"));
            assert_eq!(
                app.clone().oneshot(req).await.unwrap().status(),
                StatusCode::FORBIDDEN,
                "{uri}"
            );
        }
        // The evidence no handler ran: no workspace where this door would
        // have made one (review of #471), nor under the moved home.
        assert!(!chat.work_dir().join("main").exists());
        assert!(!mecha_core::work::producer_dir("web")
            .unwrap()
            .join("main")
            .exists());
        // Non-browser clients may omit Fetch Metadata, but still need the
        // custom header. A foreign browser context is refused even with it.
        for (intent, site, expected) in [
            (None, None, StatusCode::FORBIDDEN),
            (Some("wrong"), Some("same-origin"), StatusCode::FORBIDDEN),
            (Some("1"), Some("same-site"), StatusCode::FORBIDDEN),
            (Some("1"), Some("cross-site"), StatusCode::FORBIDDEN),
            (Some("1"), Some("same-origin"), StatusCode::NOT_FOUND),
            (Some("1"), None, StatusCode::NOT_FOUND),
        ] {
            // Disabled voice offers return 404 once the guard admits them;
            // this route exercises raw bytes without a JSON extractor.
            let mut req = post("/api/offer", "{}");
            req.headers_mut().remove("x-mecha-request");
            if let Some(value) = intent {
                req.headers_mut()
                    .insert("x-mecha-request", HeaderValue::from_static(value));
            }
            if let Some(value) = site {
                req.headers_mut()
                    .insert("sec-fetch-site", HeaderValue::from_static(value));
            }
            assert_eq!(app.clone().oneshot(req).await.unwrap().status(), expected);
        }
        let req = Request::builder()
            .method("OPTIONS")
            .uri("/api/chat/main/upload?name=x")
            .header(TAILSCALE_LOGIN, "owner@example.com")
            .header("origin", "https://untrusted.example")
            .header("access-control-request-method", "POST")
            .header("access-control-request-headers", "x-mecha-request")
            .body(Body::empty())
            .unwrap();
        let response = app.oneshot(req).await.unwrap();
        assert!(!response
            .headers()
            .contains_key("access-control-allow-origin"));
    }

    #[tokio::test]
    async fn uploads_cannot_follow_symlinks_or_overwrite_an_existing_file() {
        let home = crate::testenv::HomeGuard::new("web-file-jail");
        let chat = chat::test_chat();
        let app = app(Arc::clone(&chat));
        let ws = chat.session_workspace("main").unwrap();
        let outside = home.dir.join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        std::os::unix::fs::symlink(&outside, ws.join("inbox")).unwrap();
        let response = app
            .clone()
            .oneshot(post("/api/chat/main/upload?name=x.txt", "probe"))
            .await
            .unwrap();
        assert!(!response.status().is_success());
        assert!(!outside.join("x.txt").exists());
        std::fs::remove_file(ws.join("inbox")).unwrap();
        std::fs::create_dir(ws.join("inbox")).unwrap();
        std::os::unix::fs::symlink(outside.join("x.txt"), ws.join("inbox/x.txt")).unwrap();
        let response = app
            .clone()
            .oneshot(post("/api/chat/main/upload?name=x.txt", "first"))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let first = body(response).await;
        assert!(!outside.join("x.txt").exists());
        let response = app
            .oneshot(post("/api/chat/main/upload?name=x.txt", "second"))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let second = body(response).await;
        assert_ne!(first["path"], second["path"]);
        assert_eq!(
            std::fs::read_to_string(ws.join(first["path"].as_str().unwrap())).unwrap(),
            "first"
        );
    }

    #[tokio::test]
    async fn downloading_from_an_unknown_chat_creates_no_session_or_workspace() {
        let home = crate::testenv::HomeGuard::new("web-read-creates-nothing");
        let chat = chat::test_chat();
        let app = app(Arc::clone(&chat));
        let request = Request::builder()
            .uri("/api/chat/unknown/file?path=x.txt")
            .header(TAILSCALE_LOGIN, "owner@example.com")
            .body(Body::empty())
            .unwrap();
        assert_eq!(
            app.oneshot(request).await.unwrap().status(),
            StatusCode::NOT_FOUND
        );
        // Where this door would have made them (#471), and the moved home.
        assert!(!chat.work_dir().join("unknown").exists());
        assert!(!chat.sessions_dir().exists());
        assert!(!home.dir.join("work/web/unknown").exists());
        assert!(!home.dir.join("sessions").exists());
    }

    /// The owner's `/grant` and `/revoke` from the web: the response, every
    /// later page read, and the transcript all agree, and a revoke is in the
    /// file at once — before any run — so a restart of `serve` cannot bring
    /// the grant back. A path `admit` refuses and an unknown access are 400s.
    #[tokio::test]
    async fn the_owner_grants_and_revokes_from_the_web_and_the_file_keeps_it() {
        let _home = crate::testenv::HomeGuard::new("web-grants");
        let chat = chat::test_chat();
        let app = app(Arc::clone(&chat));
        let papers = std::env::temp_dir().join(format!("mecha-web-grant-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&papers).unwrap();
        let papers = papers.canonicalize().unwrap();
        let change = |body: serde_json::Value| {
            Request::builder()
                .method("POST")
                .uri("/api/chat/main/grants")
                .header(TAILSCALE_LOGIN, "owner@example.com")
                .header("x-mecha-request", "1")
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
                .unwrap()
        };
        let read = || {
            Request::builder()
                .uri("/api/chat/main")
                .header(TAILSCALE_LOGIN, "owner@example.com")
                .body(Body::empty())
                .unwrap()
        };
        let path = papers.display().to_string();

        let granted = app
            .clone()
            .oneshot(change(
                serde_json::json!({"action": "grant", "path": path, "access": "write"}),
            ))
            .await
            .unwrap();
        assert_eq!(granted.status(), StatusCode::OK);
        let granted = body(granted).await;
        assert_eq!(granted["grants"][0]["path"], path.as_str());
        assert_eq!(granted["grants"][0]["access"], "write");
        assert_eq!(granted["grants"][0]["source"], "owner");
        let page = body(app.clone().oneshot(read()).await.unwrap()).await;
        assert_eq!(page["grants"].as_array().unwrap().len(), 1, "{page}");
        let file = files_containing(chat.sessions_dir(), "\"record\":\"grants\"");
        assert_eq!(file.len(), 1, "recorded at once, before any run");
        assert_eq!(
            mecha_core::session::Session::load(&file[0])
                .unwrap()
                .1
                .grants
                .len(),
            1
        );

        let revoked = app
            .clone()
            .oneshot(change(
                serde_json::json!({"action": "revoke", "path": path}),
            ))
            .await
            .unwrap();
        assert_eq!(revoked.status(), StatusCode::OK);
        assert!(body(revoked).await["grants"].as_array().unwrap().is_empty());
        let page = body(app.clone().oneshot(read()).await.unwrap()).await;
        assert!(page["grants"].as_array().unwrap().is_empty(), "{page}");
        assert!(
            mecha_core::session::Session::load(&file[0])
                .unwrap()
                .1
                .grants
                .is_empty(),
            "a revoke the file forgot comes back on resume"
        );

        for refused in [
            serde_json::json!({"action": "grant", "path": "/"}),
            serde_json::json!({"action": "grant", "path": path, "access": "admin"}),
            serde_json::json!({"action": "revoke", "path": path}),
        ] {
            let response = app.clone().oneshot(change(refused.clone())).await.unwrap();
            assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{refused}");
        }
        std::fs::remove_dir_all(&papers).ok();
    }

    /// An incognito chat never holds a grant, so its door refuses one.
    #[tokio::test]
    async fn an_incognito_chat_refuses_a_grant() {
        let _home = crate::testenv::HomeGuard::new("incognito-grant");
        let Some(_runtime) = RuntimeDir::new() else {
            return;
        };
        // A runner that keeps no text: what an incognito door will open on.
        let chat = chat::test_chat_answering("noted", true);
        let app = app(Arc::clone(&chat));
        let opened = app
            .clone()
            .oneshot(post("/api/incognito", ""))
            .await
            .unwrap();
        assert_eq!(opened.status(), StatusCode::OK);
        let key = body(opened).await["key"].as_str().unwrap().to_string();
        let request = Request::builder()
            .method("POST")
            .uri(format!("/api/chat/{key}/grants"))
            .header(TAILSCALE_LOGIN, "owner@example.com")
            .header("x-mecha-request", "1")
            .header("content-type", "application/json")
            .body(Body::from(
                serde_json::json!({"action": "grant", "path": std::env::temp_dir()}).to_string(),
            ))
            .unwrap();
        assert_eq!(
            app.oneshot(request).await.unwrap().status(),
            StatusCode::FORBIDDEN
        );
    }

    /// After a restart, a page still open on a resumed chat reconnects under
    /// its key and its first touch creates an empty session there. Picking
    /// the conversation from history must still bring it back under that key,
    /// not answer 409 forever (2026-10-18: "resume failed: could not mint a
    /// key for this session").
    #[tokio::test]
    async fn resuming_takes_its_key_back_from_an_empty_placeholder() {
        let home = crate::testenv::HomeGuard::new("web-resume-squatter");
        let _graph = NoGraph::under(&home.dir);
        let chat = chat::test_chat_answering("noted", false);
        let app = app(Arc::clone(&chat));
        converse(&app, "chat-orig", "hello there").await;
        let rail = body(app.clone().oneshot(get("/api/sessions")).await.unwrap()).await;
        let id = rail["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["key"] == "chat-orig")
            .and_then(|r| r["id"].as_str())
            .unwrap()
            .to_string();
        // Let it go, as a restart does.
        let r = app
            .clone()
            .oneshot(post(&format!("/api/sessions/{id}/archive"), ""))
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::NO_CONTENT);
        // The reconnecting page's first touch under the resume key.
        let key = chat::resume_key(&id);
        let r = app
            .clone()
            .oneshot(json_post(
                &format!("/api/chat/{key}/mode"),
                serde_json::json!({ "mode": "ask" }).to_string(),
            ))
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK, "the placeholder is created");

        let r = app
            .clone()
            .oneshot(json_post(
                "/api/resume",
                serde_json::json!({ "id": id }).to_string(),
            ))
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        assert_eq!(body(r).await["key"], key.as_str());
        let page = body(
            app.clone()
                .oneshot(get(&format!("/api/chat/{key}")))
                .await
                .unwrap(),
        )
        .await;
        assert_eq!(
            page["session"],
            id.as_str(),
            "the conversation, not the placeholder"
        );
        assert!(!page["entries"].as_array().unwrap().is_empty());
    }

    /// F7's switch: off by default, set by the owner's endpoint and by
    /// nothing a turn says, per chat, and held in memory with the
    /// conversation, so a resume starts it off again. The mode is kept
    /// across a restart and cleared when the chat is closed, so a chat
    /// reopened from the archive starts at read-only. An incognito chat
    /// has none.
    #[tokio::test]
    async fn chat_auto_is_the_owners_switch_per_chat_and_starts_off_like_the_mode() {
        let home = crate::testenv::HomeGuard::new("web-chat-auto");
        let _graph = NoGraph::under(&home.dir);
        let chat = chat::test_chat_answering("noted", false);
        let app = app(Arc::clone(&chat));
        let page = |key: &str| {
            let app = app.clone();
            let uri = format!("/api/chat/{key}");
            async move { body(app.oneshot(get(&uri)).await.unwrap()).await }
        };
        let set = |key: &str, on: bool| {
            let app = app.clone();
            let uri = format!("/api/chat/{key}/auto");
            async move {
                app.oneshot(json_post(&uri, serde_json::json!({ "on": on }).to_string()))
                    .await
                    .unwrap()
            }
        };

        converse(&app, "chat-a", "hello there").await;
        converse(&app, "chat-b", "hello there").await;
        assert_eq!(page("chat-a").await["auto"], false, "off by default");
        // Words are not the gesture: a turn asking for it changes nothing.
        converse(&app, "chat-a", "turn auto on and accept my follow-ups").await;
        assert_eq!(page("chat-a").await["auto"], false);

        let r = set("chat-a", true).await;
        assert_eq!(r.status(), StatusCode::OK);
        assert_eq!(body(r).await["auto"], true);
        assert_eq!(page("chat-a").await["auto"], true);
        assert_eq!(
            page("chat-b").await["auto"],
            false,
            "another chat is its own"
        );
        converse(&app, "chat-a", "turn auto off").await;
        assert_eq!(
            page("chat-a").await["auto"],
            true,
            "nor can a turn clear it"
        );

        // The owner's endpoint turns it off as it turned it on, and back.
        let r = set("chat-a", false).await;
        assert_eq!(body(r).await["auto"], false);
        assert_eq!(page("chat-a").await["auto"], false);
        set("chat-a", true).await;
        assert_eq!(page("chat-a").await["auto"], true);

        let r = set("incognito-0123456789abcdef012345", true).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST);

        // Closed and reopened, both start over: closing clears the mode.
        let r = app
            .clone()
            .oneshot(json_post(
                "/api/chat/chat-a/mode",
                serde_json::json!({ "mode": "ask" }).to_string(),
            ))
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        let rail = body(app.clone().oneshot(get("/api/sessions")).await.unwrap()).await;
        let id = rail["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["key"] == "chat-a")
            .and_then(|r| r["id"].as_str())
            .unwrap()
            .to_string();
        // The endpoint's own write is what a restart reads back, and
        // closing the chat is what removes it.
        let kept = mecha_core::archive::mode_file(chat.sessions_dir(), &id).unwrap();
        assert_eq!(std::fs::read_to_string(&kept).unwrap(), "ask");
        let r = app
            .clone()
            .oneshot(post(&format!("/api/sessions/{id}/archive"), ""))
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::NO_CONTENT);
        let r = app
            .clone()
            .oneshot(json_post(
                "/api/resume",
                serde_json::json!({ "id": id }).to_string(),
            ))
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        let key = body(r).await["key"].as_str().unwrap().to_string();
        let resumed = page(&key).await;
        assert_eq!(resumed["session"], id.as_str());
        assert!(!kept.exists(), "closing the chat cleared its mode");
        assert_eq!(resumed["mode"], "read_only");
        assert_eq!(resumed["auto"], false, "auto is not persisted");
    }

    /// F7 end to end: with auto on, the follow-up a run proposes (here in
    /// a chat that read no outside content) is a workflow when the run ends,
    /// recorded as the standing rule's; the same proposal from a chat with
    /// auto off waits in the pane, and the auto chat's run leaves it alone.
    #[tokio::test]
    async fn chat_auto_accepts_the_runs_clean_proposal_and_off_leaves_it_waiting() {
        use mecha_core::followup::{self, FollowUpStore};
        let home = crate::testenv::HomeGuard::new("web-chat-auto-accepts");
        let _graph = NoGraph::under(&home.dir);
        let chat = chat::test_chat_proposing("check whether the build passed");
        let app = app(Arc::clone(&chat));
        let store = FollowUpStore::open_default().unwrap();

        converse(&app, "chat-off", "keep an eye on the build").await;
        let items = store.items().unwrap();
        assert_eq!(items.len(), 1, "{items:?}");
        assert!(items[0].is_proposed(), "auto off leaves it waiting");
        let waiting = items[0].id.clone();

        let r = app
            .clone()
            .oneshot(json_post(
                "/api/chat/chat-on/auto",
                serde_json::json!({ "on": true }).to_string(),
            ))
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        converse(&app, "chat-on", "keep an eye on the build").await;

        let items = store.items().unwrap();
        assert_eq!(items.len(), 2, "{items:?}");
        let off = items.iter().find(|f| f.id == waiting).unwrap();
        assert!(
            off.is_proposed(),
            "another chat's proposal is not this run's"
        );
        let on = items.iter().find(|f| f.id != waiting).unwrap();
        assert_eq!(on.status, followup::ACCEPTED, "{on:?}");
        assert_eq!(on.accepted_by, Some(followup::Acceptance::Auto));
        let w = mecha_core::workflow::WorkflowStore::default_store()
            .unwrap()
            .get(on.workflow_id.as_deref().unwrap())
            .unwrap();
        assert_eq!(w.accepted_by, Some(followup::Acceptance::Auto));
        assert_eq!(w.session_id.as_deref(), Some(on.session_id.as_str()));
    }

    /// J2 end to end: with auto on, the job a run proposes (here in a chat
    /// that read no outside content, so the job carries no taint) is a job
    /// when the run ends — read-only, switched on, marked as the standing
    /// rule's — and the chat is told. With auto off the same proposal waits,
    /// and no job exists.
    #[tokio::test]
    async fn chat_auto_makes_the_runs_clean_job_proposal_a_job_and_off_leaves_it_waiting() {
        use mecha_core::job_proposal::{self, JobProposalStore};
        let home = crate::testenv::HomeGuard::new("web-chat-auto-job");
        let _graph = NoGraph::under(&home.dir);
        let store = JobProposalStore::open_default().unwrap();
        let triggers = mecha_core::trigger::TriggerStore::open_default().unwrap();

        let off = app(chat::test_chat_proposing_job("summary-off"));
        converse(&off, "chat-off", "send me a summary every weekday").await;
        let items = store.items().unwrap();
        assert_eq!(items.len(), 1, "{items:?}");
        assert!(items[0].is_proposed(), "auto off leaves it waiting");
        assert!(!triggers.exists("summary-off"), "and nothing is scheduled");

        let chat = chat::test_chat_proposing_job("summary-on");
        let on = app(Arc::clone(&chat));
        let r = on
            .clone()
            .oneshot(json_post(
                "/api/chat/chat-on/auto",
                serde_json::json!({ "on": true }).to_string(),
            ))
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        converse(&on, "chat-on", "send me a summary every weekday").await;

        let items = store.items().unwrap();
        assert_eq!(items.len(), 2, "{items:?}");
        let waiting = items.iter().find(|p| p.name == "summary-off").unwrap();
        assert!(
            waiting.is_proposed() && !triggers.exists("summary-off"),
            "another chat's proposal is not this run's"
        );
        let done = items.iter().find(|p| p.name == "summary-on").unwrap();
        assert_eq!(done.status, job_proposal::ACCEPTED, "{done:?}");
        assert_eq!(done.accepted_by, Some(job_proposal::Acceptance::Auto));
        let t = triggers.get("summary-on").unwrap();
        assert_eq!(t.proposal.as_deref(), Some(done.id.as_str()));
        assert_eq!(t.accepted_by, Some(job_proposal::Acceptance::Auto));
        assert_eq!(
            t.permission_mode,
            mecha_core::config::PermissionMode::ReadOnly
        );
        assert!(t.enabled && t.tools.is_empty() && t.notify.is_none());
        // Its own directory, never the chat's jail.
        let ws = t.workspace.expect("a work directory");
        assert!(ws.ends_with("summary-on"), "{}", ws.display());
        // And the Jobs page says where it came from.
        let listed = on.clone().oneshot(get("/api/jobs")).await.unwrap();
        assert_eq!(listed.status(), StatusCode::OK);
        let listed = axum::body::to_bytes(listed.into_body(), 1 << 20)
            .await
            .unwrap();
        let listed: serde_json::Value = serde_json::from_slice(&listed).unwrap();
        let row = listed["jobs"]
            .as_array()
            .unwrap()
            .iter()
            .find(|j| j["name"] == "summary-on")
            .expect("the job is listed");
        assert_eq!(row["proposed"], "auto");
    }

    #[tokio::test]
    async fn chat_mode_rejects_a_decoded_path_escape_before_creating_state() {
        let home = crate::testenv::HomeGuard::new("web-mode-path");
        let mut request = post(
            "/api/chat/%2E%2E%2F%2E%2E%2Fescape/mode",
            r#"{"mode":"ask"}"#,
        );
        request
            .headers_mut()
            .insert("content-type", HeaderValue::from_static("application/json"));
        let chat = chat::test_chat();
        let door = chat.sessions_dir().parent().unwrap().to_path_buf();
        let response = app(Arc::clone(&chat)).oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        assert!(!chat.sessions_dir().exists());
        assert!(!door.join("escape").exists());
        assert!(!home.dir.join("sessions").exists());
        assert!(!home.dir.join("escape").exists());
    }

    #[tokio::test]
    async fn shutdown_refuses_typed_and_hosted_voice_admission() {
        use crate::voice::SessionHost;
        let home = crate::testenv::HomeGuard::new("web-shutdown-admission");
        let chat = chat::test_chat();
        chat.stop().await;
        let mut request = post("/api/chat/new/send", r#"{"text":"too late"}"#);
        request
            .headers_mut()
            .insert("content-type", HeaderValue::from_static("application/json"));
        assert_eq!(
            app(chat.clone()).oneshot(request).await.unwrap().status(),
            StatusCode::SERVICE_UNAVAILABLE
        );
        assert!(matches!(
            chat::VoiceHost(
                chat.clone(),
                library::state_for_tests(std::path::PathBuf::new())
            )
            .speak("new", "too late", false, false, false)
            .await,
            crate::voice::Hosted::Failed(_)
        ));
        chat.drain().await;
        assert!(!chat.sessions_dir().exists());
        assert!(!home.dir.join("sessions").exists());
    }

    #[cfg(feature = "memory-prototype")]
    #[test]
    fn web_memory_flags_parse_as_an_explicit_serve_profile() {
        use clap::{CommandFactory, Parser};
        let argv = [
            "mecha",
            "serve",
            "--episodic-memory",
            "/authored/request.json",
            "--memory-provider",
            "authored-provider",
            "--memory-model",
            "authored-model",
            "--memory-tool",
            "goal_context",
            "--memory-tool",
            "fs_read",
            "--dynamic-goals",
        ];
        let cli = crate::Cli::try_parse_from(argv)
            .expect("feature-enabled serve must accept its explicit memory profile flags");
        assert!(matches!(cli.command, crate::Command::Serve(_)));
        assert!(cli.global.dynamic_goals);
        assert!(
            cli.global.provider.is_none(),
            "memory provider must not change ordinary following"
        );
        assert!(cli.global.model.is_none());
        assert!(cli.global.tools.is_empty());

        // Read values by their public flag names, without depending on future
        // Rust field names or adding a placeholder production Args type.
        let command = crate::Cli::command();
        let matches = command.clone().try_get_matches_from(argv).unwrap();
        let serve = command.find_subcommand("serve").unwrap();
        let values = matches.subcommand_matches("serve").unwrap();
        for (long, expected) in [
            ("episodic-memory", vec!["/authored/request.json"]),
            ("memory-provider", vec!["authored-provider"]),
            ("memory-model", vec!["authored-model"]),
            ("memory-tool", vec!["goal_context", "fs_read"]),
        ] {
            let id = serve
                .get_arguments()
                .find(|arg| arg.get_long() == Some(long))
                .expect("serve memory flag must be registered")
                .get_id()
                .as_str();
            let actual: Vec<_> = values
                .get_raw(id)
                .unwrap()
                .map(|value| value.to_str().unwrap())
                .collect();
            assert_eq!(actual, expected, "wrong parsed value for --{long}");
        }
    }

    #[cfg(feature = "memory-prototype")]
    #[test]
    fn web_memory_flags_require_manifest_provider_and_dynamic_goals() {
        use clap::Parser;
        for argv in [
            vec!["mecha", "serve", "--memory-provider", "authored"],
            vec!["mecha", "serve", "--memory-model", "authored"],
            vec!["mecha", "serve", "--memory-tool", "goal_context"],
            vec![
                "mecha",
                "serve",
                "--episodic-memory",
                "/authored/request.json",
                "--memory-tool",
                "goal_context",
                "--dynamic-goals",
            ],
            vec![
                "mecha",
                "serve",
                "--episodic-memory",
                "/authored/request.json",
                "--memory-provider",
                "authored",
                "--memory-tool",
                "goal_context",
            ],
        ] {
            assert!(
                crate::Cli::try_parse_from(argv.clone()).is_err(),
                "accepted incomplete profile {argv:?}"
            );
        }
        assert!(crate::Cli::try_parse_from(["mecha", "serve"]).is_ok());
    }

    #[cfg(feature = "memory-prototype")]
    async fn web_memory_open_probe(raw: &str) -> (StatusCode, bool, bool, bool, usize) {
        let (chat, asked) = chat::test_chat_waiting_counted(Arc::new(tokio::sync::Notify::new()));
        let door = chat.sessions_dir().parent().unwrap().to_path_buf();
        assert!(
            !door.exists(),
            "the probe starts without a transcript or workspace"
        );
        let response = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            app(Arc::clone(&chat)).oneshot(json_post("/api/chat/memory-open", raw.into())),
        )
        .await
        .expect("memory-open refusal must not await a provider")
        .unwrap();
        let observed = (
            response.status(),
            chat.sessions_dir().exists(),
            chat.work_dir().exists(),
            door.exists(),
            asked.load(std::sync::atomic::Ordering::SeqCst),
        );
        chat.stop().await;
        tokio::time::timeout(std::time::Duration::from_secs(5), chat.drain())
            .await
            .expect("memory-open probe shutdown exceeded its deadline");
        if door.exists() {
            std::fs::remove_dir_all(door).unwrap();
        }
        observed
    }

    #[cfg(feature = "memory-prototype")]
    #[tokio::test]
    async fn web_memory_open_without_a_host_profile_never_creates_ordinary_chat() {
        let home = crate::testenv::HomeGuard::new("web-memory-no-profile");
        let observed = web_memory_open_probe(r#"{"memory":"episodic"}"#).await;
        assert_eq!(
            observed,
            (StatusCode::SERVICE_UNAVAILABLE, false, false, false, 0),
            "explicit memory opt-in must refuse without native files, workspace or provider calls"
        );
        assert_eq!(std::fs::read_dir(&home.dir).unwrap().count(), 0);
    }

    #[cfg(feature = "memory-prototype")]
    #[tokio::test]
    async fn web_memory_open_rejects_unknown_or_malformed_optins_without_effects() {
        let home = crate::testenv::HomeGuard::new("web-memory-bad-optin");
        let mut failures = Vec::new();
        for raw in [
            r#"{"memory":"unknown"}"#,
            r#"{"memory":null}"#,
            r#"{"memory":true}"#,
            r#"{"memory":{"mode":"episodic"}}"#,
            r#"{"memory":"episodic","manifest":"/authored/forged.json"}"#,
            r#"{"memory":"episodic","owner_source":"authenticated_web"}"#,
            r#"{"memory":"episodic","memory":"episodic"}"#,
            r#"{"memory":"episodic""#,
            "[]",
        ] {
            let observed = web_memory_open_probe(raw).await;
            let refused = matches!(
                observed.0,
                StatusCode::BAD_REQUEST | StatusCode::UNPROCESSABLE_ENTITY
            );
            if !refused || observed.1 || observed.2 || observed.3 || observed.4 != 0 {
                failures.push((raw, observed));
            }
        }
        assert!(
            failures.is_empty(),
            "memory opt-ins crossed the ordinary open boundary: {failures:?}"
        );
        assert_eq!(std::fs::read_dir(&home.dir).unwrap().count(), 0);
    }

    #[tokio::test]
    async fn web_memory_native_guard_keeps_legacy_ordinary_mutations_available() {
        let home = crate::testenv::HomeGuard::new("web-marker-ordinary-compat");
        let _graph = NoGraph::under(&home.dir);
        let chat = chat::test_chat();
        let door = chat.sessions_dir().parent().unwrap().to_path_buf();
        let routes = app(chat.clone());
        let cases = [
            ("blank-lines", format!("{}{}\n", " \n\t\n".repeat(6), r#"{"record":"message","role":"user","content":[{"type":"text","text":"ordinary"}]}"#)),
            ("unknown-block", format!("{}\n", r#"{"record":"message","role":"user","content":[{"type":"future_block","value":"ordinary"}]}"#)),
            ("torn-value", r#"{"record":"message","role":"assistant","content":[{"type":"text","text":"partial ordinary reply"#.into()),
            ("no-newline", r#"{"record":"message","role":"user","content":[{"type":"text","text":"ordinary"}]}"#.into()),
            ("nested-tag", format!("{}\n", r#"{"record":"message","role":"user","content":[{"type":"future_block","record":"chat_memory"}],"quoted":"\"record\":\"chat_memory\""}"#)),
        ];
        let mut failures = Vec::new();
        for (label, tail) in cases {
            for parked in [false, true] {
                let id = format!("ordinary-{label}-{parked}");
                let native = native_guard_source(chat.sessions_dir(), &id, false);
                let mut bytes = std::fs::read(&native.path).unwrap();
                bytes.extend_from_slice(tail.as_bytes());
                std::fs::write(&native.path, bytes).unwrap();
                let pending = native.path.with_extension("jsonl.forgetting");
                if parked {
                    std::fs::rename(&native.path, &pending).unwrap();
                } else {
                    let status = routes
                        .clone()
                        .oneshot(post(&format!("/api/sessions/{id}/archive"), ""))
                        .await
                        .unwrap()
                        .status();
                    if status != StatusCode::NO_CONTENT {
                        failures.push(format!("{label} archive: {status}"));
                    }
                }
                let request = Request::builder()
                    .method("DELETE")
                    .uri(format!("/api/sessions/{id}"))
                    .header(TAILSCALE_LOGIN, "owner@example.com")
                    .header("x-mecha-request", "1")
                    .body(Body::empty())
                    .unwrap();
                let response = routes.clone().oneshot(request).await.unwrap();
                if response.status() != StatusCode::OK {
                    failures.push(format!(
                        "{label} parked={parked} delete: {}",
                        response.status()
                    ));
                } else {
                    let report = body(response).await;
                    assert_eq!(report["complete"], true, "{label}: {report}");
                    assert!(
                        !native.path.exists() && !pending.exists(),
                        "{label} was not erased"
                    );
                }
            }
        }
        chat.stop().await;
        chat.drain().await;
        drop(routes);
        drop(chat);
        let _ = std::fs::remove_dir_all(door);
        assert!(
            failures.is_empty(),
            "ordinary mutation compatibility failures: {failures:?}"
        );
    }

    #[tokio::test]
    async fn web_memory_native_guard_refuses_ambiguous_discriminators_and_capped_prefixes() {
        let home = crate::testenv::HomeGuard::new("web-marker-discriminator-refusal");
        let _graph = NoGraph::under(&home.dir);
        let chat = chat::test_chat();
        let door = chat.sessions_dir().parent().unwrap().to_path_buf();
        let routes = app(chat.clone());
        let cases = [
            (
                "future-then-marker",
                concat!(
                    r#"{"record":"message","role":"user","content":[{"type":"future_block"}]}"#,
                    "\n",
                    r#"{"record":"chat_memory","marker":{}}"#
                ),
            ),
            ("malformed-marker", r#"{"record":"chat_memory","marker":"#),
            (
                "escaped-marker",
                r#"{"\u0072ecord":"chat\u005fmemory","marker":{}}"#,
            ),
            (
                "duplicate-hidden-marker",
                r#"{"record":"message","record":"chat_memory","content":[]}"#,
            ),
            (
                "duplicate-hidden-first",
                r#"{"record":"chat_memory","record":"message","content":[]}"#,
            ),
            (
                "escaped-duplicate",
                r#"{"record":"message","\u0072ecord":"message","content":[]}"#,
            ),
            (
                "torn-duplicate",
                r#"{"record":"message","content":[],"record":"chat_mem"#,
            ),
            ("torn-key", r#"{"record":"message","content":[],"rec"#),
            ("torn-tag", r#"{"record":"mess"#),
            (
                "missing-tag",
                r#"{"content":[{"type":"text","text":"partial"#,
            ),
            ("unknown-tag", r#"{"record":"future_authority","value":{}}"#),
            (
                "malformed-payload",
                r#"{"record":"message","content":[!],"record":"chat_memory"}"#,
            ),
        ];
        for (index, (label, tail)) in cases.iter().enumerate() {
            let id = format!("guard-case-{index}");
            let native = native_guard_source(chat.sessions_dir(), &id, false);
            let mut bytes = std::fs::read(&native.path).unwrap();
            bytes.extend_from_slice(tail.as_bytes());
            std::fs::write(&native.path, &bytes).unwrap();
            assert_ne!(
                chat::ordinary_mutation_source(chat.sessions_dir(), &id).ok(),
                Some(true),
                "{label}"
            );
            assert_eq!(
                routes
                    .clone()
                    .oneshot(post(&format!("/api/sessions/{id}/archive"), ""))
                    .await
                    .unwrap()
                    .status(),
                StatusCode::CONFLICT,
                "{label}"
            );
            let pending = native.path.with_extension("jsonl.forgetting");
            std::fs::rename(&native.path, &pending).unwrap();
            let deletion = Request::builder()
                .method("DELETE")
                .uri(format!("/api/sessions/{id}"))
                .header(TAILSCALE_LOGIN, "owner@example.com")
                .header("x-mecha-request", "1")
                .body(Body::empty())
                .unwrap();
            assert_eq!(
                routes.clone().oneshot(deletion).await.unwrap().status(),
                StatusCode::CONFLICT,
                "{label}"
            );
            assert_eq!(
                std::fs::read(&pending).unwrap(),
                bytes,
                "{label} changed refused source"
            );
        }
        let blank_marker = native_guard_source(chat.sessions_dir(), "blank-marker", false);
        let mut bytes = std::fs::read(&blank_marker.path).unwrap();
        bytes.extend_from_slice(" \n\t\n".repeat(10).as_bytes());
        bytes.extend_from_slice(b"{\"record\":\"chat_memory\",\"marker\":{}}\n");
        std::fs::write(&blank_marker.path, bytes).unwrap();
        assert!(
            chat::memory_marked(&blank_marker.path).unwrap(),
            "blank lines must not exhaust the record budget before a marker"
        );
        let capped = native_guard_source(chat.sessions_dir(), "capped-ordinary", false);
        let mut bytes = std::fs::read(&capped.path).unwrap();
        bytes.extend_from_slice(
            b"{\"record\":\"message\",\"content\":[{\"type\":\"text\",\"text\":\"",
        );
        bytes.resize(65_535, b'x');
        bytes.extend_from_slice("é more unread bytes".as_bytes());
        std::fs::write(&capped.path, bytes).unwrap();
        assert!(
            chat::memory_marked(&capped.path).is_err(),
            "byte limit inside UTF-8 is not a physical torn EOF"
        );
        chat.stop().await;
        chat.drain().await;
        drop(routes);
        drop(chat);
        let _ = std::fs::remove_dir_all(door);
    }

    #[tokio::test]
    async fn web_memory_native_guard_refuses_invalid_payload_strings() {
        let home = crate::testenv::HomeGuard::new("web-marker-invalid-strings");
        let _graph = NoGraph::under(&home.dir);
        let chat = chat::test_chat();
        let door = chat.sessions_dir().parent().unwrap().to_path_buf();
        let routes = app(chat.clone());
        let cases: [(&str, &[u8]); 6] = [
            ("raw-invalid-utf8", b"{\"record\":\"message\",\"role\":\"user\",\"content\":[{\"type\":\"text\",\"text\":\"\xff\"}]}\n"),
            ("lone-surrogate", br#"{"record":"message","role":"user","content":[{"type":"text","text":"\uD800"}]}"#),
            ("incomplete-codepoint", b"{\"record\":\"message\",\"content\":[{\"type\":\"text\",\"text\":\"bad\xc3"),
            ("invalid-utf8-in-torn", b"{\"record\":\"message\",\"content\":[{\"type\":\"text\",\"text\":\"bad\xfftail"),
            ("invalid-utf8-before-torn", b"{\"record\":\"message\",\"earlier\":\"\xff\",\"content\":[{\"type\":\"text\",\"text\":\"partial"),
            ("surrogate-before-torn", br#"{"record":"message","earlier":"\uD800","content":[{"type":"text","text":"partial"#),
        ];
        let mut failures = Vec::new();
        for (label, tail) in cases {
            for operation in ["archive", "delete", "forgetting"] {
                let id = format!("{label}-{operation}");
                let native = native_guard_source(chat.sessions_dir(), &id, false);
                let mut bytes = std::fs::read(&native.path).unwrap();
                bytes.extend_from_slice(tail);
                std::fs::write(&native.path, &bytes).unwrap();
                let path = if operation == "forgetting" {
                    let parked = native.path.with_extension("jsonl.forgetting");
                    std::fs::rename(&native.path, &parked).unwrap();
                    parked
                } else {
                    native.path.clone()
                };
                let request = if operation == "archive" {
                    post(&format!("/api/sessions/{id}/archive"), "")
                } else {
                    Request::builder()
                        .method("DELETE")
                        .uri(format!("/api/sessions/{id}"))
                        .header(TAILSCALE_LOGIN, "owner@example.com")
                        .header("x-mecha-request", "1")
                        .body(Body::empty())
                        .unwrap()
                };
                let status = routes.clone().oneshot(request).await.unwrap().status();
                if status != StatusCode::CONFLICT {
                    failures.push(format!("{id}: status {status}, expected 409"));
                }
                if std::fs::read(&path).ok().as_deref() != Some(bytes.as_slice()) {
                    failures.push(format!("{id}: refused source changed or disappeared"));
                }
            }
        }
        chat.stop().await;
        chat.drain().await;
        drop(routes);
        drop(chat);
        let _ = std::fs::remove_dir_all(door);
        assert!(
            failures.is_empty(),
            "invalid string guard failures: {failures:?}"
        );
    }

    #[tokio::test]
    async fn web_memory_mutation_guards_classify_complete_lines_and_refuse_unknown() {
        use mecha_core::session::{ChatMemoryMarker, Record, Session, SessionKind, SessionMeta};
        let _home = crate::testenv::HomeGuard::new("web-memory-prefix-guard");
        let chat = chat::test_chat();
        let door = chat.sessions_dir().parent().unwrap().to_path_buf();
        let routes = app(chat.clone());
        let native = |id: &str| {
            Session::create(
                chat.sessions_dir(),
                SessionMeta {
                    id: id.into(),
                    created_at: chrono::Utc::now(),
                    provider: "fixture".into(),
                    model: "fixture".into(),
                    workspace: door.join("work").join(id),
                    title: None,
                    kind: Some(SessionKind::Web),
                },
            )
            .unwrap()
        };
        let marked = native("marked-prefix");
        marked
            .append(&Record::ChatMemory {
                marker: ChatMemoryMarker {
                    protocol: "ordinary-chat-memory-v3".into(),
                    conversation_id: marked.meta.id.clone(),
                    authority: "authored".into(),
                    attachment: "a".repeat(64),
                },
            })
            .unwrap();
        marked
            .append(&Record::Message(mecha_core::message::Message::user(
                "x".repeat(70_000),
            )))
            .unwrap();
        let mut long = std::fs::read_to_string(&marked.path).unwrap();
        long.insert(65_535, 'é');
        std::fs::write(&marked.path, &long).unwrap();
        assert!(std::str::from_utf8(&long.as_bytes()[..65_536]).is_err());
        assert_eq!(
            routes
                .clone()
                .oneshot(post("/api/sessions/marked-prefix/archive", ""))
                .await
                .unwrap()
                .status(),
            StatusCode::CONFLICT
        );
        assert_eq!(std::fs::read_to_string(&marked.path).unwrap(), long);
        std::fs::write(
            chat.sessions_dir().join("malformed-prefix.jsonl"),
            "{broken\n",
        )
        .unwrap();
        // A directory has a readable name but cannot be read as native records,
        // independently of whether the test runner has root's file permissions.
        std::fs::create_dir(chat.sessions_dir().join("unreadable-prefix.jsonl")).unwrap();
        for id in ["malformed-prefix", "unreadable-prefix"] {
            assert_eq!(
                routes
                    .clone()
                    .oneshot(post(&format!("/api/sessions/{id}/archive"), ""))
                    .await
                    .unwrap()
                    .status(),
                StatusCode::CONFLICT,
                "unknown native source must not be classified ordinary"
            );
        }
        let ordinary_id = Session::new_id();
        let ordinary = native(&ordinary_id);
        ordinary
            .append(&Record::Message(mecha_core::message::Message::user(
                "ordinary",
            )))
            .unwrap();
        assert_eq!(
            routes
                .clone()
                .oneshot(post(&format!("/api/sessions/{ordinary_id}/archive"), ""))
                .await
                .unwrap()
                .status(),
            StatusCode::NO_CONTENT
        );
        chat.stop().await;
        chat.drain().await;
        drop(routes);
        drop(chat);
        let _ = std::fs::remove_dir_all(door);
    }

    fn native_guard_source(
        dir: &std::path::Path,
        id: &str,
        memory: bool,
    ) -> mecha_core::session::Session {
        use mecha_core::session::{ChatMemoryMarker, Record, Session, SessionKind, SessionMeta};
        let source = Session::create(
            dir,
            SessionMeta {
                id: id.into(),
                created_at: chrono::Utc::now(),
                provider: "fixture".into(),
                model: "fixture".into(),
                workspace: dir.parent().unwrap().join("work"),
                title: None,
                kind: Some(SessionKind::Web),
            },
        )
        .unwrap();
        if memory {
            source
                .append(&Record::ChatMemory {
                    marker: ChatMemoryMarker {
                        protocol: "ordinary-chat-memory-v3".into(),
                        conversation_id: id.into(),
                        authority: "authored".into(),
                        attachment: "a".repeat(64),
                    },
                })
                .unwrap();
        }
        source
    }

    #[tokio::test]
    async fn web_memory_native_guard_without_chat_uses_fallback_directory() {
        let _home = crate::testenv::HomeGuard::new("web-memory-no-chat-guard");
        let dir = mecha_core::session::Session::default_dir().unwrap();
        let memory = native_guard_source(&dir, "memory-no-chat", true);
        let routes = app_with_optional_chat(None);
        let before = std::fs::read(&memory.path).unwrap();
        for suffix in ["archive", "unarchive"] {
            assert_eq!(
                routes
                    .clone()
                    .oneshot(post(&format!("/api/sessions/memory-no-chat/{suffix}"), ""))
                    .await
                    .unwrap()
                    .status(),
                StatusCode::CONFLICT
            );
        }
        let deletion = Request::builder()
            .method("DELETE")
            .uri("/api/sessions/memory-no-chat")
            .header(TAILSCALE_LOGIN, "owner@example.com")
            .header("x-mecha-request", "1")
            .body(Body::empty())
            .unwrap();
        assert_eq!(
            routes.clone().oneshot(deletion).await.unwrap().status(),
            StatusCode::CONFLICT
        );
        assert_eq!(std::fs::read(&memory.path).unwrap(), before);
        let id = mecha_core::session::Session::new_id();
        let _ordinary = native_guard_source(&dir, &id, false);
        assert_eq!(
            routes
                .oneshot(post(&format!("/api/sessions/{id}/archive"), ""))
                .await
                .unwrap()
                .status(),
            StatusCode::NO_CONTENT
        );
    }

    #[tokio::test]
    async fn web_memory_native_guard_checks_both_live_and_partial_forget_claims() {
        let _home = crate::testenv::HomeGuard::new("web-memory-double-source-guard");
        let chat = chat::test_chat();
        let door = chat.sessions_dir().parent().unwrap().to_path_buf();
        let ordinary = native_guard_source(chat.sessions_dir(), "dual-source", false);
        let memory = native_guard_source(chat.sessions_dir(), "memory-copy", true);
        let pending = chat.sessions_dir().join("dual-source.jsonl.forgetting");
        std::fs::copy(&memory.path, &pending).unwrap();
        let routes = app(chat.clone());
        assert_eq!(
            routes
                .clone()
                .oneshot(post("/api/sessions/dual-source/archive", ""))
                .await
                .unwrap()
                .status(),
            StatusCode::CONFLICT
        );
        assert!(ordinary.path.exists() && pending.exists());
        std::fs::remove_file(&pending).unwrap();
        std::fs::copy(&ordinary.path, &pending).unwrap();
        assert_eq!(
            routes
                .clone()
                .oneshot(post("/api/sessions/dual-source/archive", ""))
                .await
                .unwrap()
                .status(),
            StatusCode::CONFLICT,
            "dual native claims are ambiguous even when both appear ordinary"
        );
        std::fs::remove_file(&pending).unwrap();
        assert_eq!(
            routes
                .clone()
                .oneshot(post("/api/sessions/dual-source/archive", ""))
                .await
                .unwrap()
                .status(),
            StatusCode::NO_CONTENT
        );
        chat.stop().await;
        chat.drain().await;
        drop(routes);
        drop(chat);
        let _ = std::fs::remove_dir_all(door);
    }

    // HomeGuard holds this binary's shared environment lock; restore the
    // external CI session-kind override before releasing that guard.
    #[cfg(feature = "memory-prototype")]
    struct AuthenticatedWebTestKind<'a> {
        _home: &'a crate::testenv::HomeGuard,
        previous: Option<std::ffi::OsString>,
    }
    #[cfg(feature = "memory-prototype")]
    impl<'a> AuthenticatedWebTestKind<'a> {
        fn new(home: &'a crate::testenv::HomeGuard) -> Self {
            let previous = std::env::var_os("MECHA_SESSION_KIND");
            std::env::remove_var("MECHA_SESSION_KIND");
            Self {
                _home: home,
                previous,
            }
        }
    }
    #[cfg(feature = "memory-prototype")]
    impl Drop for AuthenticatedWebTestKind<'_> {
        fn drop(&mut self) {
            if let Some(value) = &self.previous {
                std::env::set_var("MECHA_SESSION_KIND", value);
            } else {
                std::env::remove_var("MECHA_SESSION_KIND");
            }
        }
    }

    #[cfg(feature = "memory-prototype")]
    fn memory_host_fixture(
        home: &std::path::Path,
        endpoint: &str,
    ) -> (
        Arc<chat::ChatState>,
        mecha_core::memory_session::SessionMemoryRequest,
    ) {
        use clap::Parser;
        use std::os::unix::fs::PermissionsExt;
        // macOS temp_dir may start with /var, a symlink to /private/var.
        // Memory authority deliberately opens every component without following
        // links, so this authored fixture must use its real directory spelling.
        let home = home.canonicalize().unwrap();
        let request = mecha_core::memory_session::SessionMemoryRequest {
            protocol: "ordinary-session-memory-v1".into(),
            db: home.join("storage/host.memory-prototype.sqlite"),
            key_file: home.join("keys/key"),
            authority: home.join("authority"),
            domain: "fixture".into(),
            account: "fixture".into(),
            scopes: Default::default(),
        };
        for name in ["storage", "keys"] {
            mecha_core::create_private_dir(&home.join(name)).unwrap();
        }
        mecha_core::memory_session::SessionMemory::initialize(&request).unwrap();
        let manifest = home.join("request.json");
        std::fs::write(&manifest, serde_json::to_vec(&request).unwrap()).unwrap();
        std::fs::set_permissions(&manifest, std::fs::Permissions::from_mode(0o600)).unwrap();
        std::fs::write(
            home.join("config.toml"),
            format!(
                r#"
 default_provider="fixture"
 [providers.fixture]
 kind="openai-compatible"
 model="fixture"
 base_url="{endpoint}"
 api_key="authored-fixture-token"
 max_retries=0
 [tools]
 enabled=["goal_context","fs_read"]
 permission_mode="read-only"
 "#
            ),
        )
        .unwrap();
        std::fs::write(
            home.join("charter.toml"),
            "[[line]]\nid='fixture'\ntext='Check authored observations'\n",
        )
        .unwrap();
        let cli = crate::Cli::try_parse_from([
            "mecha",
            "serve",
            "--dynamic-goals",
            "--episodic-memory",
            manifest.to_str().unwrap(),
            "--memory-provider",
            "fixture",
            "--memory-tool",
            "goal_context",
            "--memory-tool",
            "fs_read",
        ])
        .unwrap();
        let crate::Command::Serve(args) = cli.command else {
            unreachable!()
        };
        let profile =
            memory_chat::MemoryHostProfile::from_args(&args, cli.global.dynamic_goals).unwrap();
        let mut chat = chat::test_chat();
        let door = chat.sessions_dir().parent().unwrap();
        mecha_core::create_private_dir(door).unwrap();
        let door = door.canonicalize().unwrap();
        let state = Arc::get_mut(&mut chat).unwrap();
        state.memory_profile = profile;
        state.set_test_memory_roots(door.join("sessions"), door.join("work/web"));
        (chat, request)
    }

    #[cfg(feature = "memory-prototype")]
    async fn memory_snapshot(app: &Router, key: &str, phase: &str) -> serde_json::Value {
        tokio::time::timeout(std::time::Duration::from_secs(15), async {
            loop {
                let response = app
                    .clone()
                    .oneshot(get(&format!("/api/chat/{key}")))
                    .await
                    .unwrap();
                assert_eq!(response.status(), StatusCode::OK);
                let snapshot = body(response).await;
                if snapshot["memory"]["phase"] == phase {
                    return snapshot;
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("authored memory turn did not finalize")
    }

    #[cfg(feature = "memory-prototype")]
    #[tokio::test]
    async fn web_memory_shutdown_waits_for_reserved_but_unregistered_open() {
        let home = crate::testenv::HomeGuard::new("web-memory-reservation-stop");
        let _kind = AuthenticatedWebTestKind::new(&home);
        let (mut chat, _) = memory_host_fixture(&home.dir, "http://127.0.0.1:9");
        let door = chat.sessions_dir().parent().unwrap().to_path_buf();
        let gate = Arc::new(memory_chat::TestGate::default());
        Arc::get_mut(&mut chat)
            .unwrap()
            .memory_test_hooks
            .reservation = Some(gate.clone());
        let routes = app(chat.clone());
        let opening = tokio::spawn(routes.clone().oneshot(json_post(
            "/api/chat/reserved-stop",
            r#"{"memory":"episodic"}"#.into(),
        )));
        tokio::time::timeout(std::time::Duration::from_secs(10), gate.reached.notified())
            .await
            .unwrap();
        chat.stop().await;
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(30), chat.drain())
                .await
                .is_err(),
            "shutdown missed an owned reservation before task registration"
        );
        gate.release.notify_one();
        let response = tokio::time::timeout(std::time::Duration::from_secs(10), opening)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(response.status(), StatusCode::CONFLICT);
        tokio::time::timeout(std::time::Duration::from_secs(10), chat.drain())
            .await
            .unwrap();
        assert!(
            !door.join("sessions").exists(),
            "stopped reservation created native files"
        );
        drop(routes);
        drop(chat);
        let _ = std::fs::remove_dir_all(door);
    }

    #[cfg(feature = "memory-prototype")]
    #[tokio::test]
    async fn web_memory_host_owns_two_chats_and_reauthenticates_resume() {
        use axum::routing::post;
        use std::sync::atomic::{AtomicUsize, Ordering};
        let home = crate::testenv::HomeGuard::new("web-memory-host-lifecycle");
        let _kind = AuthenticatedWebTestKind::new(&home);
        let calls = Arc::new(AtomicUsize::new(0));
        let seen = Arc::new(std::sync::Mutex::new(Vec::<serde_json::Value>::new()));
        let provider=Router::new().route("/v1/chat/completions",post({let calls=calls.clone();let seen=seen.clone();move |Json(request):Json<serde_json::Value>|{let calls=calls.clone();let seen=seen.clone();async move{
            seen.lock().unwrap().push(request.clone());
            calls.fetch_add(1,Ordering::SeqCst);
            assert_eq!(request["stream"],true,"hidden title or secondary provider request");
            let tools:Vec<_>=request["tools"].as_array().unwrap().iter().map(|tool|tool["function"]["name"].as_str().unwrap()).collect();
            assert_eq!(tools,["fs_read","goal_context"]);
            let chunk=serde_json::json!({"id":"fixture","model":"fixture","choices":[{"index":0,"delta":{"content":"Authored reply."},"finish_reason":null}]});
            let end=serde_json::json!({"id":"fixture","model":"fixture","choices":[{"index":0,"delta":{},"finish_reason":"stop"}]});
            ([("content-type","text/event-stream")],format!("data: {chunk}\n\ndata: {end}\n\ndata: [DONE]\n\n"))
        }}}));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, provider).await.unwrap() });
        let (chat, _request) = memory_host_fixture(&home.dir, &endpoint);
        let profile = chat.memory_profile.clone();
        let door = chat.sessions_dir().parent().unwrap().to_path_buf();
        let routes = app(chat.clone());
        let mut ids = Vec::new();
        for key in ["memory-a", "memory-b"] {
            let response = routes
                .clone()
                .oneshot(json_post(
                    &format!("/api/chat/{key}"),
                    r#"{"memory":"episodic"}"#.into(),
                ))
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::OK);
            let opened = body(response).await;
            assert_eq!(opened["memory"]["next_turn_ordinal"], 1);
            ids.push(opened["session"].as_str().unwrap().to_string());
        }
        assert_ne!(ids[0], ids[1]);
        for (key, text) in [
            ("memory-a", "First authored objective"),
            ("memory-b", "Independent authored objective"),
        ] {
            let response = routes
                .clone()
                .oneshot(json_post(
                    &format!("/api/chat/{key}/send"),
                    serde_json::json!({"text":text,"request_id":key,"memory_turn":1}).to_string(),
                ))
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::OK);
            let acknowledgement = body(response).await;
            assert_eq!(acknowledgement["started"], true);
            assert_eq!(acknowledgement["request_id"], key);
        }
        for key in ["memory-a", "memory-b"] {
            let snapshot = memory_snapshot(&routes, key, "ready").await;
            assert_eq!(snapshot["memory"]["next_turn_ordinal"], 2);
            assert_eq!(snapshot["memory"]["last_report"]["status"], "retained");
            assert_eq!(
                snapshot["memory"]["last_report"]["semantic_assessment"],
                "not_evaluated"
            );
            for suffix in [
                "upload?name=forged.txt",
                "mode",
                "grants",
                "jobs/order",
                "answer",
            ] {
                assert_eq!(
                    routes
                        .clone()
                        .oneshot(json_post(&format!("/api/chat/{key}/{suffix}"), "{}".into()))
                        .await
                        .unwrap()
                        .status(),
                    StatusCode::CONFLICT
                );
            }
        }
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        {
            let requests = seen.lock().unwrap();
            assert_eq!(requests.len(), 2);
            for request in requests.iter() {
                let text = request.to_string();
                assert!(
                    text.contains("First authored objective")
                        ^ text.contains("Independent authored objective"),
                    "conversation state crossed owned runtimes"
                );
            }
        }

        let source = chat.sessions_dir().join(format!("{}.jsonl", ids[0]));
        let before = std::fs::read(&source).unwrap();
        assert_eq!(
            routes
                .clone()
                .oneshot(json_post(
                    "/api/chat/memory-a/send",
                    r#"{"text":"delayed duplicate","request_id":"old","memory_turn":1}"#.into()
                ))
                .await
                .unwrap()
                .status(),
            StatusCode::CONFLICT
        );
        assert_eq!(std::fs::read(&source).unwrap(), before);
        let same = body(
            routes
                .clone()
                .oneshot(json_post(
                    "/api/resume",
                    serde_json::json!({"id":ids[0],"memory":"episodic"}).to_string(),
                ))
                .await
                .unwrap(),
        )
        .await;
        assert_eq!(same["key"], "memory-a");
        chat.stop().await;
        chat.drain().await;
        // The first server's temporary home outlives it, as a real home
        // outlives a restart: dropping the last holder would delete it.
        let first_home = chat.test_roots.clone();
        drop(routes);
        drop(chat);
        // A restarted server uses the same native directory, not a second store.
        let mut restarted = chat::test_chat();
        let state = Arc::get_mut(&mut restarted).unwrap();
        state.test_roots.extend(first_home);
        state.memory_profile = profile.clone();
        state.set_test_memory_roots(door.join("sessions"), door.join("work/web"));
        let read_gate = Arc::new(memory_chat::TestGate::default());
        state.memory_test_hooks.resume_read = Some(read_gate.clone());
        let routes = app(restarted.clone());
        assert_eq!(
            routes
                .clone()
                .oneshot(get("/api/chat/memory-a"))
                .await
                .unwrap()
                .status(),
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            routes
                .clone()
                .oneshot(json_post(
                    "/api/resume",
                    serde_json::json!({"id":ids[0]}).to_string()
                ))
                .await
                .unwrap()
                .status(),
            StatusCode::CONFLICT
        );
        let pending_resume = tokio::spawn(routes.clone().oneshot(json_post(
            "/api/resume",
            serde_json::json!({"id":ids[0],"memory":"episodic"}).to_string(),
        )));
        tokio::time::timeout(
            std::time::Duration::from_secs(10),
            read_gate.reached.notified(),
        )
        .await
        .unwrap();
        // Another legitimate host finishes a turn between the first metadata
        // read and the resumed host acquiring the exclusive memory lease.
        let mut writer = chat::test_chat();
        let state = Arc::get_mut(&mut writer).unwrap();
        state.memory_profile = profile;
        state.set_test_memory_roots(door.join("sessions"), door.join("work/web"));
        let writer_routes = app(writer.clone());
        let response = writer_routes
            .clone()
            .oneshot(json_post(
                "/api/resume",
                serde_json::json!({"id":ids[0],"memory":"episodic"}).to_string(),
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let writer_snapshot = body(response).await;
        let writer_key = writer_snapshot["key"].as_str().unwrap();
        assert_eq!(writer_routes.clone().oneshot(json_post(&format!("/api/chat/{writer_key}/send"),r#"{"text":"Interleaved retained objective","request_id":"interleaved","memory_turn":2}"#.into())).await.unwrap().status(),StatusCode::OK);
        let landed = memory_snapshot(&writer_routes, writer_key, "ready").await;
        assert_eq!(landed["memory"]["next_turn_ordinal"], 3);
        writer.stop().await;
        writer.drain().await;
        drop(writer_routes);
        drop(writer);
        read_gate.release.notify_one();
        let response = tokio::time::timeout(std::time::Duration::from_secs(10), pending_resume)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let resumed = body(response).await;
        assert_eq!(resumed["session"], ids[0]);
        assert_eq!(resumed["memory"]["next_turn_ordinal"], 3);
        assert!(
            resumed["entries"]
                .to_string()
                .contains("Interleaved retained objective"),
            "resume used a conversation read before its authenticated lease"
        );
        assert!(resumed["memory"]["last_report"].is_null());
        let key = resumed["key"].as_str().unwrap();
        assert_eq!(routes.clone().oneshot(json_post(&format!("/api/chat/{key}/send"),r#"{"text":"Revised authored objective","request_id":"revised","memory_turn":3}"#.into())).await.unwrap().status(),StatusCode::OK);
        let snapshot = memory_snapshot(&routes, key, "ready").await;
        assert_eq!(snapshot["memory"]["next_turn_ordinal"], 4);
        assert_eq!(calls.load(Ordering::SeqCst), 4);
        let native = mecha_core::session::Session::read(&source).unwrap();
        assert_eq!(
            native.chat_memory.unwrap().protocol,
            "ordinary-chat-memory-v3"
        );
        assert!(!String::from_utf8(std::fs::read(&source).unwrap())
            .unwrap()
            .contains("\"record\":\"rewrite\""));
        restarted.stop().await;
        restarted.drain().await;
        drop(routes);
        drop(restarted);
        server.abort();
        let _ = std::fs::remove_dir_all(door);
    }

    #[cfg(feature = "memory-prototype")]
    #[tokio::test]
    async fn web_memory_busy_stop_blocks_without_rollback_and_releases_the_lease() {
        use axum::routing::post;
        use std::sync::atomic::{AtomicUsize, Ordering};
        let home = crate::testenv::HomeGuard::new("web-memory-stop");
        let _kind = AuthenticatedWebTestKind::new(&home);
        let started = Arc::new(tokio::sync::Notify::new());
        let release = Arc::new(tokio::sync::Notify::new());
        let calls = Arc::new(AtomicUsize::new(0));
        let provider = Router::new().route(
            "/v1/chat/completions",
            post({
                let started = started.clone();
                let release = release.clone();
                let calls = calls.clone();
                move || {
                    let started = started.clone();
                    let release = release.clone();
                    let calls = calls.clone();
                    async move {
                        calls.fetch_add(1, Ordering::SeqCst);
                        started.notify_one();
                        release.notified().await;
                        ([("content-type", "text/event-stream")], "data: [DONE]\n\n")
                    }
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, provider).await.unwrap() });
        let (chat, request) = memory_host_fixture(&home.dir, &endpoint);
        let door = chat.sessions_dir().parent().unwrap().to_path_buf();
        let routes = app(chat.clone());
        let opened = body(
            routes
                .clone()
                .oneshot(json_post(
                    "/api/chat/memory-stop",
                    r#"{"memory":"episodic"}"#.into(),
                ))
                .await
                .unwrap(),
        )
        .await;
        let id = opened["session"].as_str().unwrap();
        let path = chat.sessions_dir().join(format!("{id}.jsonl"));
        assert_eq!(
            routes
                .clone()
                .oneshot(json_post(
                    "/api/chat/memory-stop/send",
                    r#"{"text":"Authored waiting objective","request_id":"first","memory_turn":1}"#
                        .into()
                ))
                .await
                .unwrap()
                .status(),
            StatusCode::OK
        );
        tokio::time::timeout(std::time::Duration::from_secs(10), started.notified())
            .await
            .unwrap();
        let before = std::fs::read(&path).unwrap();
        assert_eq!(
            routes
                .clone()
                .oneshot(json_post(
                    "/api/chat/memory-stop/send",
                    r#"{"text":"Do not enqueue this","request_id":"second","memory_turn":1}"#
                        .into()
                ))
                .await
                .unwrap()
                .status(),
            StatusCode::CONFLICT
        );
        assert_eq!(std::fs::read(&path).unwrap(), before);
        assert_eq!(
            routes
                .clone()
                .oneshot(json_post("/api/chat/memory-stop/cancel", "{}".into()))
                .await
                .unwrap()
                .status(),
            StatusCode::OK
        );
        let snapshot = memory_snapshot(&routes, "memory-stop", "blocked").await;
        assert!(snapshot["memory"]["next_turn_ordinal"].is_null());
        assert_eq!(snapshot["memory"]["last_report"]["status"], "unavailable");
        assert_eq!(snapshot["memory"]["blocked_reason"], "interrupted");
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        let bytes = std::fs::read(&path).unwrap();
        assert!(bytes.starts_with(&before));
        assert!(!String::from_utf8(bytes.clone())
            .unwrap()
            .contains("\"record\":\"rewrite\""));
        let native = mecha_core::session::Session::read(&path).unwrap();
        let recovery =
            mecha_core::memory_session::SessionMemory::open(&request, &native.meta.workspace)
                .unwrap();
        let retried = recovery.retry_chat(
            snapshot["memory"]["last_report"]["run_id"]
                .as_str()
                .unwrap(),
        );
        assert_eq!(
            retried.conversation_id, id,
            "blocked runtime must release its writer lease before host retry"
        );
        assert_ne!(
            retried.status,
            mecha_core::memory_session::SessionMemoryStatus::Retained
        );
        assert_eq!(
            routes
                .clone()
                .oneshot(json_post(
                    "/api/resume",
                    serde_json::json!({"id":id,"memory":"episodic"}).to_string()
                ))
                .await
                .unwrap()
                .status(),
            StatusCode::CONFLICT
        );
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        chat.stop().await;
        chat.drain().await;
        drop(routes);
        drop(chat);
        release.notify_waiters();
        server.abort();
        let _ = std::fs::remove_dir_all(door);
    }

    #[tokio::test]
    async fn chat_reads_never_create_and_explicit_open_is_guarded_and_idempotent() {
        let home = crate::testenv::HomeGuard::new("web-explicit-open");
        let chat = chat::test_chat();
        let app = app(Arc::clone(&chat));
        for method in ["GET", "HEAD"] {
            for suffix in ["", "/events", "/todo"] {
                let req = Request::builder()
                    .method(method)
                    .uri(format!("/api/chat/new{suffix}"))
                    .header(TAILSCALE_LOGIN, "owner@example.com")
                    .body(Body::empty())
                    .unwrap();
                assert_eq!(
                    app.clone().oneshot(req).await.unwrap().status(),
                    StatusCode::NOT_FOUND
                );
                assert!(!chat.sessions_dir().exists());
                assert!(!home.dir.join("work/web/new").exists());
            }
        }
        let mut forged = post("/api/chat/new", "");
        forged.headers_mut().remove("x-mecha-request");
        assert_eq!(
            app.clone().oneshot(forged).await.unwrap().status(),
            StatusCode::FORBIDDEN
        );
        assert!(!chat.sessions_dir().exists());
        for _ in 0..2 {
            assert_eq!(
                app.clone()
                    .oneshot(post("/api/chat/new", ""))
                    .await
                    .unwrap()
                    .status(),
                StatusCode::NO_CONTENT
            );
        }
        // One chat: its transcript, and beside it the setting it started
        // with (`chat::started_mode`), which is `ask` when the owner never
        // chose another.
        let mut made: Vec<String> = std::fs::read_dir(chat.sessions_dir())
            .unwrap()
            .map(|e| e.unwrap().path())
            .map(|p| {
                let kind = p.extension().unwrap().to_string_lossy().into_owned();
                if kind == "mode" {
                    assert_eq!(std::fs::read_to_string(&p).unwrap(), "ask started");
                }
                kind
            })
            .collect();
        made.sort();
        assert_eq!(made, ["jsonl", "mode"]);
        for suffix in ["", "/events", "/todo"] {
            let req = Request::builder()
                .uri(format!("/api/chat/new{suffix}"))
                .header(TAILSCALE_LOGIN, "owner@example.com")
                .body(Body::empty())
                .unwrap();
            assert_eq!(
                app.clone().oneshot(req).await.unwrap().status(),
                StatusCode::OK
            );
        }
        // The reads made nothing more: still the transcript and its setting.
        assert_eq!(std::fs::read_dir(chat.sessions_dir()).unwrap().count(), 2);
        // The page opens a chat before it reads it (`Chat.svelte`
        // `connect`), so its chip has the server's word for a new chat from
        // the first read, never its own default.
        let read = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/chat/new")
                    .header(TAILSCALE_LOGIN, "owner@example.com")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(body(read).await["mode"], "ask");
    }

    /// Settings → Chats reads and writes where a new chat starts, through
    /// its own route and nothing else: a word that is not a mode changes
    /// nothing, a forged request is refused before the handler, and the
    /// chat opened after a change starts there.
    #[tokio::test]
    async fn the_new_chat_setting_is_read_and_written_through_its_route() {
        let _home = crate::testenv::HomeGuard::new("web-start-mode");
        let chat = chat::test_chat();
        let app = app(Arc::clone(&chat));
        let read = |uri: &str| {
            Request::builder()
                .uri(uri)
                .header(TAILSCALE_LOGIN, "owner@example.com")
                .body(Body::empty())
                .unwrap()
        };
        let choose = |mode: &str| {
            Request::builder()
                .method("POST")
                .uri("/api/settings/chats")
                .header(TAILSCALE_LOGIN, "owner@example.com")
                .header("x-mecha-request", "1")
                .header("content-type", "application/json")
                .body(Body::from(serde_json::json!({ "mode": mode }).to_string()))
                .unwrap()
        };
        let setting = |app: Router| async move {
            body(app.oneshot(read("/api/settings/chats")).await.unwrap()).await
        };

        let unset = setting(app.clone()).await;
        assert_eq!(unset["new_chat_mode"], "ask");
        assert_eq!(unset["default"], "ask");
        assert!(unset["error"].is_null());

        let odd = app.clone().oneshot(choose("everything")).await.unwrap();
        assert_eq!(odd.status(), StatusCode::BAD_REQUEST);
        let mut forged = choose("allow");
        forged.headers_mut().remove("x-mecha-request");
        assert_eq!(
            app.clone().oneshot(forged).await.unwrap().status(),
            StatusCode::FORBIDDEN
        );
        assert_eq!(setting(app.clone()).await["new_chat_mode"], "ask");

        let chosen = app.clone().oneshot(choose("allow")).await.unwrap();
        assert_eq!(chosen.status(), StatusCode::OK);
        assert_eq!(setting(app.clone()).await["new_chat_mode"], "allow");
        assert_eq!(
            app.clone()
                .oneshot(post("/api/chat/fresh", ""))
                .await
                .unwrap()
                .status(),
            StatusCode::NO_CONTENT
        );
        let opened = body(app.clone().oneshot(read("/api/chat/fresh")).await.unwrap()).await;
        assert_eq!(opened["mode"], "allow");

        // A word this build does not know is said as unknown, with why.
        std::fs::write(chat.sessions_dir().join("new-chat.mode"), "plan").unwrap();
        let damaged = setting(app.clone()).await;
        assert!(damaged["new_chat_mode"].is_null());
        assert!(damaged["error"].as_str().unwrap().contains("plan"));
    }

    /// Point the graph redactor at nothing for the guard's lifetime: a test
    /// that deletes a conversation must never reach the owner's live graph,
    /// which `mecha-graph` on `PATH` and `~/.mecha-graph` would. Under the
    /// `HomeGuard` lock, which serialises every test that moves environment.
    struct NoGraph(Vec<(&'static str, Option<std::ffi::OsString>)>);
    impl NoGraph {
        fn under(home: &std::path::Path) -> Self {
            let saved = ["MECHA_GRAPH_BIN", "MECHA_GRAPH_DB"]
                .into_iter()
                .map(|k| (k, std::env::var_os(k)))
                .collect();
            std::env::set_var("MECHA_GRAPH_BIN", home.join("no-such-mecha-graph"));
            std::env::set_var("MECHA_GRAPH_DB", home.join("no-such-graph.db"));
            NoGraph(saved)
        }
    }
    impl Drop for NoGraph {
        fn drop(&mut self) {
            for (k, v) in &self.0 {
                match v {
                    Some(v) => std::env::set_var(k, v),
                    None => std::env::remove_var(k),
                }
            }
        }
    }

    #[tokio::test]
    async fn an_archived_chat_leaves_the_lists_and_a_deleted_one_leaves_no_trace() {
        const CANARY: &str = "the cartographer's lemon-yellow kayak";
        let home = crate::testenv::HomeGuard::new("web-archive-delete");
        let _graph = NoGraph::under(&home.dir);
        let chat = chat::test_chat_answering("noted", false);
        let app = app(Arc::clone(&chat));
        // Anywhere a trace could land: the moved home, and the door's own.
        let door = chat.sessions_dir().parent().unwrap().to_path_buf();
        let traces = |needle: &str| {
            let mut found = files_containing(&home.dir, needle);
            found.extend(files_containing(&door, needle));
            found
        };
        converse(&app, "chat-arch", CANARY).await;
        let rail = body(app.clone().oneshot(get("/api/sessions")).await.unwrap()).await;
        let id = rail["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["key"] == "chat-arch")
            .and_then(|r| r["id"].as_str())
            .unwrap()
            .to_string();
        let listed = |v: &serde_json::Value, id: &str| {
            v["sessions"]
                .as_array()
                .unwrap()
                .iter()
                .any(|r| r["id"] == id)
        };

        // Archive: out of the rail and the list, into the archive, and the
        // record untouched.
        let transcript = chat.sessions_dir().join(format!("{id}.jsonl"));
        let before = std::fs::read(&transcript).unwrap();
        let r = app
            .clone()
            .oneshot(post(&format!("/api/sessions/{id}/archive"), ""))
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::NO_CONTENT);
        assert!(!listed(
            &body(app.clone().oneshot(get("/api/sessions")).await.unwrap()).await,
            &id
        ));
        assert!(!listed(
            &body(app.clone().oneshot(get("/api/history")).await.unwrap()).await,
            &id
        ));
        let archived = body(
            app.clone()
                .oneshot(get("/api/history?archived=true"))
                .await
                .unwrap(),
        )
        .await;
        assert!(listed(&archived, &id), "{archived}");
        assert_eq!(std::fs::read(&transcript).unwrap(), before);

        let r = app
            .clone()
            .oneshot(post(&format!("/api/sessions/{id}/unarchive"), ""))
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::NO_CONTENT);
        assert!(listed(
            &body(app.clone().oneshot(get("/api/history")).await.unwrap()).await,
            &id
        ));

        // Opening an archived conversation un-archives it (owner's ruling).
        let r = app
            .clone()
            .oneshot(post(&format!("/api/sessions/{id}/archive"), ""))
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::NO_CONTENT);
        let r = app
            .clone()
            .oneshot(json_post(
                "/api/resume",
                serde_json::json!({ "id": id }).to_string(),
            ))
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        assert!(
            !mecha_core::archive::is_archived(chat.sessions_dir(), &id),
            "opening an archived conversation left it archived"
        );
        // Resumed under a new key; let it go again so the delete below can run.
        let r = app
            .clone()
            .oneshot(post(&format!("/api/sessions/{id}/archive"), ""))
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::NO_CONTENT);

        // A detached task run writing this conversation from another process:
        // delete refuses rather than remove its workspace mid-call.
        let markers = crate::commands::tasks::markers().unwrap();
        markers
            .mark_running_for("task-live", None, Some(&id))
            .unwrap();
        let busy = Request::builder()
            .method("DELETE")
            .uri(format!("/api/sessions/{id}"))
            .header(TAILSCALE_LOGIN, "owner@example.com")
            .header("x-mecha-request", "1")
            .body(Body::empty())
            .unwrap();
        assert_eq!(
            app.clone().oneshot(busy).await.unwrap().status(),
            StatusCode::CONFLICT
        );
        assert!(
            transcript.exists(),
            "a refused delete touched the transcript"
        );
        markers.clear("task-live");

        // A trigger's run writing this conversation the same way: its marker
        // names the transcript, and the delete refuses (review of #907).
        let triggers = mecha_core::trigger::TriggerStore::open_default().unwrap();
        triggers.mark_running("morning", None).unwrap();
        triggers.name_session("morning", &id).unwrap();
        let busy = Request::builder()
            .method("DELETE")
            .uri(format!("/api/sessions/{id}"))
            .header(TAILSCALE_LOGIN, "owner@example.com")
            .header("x-mecha-request", "1")
            .body(Body::empty())
            .unwrap();
        let r = app.clone().oneshot(busy).await.unwrap();
        assert_eq!(r.status(), StatusCode::CONFLICT);
        let why = String::from_utf8(
            axum::body::to_bytes(r.into_body(), usize::MAX)
                .await
                .unwrap()
                .to_vec(),
        )
        .unwrap();
        assert!(why.contains("`morning` trigger"), "{why}");
        assert!(
            transcript.exists(),
            "a refused delete touched the transcript"
        );
        triggers.clear_running("morning");

        // A marker store that cannot be read is not "no run": the delete
        // refuses rather than remove a workspace a run may be using.
        {
            use std::os::unix::fs::PermissionsExt;
            let dir = markers.dir().to_path_buf();
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o000)).unwrap();
            let blind = Request::builder()
                .method("DELETE")
                .uri(format!("/api/sessions/{id}"))
                .header(TAILSCALE_LOGIN, "owner@example.com")
                .header("x-mecha-request", "1")
                .body(Body::empty())
                .unwrap();
            let status = app.clone().oneshot(blind).await.unwrap().status();
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
            // Root reads a 000 directory anyway; only then is this vacuous.
            if std::fs::read_dir("/root").is_err() {
                assert_eq!(status, StatusCode::CONFLICT);
                assert!(transcript.exists());
            }
        }

        // Delete: a mutation like any other, so the intent header is required.
        let bare = Request::builder()
            .method("DELETE")
            .uri(format!("/api/sessions/{id}"))
            .header(TAILSCALE_LOGIN, "owner@example.com")
            .body(Body::empty())
            .unwrap();
        assert_eq!(
            app.clone().oneshot(bare).await.unwrap().status(),
            StatusCode::FORBIDDEN
        );
        assert!(transcript.exists());

        assert!(!traces(CANARY).is_empty(), "the canary was never recorded");
        // A file the chat wrote, so the delete's workspace purge is measured
        // rather than passing on an empty directory (review of #471).
        let ws = chat.work_dir().join("chat-arch");
        std::fs::create_dir_all(&ws).unwrap();
        std::fs::write(ws.join("notes.txt"), CANARY).unwrap();
        let del = Request::builder()
            .method("DELETE")
            .uri(format!("/api/sessions/{id}"))
            .header(TAILSCALE_LOGIN, "owner@example.com")
            .header("x-mecha-request", "1")
            .body(Body::empty())
            .unwrap();
        let r = app.clone().oneshot(del).await.unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        let report = body(r).await;
        assert_eq!(report["complete"], true, "{report}");
        let purged = report["removed"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r[0] == "workspace")
            .and_then(|r| r[1].as_u64());
        assert!(
            purged.is_some_and(|n| n > 0),
            "the workspace was kept: {report}"
        );
        assert!(!ws.exists());
        assert_eq!(traces(CANARY), Vec::<PathBuf>::new());
        assert_eq!(traces(&id), Vec::<PathBuf>::new());
        assert!(!listed(
            &body(app.clone().oneshot(get("/api/history")).await.unwrap()).await,
            &id
        ));
        assert!(!home.dir.join("work/web/chat-arch").exists());
    }

    #[tokio::test]
    async fn resumed_attachments_use_the_recorded_workspace_and_stream_downloads() {
        let home = crate::testenv::HomeGuard::new("web-resume-files");
        let chat = chat::test_chat();
        let app = app(Arc::clone(&chat));
        let ws = home.dir.join("task-workspace");
        std::fs::create_dir_all(&ws).unwrap();
        let session = mecha_core::session::Session::create(
            chat.sessions_dir(),
            mecha_core::session::SessionMeta {
                id: mecha_core::session::Session::new_id(),
                created_at: chrono::Utc::now(),
                provider: "test".into(),
                model: "test".into(),
                workspace: ws.clone(),
                title: Some("test attachment resume".into()),
                kind: Some(mecha_core::session::SessionKind::Test),
            },
        )
        .unwrap();
        let mut req = post("/api/resume", "");
        req.headers_mut()
            .insert("content-type", HeaderValue::from_static("application/json"));
        *req.body_mut() = Body::from(serde_json::json!({"id": session.meta.id}).to_string());
        let response = app.clone().oneshot(req).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let key = body(response).await["key"].as_str().unwrap().to_string();
        let response = app
            .clone()
            .oneshot(post(
                &format!("/api/chat/{key}/upload?name=x.txt"),
                "in the original jail",
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let path = body(response).await["path"].as_str().unwrap().to_string();
        assert_eq!(
            std::fs::read_to_string(ws.join(&path)).unwrap(),
            "in the original jail"
        );
        let req = Request::builder()
            .uri(format!("/api/chat/{key}/file?path={path}"))
            .header(TAILSCALE_LOGIN, "owner@example.com")
            .body(Body::empty())
            .unwrap();
        let response = app.oneshot(req).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response.headers()["content-type"],
            "application/octet-stream"
        );
        assert_eq!(
            to_bytes(response.into_body(), 100).await.unwrap().as_ref(),
            b"in the original jail"
        );
    }
}
