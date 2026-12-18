//! The guided `mecha setup` (ruling F14, `docs/FEATURES-DESIGN.md` §11): one
//! pass, never a detour. The owner, 2026-10-10: *"I don't want to have to
//! stop setup to run setup chat explicitly, that makes setup more confusing
//! and less easy."*
//!
//! Chat first, because nothing below it can be tested without it; then each
//! feature that is off as a plain yes or no, with what it does and what it
//! downloads; then every answer at once — one total, one yes — and the
//! installs. What is left (the charter, the scheduler, anything switched on
//! but not yet working) goes to `setup`'s own step loop afterwards.
//!
//! The questions are functions of a reader, so the answers a person can give
//! are tested without a terminal; the installs are `setup chat`'s and
//! `features enable`'s own, given the one yes rather than asking again.

use anyhow::Result;
use mecha_core::feature::{self, Feature};
use mecha_core::onboarding::{self, Facts, Status, Step};
use mecha_core::router_unit::Choice;
use std::io::{BufRead, Write};

/// What the owner chose for the chat model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum ChatPick {
    /// Something already answers prompts: nothing to do.
    Answering,
    /// The model recommended for this machine.
    Recommended,
    /// A GGUF the owner has.
    Own {
        model: std::path::PathBuf,
        mmproj: Option<std::path::PathBuf>,
    },
    /// A hosted provider instead: Anthropic, with its key from the
    /// environment.
    Hosted,
    /// A server answers but the config does not say what it serves: write
    /// what it reports, as the question named it.
    WriteServer(ServerToWrite),
    /// Not now.
    Skip,
}

/// A server to write down, named before the yes that writes it: where it
/// answers, what it serves, and what writing it changes — the reviewable
/// object is the thing itself (review of #631).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ServerToWrite {
    /// The address, and the model it says it serves.
    pub at: String,
    /// What the write does to the config.
    pub then: String,
}

/// What the chat question may offer on this machine.
#[derive(Debug, Clone, Default)]
pub(super) struct ChatOptions {
    /// The recommended model and its download, when one can be installed here.
    pub recommended: Option<(String, u64)>,
    /// Whether `setup chat` can install a router here at all — Linux or
    /// macOS, and nobody else's server on the port.
    pub can_install: bool,
    /// A server answers that the config does not describe.
    pub server: Option<ServerToWrite>,
    /// `ANTHROPIC_API_KEY` is set.
    pub hosted_key: bool,
}

/// One line read and trimmed; end of input reads as an empty answer.
fn line(read: &mut impl BufRead) -> Result<String> {
    Ok(answer(read)?.unwrap_or_default())
}

/// One line read and trimmed, or `None` at the end of input — which is never
/// the same as Enter: Enter takes a default, the end of input takes nothing.
fn answer(read: &mut impl BufRead) -> Result<Option<String>> {
    let mut l = String::new();
    Ok((read.read_line(&mut l)? > 0).then(|| l.trim().to_string()))
}

fn prompt(text: &str) -> Result<()> {
    print!("{text}");
    std::io::stdout().flush()?;
    Ok(())
}

fn gib(bytes: u64) -> String {
    format!("{:.1} GiB", bytes as f64 / 1_073_741_824.0)
}

/// `~` and `~/…` as a shell would expand them; anything else as typed.
fn expand_home(typed: &str) -> std::path::PathBuf {
    match (typed, dirs::home_dir()) {
        ("~", Some(h)) => h,
        (t, Some(h)) if t.starts_with("~/") => h.join(&t[2..]),
        (t, _) => t.into(),
    }
}

/// The chat question. The menu holds only what this machine can do: no
/// install offered where `setup chat` would refuse, no recommended model
/// where none fits.
pub(super) fn ask_chat(read: &mut impl BufRead, o: &ChatOptions) -> Result<ChatPick> {
    println!("\nChat model");
    if let Some(server) = &o.server {
        println!(
            "  A server answers here, and the config does not say what it serves:\n    \
             {}\n  Setup can write what it reports about itself: {}.",
            server.at, server.then
        );
        // End of input is not Enter: nothing is written by a Ctrl-D; and an
        // answer it cannot read is asked again, never taken as no (review of
        // #631).
        loop {
            prompt("  Write it? [Y/n] ")?;
            match answer(read)?.map(|a| a.to_ascii_lowercase()).as_deref() {
                Some("" | "y" | "yes") => return Ok(ChatPick::WriteServer(server.clone())),
                Some("n" | "no") => return Ok(ChatPick::Skip),
                None => {
                    println!();
                    return Ok(ChatPick::Skip);
                }
                Some(other) => println!("  `{other}` is not y or n"),
            }
        }
    }
    let mut menu: Vec<(String, ChatPick)> = Vec::new();
    if o.can_install {
        if let Some((model, bytes)) = &o.recommended {
            menu.push((
                format!(
                    "Use the recommended model: {model} ({} download)",
                    gib(*bytes)
                ),
                ChatPick::Recommended,
            ));
        }
        menu.push((
            "Use a GGUF I already have".into(),
            ChatPick::Own {
                model: Default::default(),
                mmproj: None,
            },
        ));
    } else {
        println!(
            "  Nothing answers prompts yet, and setup cannot install a local model here: that \
             needs Linux or macOS and :8080 free, and a config whose local provider is this machine's \
             router. Start your own server and run `mecha setup --write`, or use a hosted model."
        );
    }
    menu.push((
        format!(
            "Use a hosted model instead (Anthropic{})",
            if o.hosted_key {
                " — your ANTHROPIC_API_KEY is set"
            } else {
                " — needs ANTHROPIC_API_KEY"
            }
        ),
        ChatPick::Hosted,
    ));
    menu.push(("Skip for now".into(), ChatPick::Skip));
    for (i, (text, _)) in menu.iter().enumerate() {
        println!("  {}) {text}", i + 1);
    }
    loop {
        prompt("  Which? [1] ")?;
        // End of input is a skip, never a loop that cannot end.
        let Some(answer) = answer(read)? else {
            println!();
            return Ok(ChatPick::Skip);
        };
        let pick = if answer.is_empty() {
            Some(0)
        } else {
            answer.parse::<usize>().ok().and_then(|n| n.checked_sub(1))
        };
        match pick.and_then(|i| menu.get(i)) {
            Some((_, ChatPick::Own { .. })) => return ask_own(read),
            Some((_, pick)) => return Ok(pick.clone()),
            None => println!("  `{answer}` is not one of the choices"),
        }
    }
}

/// The owner's own GGUF: a path that is a file, and its projector if any.
fn ask_own(read: &mut impl BufRead) -> Result<ChatPick> {
    loop {
        prompt("  Path to the model's GGUF (Enter to skip): ")?;
        let typed = line(read)?;
        if typed.is_empty() {
            return Ok(ChatPick::Skip);
        }
        let model = expand_home(&typed);
        if !model.is_file() {
            println!("  {} is not a file", model.display());
            continue;
        }
        // Checked here as the model is, so a typo is caught before llama.cpp
        // is fetched rather than after (review of #631).
        let mmproj = loop {
            prompt("  Its vision projector (mmproj), or Enter for none: ")?;
            let typed = line(read)?;
            if typed.is_empty() {
                break None;
            }
            let path = expand_home(&typed);
            if path.is_file() {
                break Some(path);
            }
            println!("  {} is not a file", path.display());
        };
        return Ok(ChatPick::Own { model, mmproj });
    }
}

/// A feature to ask about: one that is off, unanswered, and has a switch.
#[derive(Debug, Clone)]
pub(super) struct Question {
    pub feature: Feature,
    /// What `features enable` would download for it, when it installs
    /// anything here; `None` when it installs nothing.
    pub bytes: Option<u64>,
    /// The part of `bytes` that is llama.cpp — shared by every plan that
    /// names it, so counted once in the total.
    pub pieces: Vec<(String, u64)>,
}

/// The features `setup` would offer one by one — the optional, unanswered
/// ones — in the order setup lists them.
pub(super) fn feature_questions(steps: &[Step]) -> Vec<Feature> {
    steps
        .iter()
        .filter(|s| s.optional && s.status == Status::Missing)
        .filter_map(|s| Feature::parse(&s.id))
        .filter(|f| f.has_switch())
        .collect()
}

/// The answers to the feature questions: switched on, and never to be
/// asked about again. Anything else is *not now*.
#[derive(Debug, Default, PartialEq)]
pub(super) struct Answers {
    pub yes: Vec<Feature>,
    pub never: Vec<Feature>,
    /// How many questions were answered before the input ended: the rest
    /// were never asked, so they are neither asked nor settled (review of
    /// #631).
    pub answered: usize,
}

/// What a yes to `f` switches on besides it — the same ids the install runs,
/// so the sentence and the act cannot drift, and nothing already on.
fn also_enables(cfg: &mecha_core::config::Config, f: Feature) -> Vec<String> {
    enable_ids(&feature::enable_command(cfg, f))
        .into_iter()
        .filter(|id| id != f.id())
        .collect()
}

/// Each feature as yes, no, or never, with what it is and what it downloads.
/// `never` is the step loop's answer kept: *not now* is about today, *never*
/// is about the install (review of #631).
pub(super) fn ask_features(
    read: &mut impl BufRead,
    qs: &[Question],
    cfg: &mecha_core::config::Config,
) -> Result<Answers> {
    println!("\nFeatures — enable each? (all can be changed later with `mecha features`)");
    let mut answers = Answers::default();
    for q in qs {
        let cost = match q.bytes {
            Some(b) if b > 0 => format!(" ({} download)", gib(b)),
            // The browser's image on a Mac is built at the yes, with no
            // plan to price it; said here, before the yes (#649), since
            // the build that follows asks nothing more.
            _ if cfg!(target_os = "macos") && q.feature == Feature::Browser => {
                " (builds a Linux VM image here: Chrome for Testing and Debian's \
                 packages, downloaded; a few minutes, size not known ahead)"
                    .to_string()
            }
            _ => String::new(),
        };
        // A yes switches on what the feature needs too, so it is said here
        // rather than discovered (found on review of #631).
        let needs = also_enables(cfg, q.feature);
        let needs = if needs.is_empty() {
            String::new()
        } else {
            format!(" — a yes switches on {} too", needs.join(", "))
        };
        println!("  {}{cost}{needs}", q.feature.label());
        let blurb = onboarding::blurb(q.feature);
        if !blurb.is_empty() {
            println!("    {blurb}");
        }
        // An answer it cannot read is asked again, as the chat menu does — a
        // typo folded into no would settle the feature without a word
        // (review of #631).
        let answer = loop {
            prompt("    Enable? [y/N/never] ")?;
            // End of input ends the questions: the rest are not asked to
            // nobody.
            let Some(answer) = answer(read)? else {
                println!();
                return Ok(answers);
            };
            let answer = answer.to_ascii_lowercase();
            if matches!(
                answer.as_str(),
                "" | "n" | "no" | "y" | "yes" | "never" | "n!"
            ) {
                break answer;
            }
            println!("    `{answer}` is not y, n or never");
        };
        answers.answered += 1;
        match answer.as_str() {
            "y" | "yes" => answers.yes.push(q.feature),
            "never" | "n!" => answers.never.push(q.feature),
            _ => {}
        }
    }
    Ok(answers)
}

/// What is about to happen, said before the one yes that starts it.
pub(super) fn summary(
    chat: &ChatPick,
    chat_bytes: u64,
    features: &[Feature],
    total: u64,
) -> String {
    let mut out = String::from("\nReady:\n");
    match chat {
        ChatPick::Recommended => out.push_str(&format!(
            "  the recommended chat model and the router that serves it ({})\n",
            gib(chat_bytes)
        )),
        ChatPick::Own { model, .. } => out.push_str(&format!(
            "  the router, serving {}{}\n",
            model.display(),
            if chat_bytes > 0 {
                format!(" (llama.cpp, {})", gib(chat_bytes))
            } else {
                String::new()
            }
        )),
        ChatPick::Hosted => out.push_str("  Anthropic as the default provider\n"),
        ChatPick::WriteServer(s) => out.push_str(&format!("  {}: {}\n", s.at, s.then)),
        ChatPick::Answering | ChatPick::Skip => {}
    }
    for f in features {
        out.push_str(&format!("  {}\n", f.label()));
    }
    if total > 0 {
        out.push_str(&format!(
            "{} to download, less whatever is already in the cache.\n",
            gib(total)
        ));
    }
    out
}

/// Start? — the one confirmation, defaulting to yes since every line above
/// it was already answered.
pub(super) fn ask_start(read: &mut impl BufRead) -> Result<bool> {
    prompt("Start? [Y/n] ")?;
    // End of input is not Enter: nothing is started by a Ctrl-D (found on
    // review of #631) — a Ctrl-D at the one confirmation began the downloads.
    let Some(answer) = answer(read)? else {
        println!();
        return Ok(false);
    };
    Ok(matches!(
        answer.to_ascii_lowercase().as_str(),
        "" | "y" | "yes"
    ))
}

/// The step a hosted pick with no key leaves: the key, named by its
/// variable. No command fixes it — the key is the owner's to set.
fn key_step(var: &str) -> Step {
    Step {
        id: "provider-credential".into(),
        title: "A provider that can answer".into(),
        status: Status::Missing,
        detail: format!(
            "The default provider is now `anthropic`, and {var} is not set — so nothing answers \
             yet. Set it in your shell and start a new one; mecha keeps the variable's name, \
             never the key."
        ),
        remedy: None,
        optional: false,
        undo: None,
    }
}

/// The steps the chat question answers. Alternatives, not a pair:
/// `onboarding::plan` emits `local-server` for a local default provider and
/// `provider-credential` otherwise, never both.
pub(super) const CHAT_STEPS: [&str; 2] = ["local-server", "provider-credential"];

/// Whether something can already answer a prompt: neither of the steps that
/// say whether one can is outstanding.
fn chat_answering(steps: &[Step]) -> bool {
    !steps
        .iter()
        .any(|s| CHAT_STEPS.contains(&s.id.as_str()) && s.status != Status::Done)
}

/// What the guided pass did with the steps: which it asked about, so
/// `setup`'s own loop does not ask again, and which it settled — answered no
/// or never, or done — so the checklist after it leaves them out. A yes that
/// did not install is asked, not settled (review of #631).
#[derive(Debug, Default)]
pub(super) struct Guided {
    pub asked: Vec<String>,
    pub settled: Vec<String>,
    /// What the pass's own answers left open that the checklist from before
    /// them could not say: a hosted pick with no key settles the local
    /// server it declined, and leaves the key (review of #631).
    pub open: Vec<Step>,
}

/// The features a pass settled: every one asked, less a yes that did not
/// end up on.
fn settled_features(asked: &[Feature], chosen: &[Feature], enabled: &[Feature]) -> Vec<String> {
    asked
        .iter()
        .filter(|f| !chosen.contains(f) || enabled.contains(f))
        .map(|f| f.id().to_string())
        .collect()
}

/// The guided pass.
pub(super) async fn run(
    cfg: &mecha_core::config::Config,
    provider_name: &str,
    steps: &[Step],
    facts: &Facts,
    home: &std::path::Path,
    read: &mut impl BufRead,
) -> Result<Guided> {
    // The chat steps are settled only once the answer settled them, so a
    // skip, a "no" to Start, or a failed install leaves them on the
    // checklist `setup` prints after this (review of #631).
    let mut guided = Guided {
        asked: CHAT_STEPS.iter().map(|s| s.to_string()).collect(),
        settled: Vec::new(),
        open: Vec::new(),
    };
    let settle_chat = |guided: &mut Guided| {
        guided
            .settled
            .extend(CHAT_STEPS.iter().map(|s| s.to_string()));
    };

    // --- the chat question, and what answering it would cost
    // A server to write down: one the config names but misdescribes, or one
    // the probe found that nothing in the config names — the second surfaces
    // as `provider-credential`, never as `local-server` (review of #631).
    let found = match &facts.local_probe {
        onboarding::LocalProbe::Found(found) => Some(found),
        _ => None,
    };
    let server_disagrees = found.is_some()
        || steps
            .iter()
            .any(|s| s.id == "local-server" && s.status == Status::Wrong);
    // Whether `setup chat` could install here is asked only when nothing
    // answers prompts and no server is merely misdescribed — a hosted
    // provider missing its key included, so the local route is offered there
    // too.
    // Nor for a local provider that names a server elsewhere: `setup chat`
    // leaves it as it is, so installing the router would not answer for it
    // (the same rule as the `local-server` step's remedy, review of #627).
    let elsewhere = cfg.providers.get(provider_name).is_some_and(|p| {
        p.kind == "local"
            && !mecha_core::router_unit::names_this_router(
                p,
                mecha_core::router_unit::Naming::shipped().port,
            )
    });
    let ready = if !chat_answering(steps)
        && !server_disagrees
        && !elsewhere
        && mecha_core::router_unit::installs_here()
    {
        // Prints its own reason when it will not install here.
        match super::setup_chat::prepare().await {
            Ok(r) => r,
            Err(e) => {
                println!("  {e:#}");
                None
            }
        }
    } else {
        None
    };
    let chat = if chat_answering(steps) {
        if let Some(s) = steps.iter().find(|s| s.id == "local-server") {
            println!("\n✓ Chat: {}", s.detail);
        }
        ChatPick::Answering
    } else {
        let options = ChatOptions {
            recommended: ready.as_ref().and_then(|r| {
                r.row
                    .map(|row| (row.model.to_string(), r.row_bytes().unwrap_or(0)))
            }),
            can_install: ready.is_some(),
            server: if let Some(found) = found {
                Some(ServerToWrite {
                    at: format!("{}{}", found.base_url, serving(&found.props)),
                    then: if cfg.default_provider == "local" {
                        "written as [providers.local]".into()
                    } else {
                        "written as [providers.local], and made the default provider".into()
                    },
                })
            } else if server_disagrees {
                let at = cfg
                    .providers
                    .get(provider_name)
                    .and_then(|p| p.base_url.clone())
                    .unwrap_or_default();
                Some(ServerToWrite {
                    at: format!(
                        "{at}{}",
                        facts.props.as_ref().map(serving).unwrap_or_default()
                    ),
                    then: format!("its settings written into [providers.{provider_name}]"),
                })
            } else {
                None
            },
            hosted_key: std::env::var_os("ANTHROPIC_API_KEY").is_some(),
        };
        ask_chat(read, &options)?
    };
    let engine_for_chat = match (&chat, &ready) {
        (ChatPick::Recommended | ChatPick::Own { .. }, Some(r)) => r.engine_bytes.unwrap_or(0),
        _ => 0,
    };
    let chat_bytes = match (&chat, &ready) {
        (ChatPick::Recommended, Some(r)) => r.row_bytes().unwrap_or(0) + engine_for_chat,
        (ChatPick::Own { .. }, Some(_)) => engine_for_chat,
        _ => 0,
    };

    // --- the features, each with what it would download here
    let asked = feature_questions(steps);
    // A machine that could not be read prices nothing, and asks anyway:
    // setup must not fail before its first question over a size.
    let questions = if asked.is_empty() {
        Vec::new()
    } else {
        price(cfg, &asked).unwrap_or_else(|e| {
            println!("\n(sizes unavailable: {e:#})");
            asked
                .iter()
                .map(|f| Question {
                    feature: *f,
                    bytes: None,
                    pieces: Vec::new(),
                })
                .collect()
        })
    };
    let Answers {
        yes: chosen,
        never,
        answered,
    } = if questions.is_empty() {
        Answers::default()
    } else {
        ask_features(read, &questions, cfg)?
    };
    // Only what was put to the owner: a Ctrl-D part way down leaves the rest
    // unasked, on the checklist and offered by the step loop.
    let asked = &asked[..answered.min(asked.len())];
    guided
        .asked
        .extend(asked.iter().map(|f| f.id().to_string()));
    // A preference, not an install: recorded now, whatever Start says.
    for f in &never {
        match onboarding::decline(home, f.id()) {
            Ok(wrote) => {
                println!(
                    "noted — `{}` will not be offered again (`mecha setup --undecline {}` \
                     undoes it)",
                    f.id(),
                    f.id()
                );
                super::setup::report_salvage(wrote.salvaged);
            }
            Err(e) => println!("could not record that for `{}`: {e}", f.id()),
        }
    }

    // --- one total, one yes
    let total = chat_bytes + features_total(&questions, &chosen, engine_for_chat > 0);
    let nothing = matches!(chat, ChatPick::Answering | ChatPick::Skip) && chosen.is_empty();
    if nothing {
        guided.settled.extend(settled_features(asked, &chosen, &[]));
        return Ok(guided);
    }
    print!("{}", summary(&chat, chat_bytes, &chosen, total));
    // A build here is said before the yes, as `setup chat` and `features
    // enable` say it: the figure above is its source, and the compile is the
    // wait (review of #643).
    if engine_for_chat > 0 && ready.as_ref().is_some_and(|r| r.engine_built) {
        println!(
            "  llama.cpp is built on this machine — no release build fits it — so after its \
             source downloads, it compiles: minutes for the CPU, longer for CUDA."
        );
    }
    // The speech server, when a yes brings it, is said before the one yes
    // too: a build, and weights licensed for non-commercial use only — what
    // `features enable` says, and only there after this question (review of
    // #649).
    if brings_speech(&questions, &chosen) {
        println!(
            "  the speech server is built on this machine from its pinned commit (about seven \
             minutes on a GB10). {}",
            mecha_core::speech_unit::NOTICE
        );
    }
    if !ask_start(read)? {
        println!("Nothing was installed or switched on. `mecha setup` asks again.");
        guided.settled.extend(settled_features(asked, &chosen, &[]));
        return Ok(guided);
    }

    // --- the installs, in the order they were asked
    match &chat {
        ChatPick::Recommended | ChatPick::Own { .. } => {
            if let Some(ready) = &ready {
                let choice = match &chat {
                    ChatPick::Own { model, mmproj } => Choice::Own {
                        model: model.clone(),
                        mmproj: mmproj.clone(),
                    },
                    _ => Choice::Recommended,
                };
                println!("\nInstalling the chat model…");
                match super::setup_chat::install_choice(cfg, ready, &choice, true).await {
                    Ok(()) => settle_chat(&mut guided),
                    Err(e) => {
                        println!("the chat model was not installed: {e:#}");
                        println!("`mecha setup chat` tries it again on its own.");
                    }
                }
            }
        }
        ChatPick::Hosted => {
            // Caught, as the install's failure is: one Start covered every
            // answer, so one write that fails must not cost the features.
            let moved = match super::setup::offer_default("anthropic", &cfg.default_provider, true)
            {
                Ok(()) => true,
                Err(e) => {
                    println!("the default provider was not changed: {e:#}");
                    false
                }
            };
            // Settled only when the key resolves: a default with no key
            // answers nothing, and the checklist must still say so — by the
            // key, not by the local server the owner just chose against,
            // which is the step the checklist from before the pick holds
            // (review of #631).
            let anthropic = cfg.providers.get("anthropic");
            let keyed = anthropic.is_some_and(|p| p.resolve_api_key().is_some());
            if keyed {
                settle_chat(&mut guided);
            } else if moved {
                settle_chat(&mut guided);
                let var = anthropic
                    .and_then(|p| p.api_key_env.as_deref())
                    .unwrap_or("ANTHROPIC_API_KEY");
                guided.open.push(key_step(var));
            }
            if std::env::var_os("ANTHROPIC_API_KEY").is_none() {
                println!(
                    "Set ANTHROPIC_API_KEY in your shell (`export ANTHROPIC_API_KEY=…`) and start \
                     a new one — mecha keeps the variable's name, never the key."
                );
            }
        }
        ChatPick::WriteServer(_) => {
            let written = match (found, &facts.props) {
                (Some(found), _) => super::setup::write_local_provider(found, true),
                (None, Some(props)) => super::setup::offer_settings(provider_name, props, true),
                (None, None) => Ok(false),
            };
            match written {
                Ok(true) => settle_chat(&mut guided),
                Ok(false) => {}
                Err(e) => println!("the server's settings were not written: {e:#}"),
            }
        }
        ChatPick::Answering | ChatPick::Skip => {}
    }
    // One feature at a time, each with what it needs: a batch is
    // all-or-nothing in `plan_enable`, so one yes whose requirement was
    // answered no cost every other yes (found on review of #631).
    let mut enabled = Vec::new();
    // Every feature a yes switched on, its dependencies with it: wired in one
    // write after the last, so one `[outbox]` stages every server feature's
    // sends (review of #669, pass 4).
    let mut switched = Vec::new();
    for f in &chosen {
        // Caught like the writes above: one config that will not load must
        // not cost the yeses after it and the checklist.
        let now = match mecha_core::config::Config::load_global() {
            Ok(c) => c,
            Err(e) => {
                println!("`{}` not enabled: {e:#} — `mecha setup` asks again", f.id());
                continue;
            }
        };
        let ids = enable_ids(&feature::enable_command(&now, *f));
        if ids.is_empty() {
            continue;
        }
        println!("\nEnabling {}…", ids.join(", "));
        match super::features::enable_unwired(&ids, false, false, false, true, true).await {
            Ok(on) => {
                enabled.push(*f);
                switched.extend(on);
            }
            Err(e) => println!("`{}` not enabled: {e:#} — `mecha setup` asks again", f.id()),
        }
    }
    // Caught like the writes above: a config that will not take the wiring
    // must not cost the sign-ins and the checklist after it.
    if let Err(e) = super::features::mcp_entries(&switched) {
        let ids: Vec<&str> = switched.iter().map(|f| f.id()).collect();
        println!(
            "the servers were not wired: {e:#} — `mecha features enable {}` writes them",
            ids.join(" ")
        );
    }
    if !switched.is_empty() {
        println!("{}", super::features::RESTART_NOTE);
    }
    if !enabled.is_empty() {
        // Caught like the writes above: a sign-in that cannot be read must
        // not cost the checklist after it.
        if let Err(e) = sign_ins(&enabled, home) {
            println!("the sign-ins could not be checked: {e:#} — `mecha setup` asks again");
        }
    }
    guided
        .settled
        .extend(settled_features(asked, &chosen, &enabled));
    Ok(guided)
}

/// `, serving "<model>"` when the server names one.
fn serving(props: &mecha_core::provider::preflight::Props) -> String {
    props
        .model_alias
        .as_deref()
        .map(|m| format!(", serving {m:?}"))
        .unwrap_or_default()
}

/// The ids `feature::enable_command` names — the feature and every switch it
/// hangs on that is not on yet, dependencies first.
pub(super) fn enable_ids(command: &str) -> Vec<String> {
    command
        .split_whitespace()
        .skip_while(|w| *w != "enable")
        .skip(1)
        .map(str::to_string)
        .collect()
}

/// What each chosen feature would download here — through `enable`'s own
/// plan, so the figure asked about is the figure fetched.
fn price(cfg: &mecha_core::config::Config, features: &[Feature]) -> Result<Vec<Question>> {
    let chat_here = mecha_core::install::chat_runs_here(cfg);
    // The machine is read only when some question would install something.
    if !features
        .iter()
        .any(|f| mecha_core::install::may_offer(*f, chat_here))
    {
        return Ok(features
            .iter()
            .map(|f| Question {
                feature: *f,
                bytes: None,
                pieces: Vec::new(),
            })
            .collect());
    }
    let m = mecha_core::sidecar::Machinery::real()?;
    let machine = mecha_core::recommend::Machine::read()?;
    let hub = mecha_core::fetch::hub_dir()?;
    let nvidia = std::cell::OnceCell::new();
    let read_nvidia = || *nvidia.get_or_init(mecha_core::engine::read_nvidia);
    let mut out = Vec::new();
    for f in features {
        let (bytes, pieces) = if mecha_core::install::may_offer(*f, chat_here) {
            let mut p = mecha_core::sidecar::plan(*f, &m, &machine, &hub, false)?;
            mecha_core::install::price(&mut p, chat_here, read_nvidia);
            (Some(p.download_bytes), pieces(&p))
        } else {
            (None, Vec::new())
        };
        out.push(Question {
            feature: *f,
            bytes,
            pieces,
        });
    }
    Ok(out)
}

/// The key the engine's piece goes by.
const ENGINE: &str = "sidecar:llama";

/// Every download a plan's `download_bytes` sums, by what it is: the
/// sidecars it fetches and the pinned files outside the chat slot — so a
/// piece two plans share (llama.cpp, the embeddings model) is known as one.
fn pieces(p: &mecha_core::sidecar::Plan) -> Vec<(String, u64)> {
    let sidecars = p
        .sidecars
        .iter()
        .filter_map(|s| s.bytes.map(|b| (format!("sidecar:{}", s.id), b)));
    let files = p
        .files
        .iter()
        .filter(|f| f.slot != "chat")
        .filter_map(|f| match f.state {
            mecha_core::sidecar::FileState::Download { bytes } => {
                Some((format!("file:{}/{}", f.repo.unwrap_or(""), f.path), bytes))
            }
            _ => None,
        });
    sidecars.chain(files).collect()
}

/// Whether a yes installs the speech server: a chosen feature's plan prices
/// it, which `install::price` does only where it is offered.
fn brings_speech(questions: &[Question], chosen: &[Feature]) -> bool {
    let key = format!("sidecar:{}", mecha_core::speech_unit::ID);
    questions
        .iter()
        .any(|q| chosen.contains(&q.feature) && q.pieces.iter().any(|(k, _)| *k == key))
}

/// The chosen features' downloads, each piece counted once however many plans
/// name it — llama.cpp and a shared model file alike (review of #631) — and
/// the engine not at all when the chat install already brings it.
pub(super) fn features_total(qs: &[Question], chosen: &[Feature], engine_counted: bool) -> u64 {
    let mut seen = std::collections::BTreeSet::new();
    let mut total = 0u64;
    for q in qs.iter().filter(|q| chosen.contains(&q.feature)) {
        total += q.bytes.unwrap_or(0);
        for (key, bytes) in &q.pieces {
            let again = !seen.insert(key.as_str());
            if again || (engine_counted && key == ENGINE) {
                total = total.saturating_sub(*bytes);
            }
        }
    }
    total
}

/// A feature switched on but not ready only for want of an account is signed
/// in to now, while the owner is here (F14 item 2): its own next command,
/// run at this terminal.
fn sign_ins(chosen: &[Feature], home: &std::path::Path) -> Result<()> {
    let cfg = mecha_core::config::Config::load_global()?;
    let rows = feature::all(&feature::Facts::read(home, &cfg));
    for f in chosen {
        let Some(row) = rows.iter().find(|r| r.id == *f) else {
            continue;
        };
        match (&row.state, row.next.as_deref()) {
            (feature::State::On { .. }, _) => println!("`{}` is on", f.id()),
            (feature::State::Unready { reason, .. }, Some(next)) => {
                println!("\n`{}` needs one more thing: {reason}.", f.id());
                // A sign-in only — the `auth` the feature is waiting on. An
                // install (`cargo install mecha-mail`) was neither listed nor
                // counted before the one Start, so it is named, not run
                // (review of #631).
                match onboarding::runnable(next) {
                    Some((argv, true)) => {
                        println!("Running `{}`…", argv.join(" "));
                        // A stale copy is refused by name, never run.
                        let status = super::features::remedy_program(&argv[0])
                            .map_err(|why| println!("not run: {why}"))
                            .and_then(|program| {
                                std::process::Command::new(program)
                                    .args(&argv[1..])
                                    .status()
                                    .map_err(|_| ())
                            });
                        if !matches!(status, Ok(s) if s.success()) {
                            println!("that did not finish — `mecha setup` asks again");
                        }
                    }
                    _ => println!("Next: {next}"),
                }
            }
            (state, next) => println!(
                "`{}` reads {}{}",
                f.id(),
                state.word(),
                next.map(|n| format!(" — next: {n}")).unwrap_or_default()
            ),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reader(s: &str) -> std::io::Cursor<Vec<u8>> {
        std::io::Cursor::new(s.as_bytes().to_vec())
    }

    fn options() -> ChatOptions {
        ChatOptions {
            recommended: Some(("Qwen-x".into(), 22 << 30)),
            can_install: true,
            server: None,
            hosted_key: false,
        }
    }

    /// Enter takes the recommended model; each number is its line; a hosted
    /// model and skipping are always there.
    #[test]
    fn the_chat_menu_reads_each_answer() {
        assert_eq!(
            ask_chat(&mut reader("\n"), &options()).unwrap(),
            ChatPick::Recommended
        );
        assert_eq!(
            ask_chat(&mut reader("1\n"), &options()).unwrap(),
            ChatPick::Recommended
        );
        assert_eq!(
            ask_chat(&mut reader("3\n"), &options()).unwrap(),
            ChatPick::Hosted
        );
        assert_eq!(
            ask_chat(&mut reader("4\n"), &options()).unwrap(),
            ChatPick::Skip
        );
        // A wrong answer asks again; end of input skips rather than loops.
        assert_eq!(
            ask_chat(&mut reader("9\n3\n"), &options()).unwrap(),
            ChatPick::Hosted
        );
        assert_eq!(
            ask_chat(&mut reader("9\n"), &options()).unwrap(),
            ChatPick::Skip
        );
    }

    /// Where nothing can be installed, the menu offers only what can be
    /// done: the numbering is of what is shown.
    #[test]
    fn the_menu_offers_no_install_where_none_can_run() {
        let o = ChatOptions {
            can_install: false,
            ..options()
        };
        assert_eq!(ask_chat(&mut reader("1\n"), &o).unwrap(), ChatPick::Hosted);
        assert_eq!(ask_chat(&mut reader("2\n"), &o).unwrap(), ChatPick::Skip);
        // No recommended row: the GGUF is first.
        let o = ChatOptions {
            recommended: None,
            ..options()
        };
        assert_eq!(ask_chat(&mut reader("1\n\n"), &o).unwrap(), ChatPick::Skip);
    }

    /// A hosted pick with no key leaves the key open, by the variable the
    /// table names — never the local server it chose against.
    #[test]
    fn a_hosted_pick_with_no_key_leaves_the_key() {
        let step = key_step("MY_KEY");
        assert_eq!(step.id, "provider-credential");
        assert!(CHAT_STEPS.contains(&step.id.as_str()));
        assert_eq!(step.status, Status::Missing);
        assert!(step.detail.contains("MY_KEY"), "{}", step.detail);
        assert!(step.remedy.is_none() && !step.optional);
    }

    /// The speech server's notice is owed only where a yes brings it.
    #[test]
    fn the_speech_notice_follows_a_yes_that_installs_it() {
        let q = |feature, pieces: Vec<(String, u64)>| Question {
            feature,
            bytes: None,
            pieces,
        };
        let voice = q(Feature::Voice, vec![("sidecar:speech".into(), 391_661)]);
        let quiet = q(Feature::Voice, vec![("sidecar:stt".into(), 1)]);
        assert!(brings_speech(
            std::slice::from_ref(&voice),
            &[Feature::Voice]
        ));
        assert!(!brings_speech(&[voice], &[Feature::Web]), "not chosen");
        assert!(
            !brings_speech(&[quiet], &[Feature::Voice]),
            "not offered here"
        );
    }

    /// A GGUF must be a file; asked again until it is, Enter to give up.
    #[test]
    fn an_own_gguf_is_a_file() {
        let dir = std::env::temp_dir().join(format!("mecha-f14-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let gguf = dir.join("m.gguf");
        std::fs::write(&gguf, b"").unwrap();
        let answers = format!("2\n{}/missing.gguf\n{}\n\n", dir.display(), gguf.display());
        let got = ask_chat(&mut reader(&answers), &options()).unwrap();
        // The projector likewise: a typo asked again, not fetched past.
        let proj = format!(
            "2\n{}\n{}/missing.mmproj\n{}\n",
            gguf.display(),
            dir.display(),
            gguf.display()
        );
        let with_proj = ask_chat(&mut reader(&proj), &options()).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(
            got,
            ChatPick::Own {
                model: gguf.clone(),
                mmproj: None
            }
        );
        assert_eq!(
            with_proj,
            ChatPick::Own {
                model: gguf.clone(),
                mmproj: Some(gguf.clone())
            }
        );
    }

    /// A server that answers but disagrees is one question, defaulting to
    /// writing what it reports.
    #[test]
    fn a_disagreeing_server_is_asked_to_be_written_down() {
        let server = ServerToWrite {
            at: "http://127.0.0.1:8080, serving \"model-x\"".into(),
            then: "written as [providers.local], and made the default provider".into(),
        };
        let o = ChatOptions {
            server: Some(server.clone()),
            ..options()
        };
        assert_eq!(
            ask_chat(&mut reader("\n"), &o).unwrap(),
            ChatPick::WriteServer(server.clone())
        );
        // What the yes writes is named in the summary before Start.
        let s = summary(&ChatPick::WriteServer(server.clone()), 0, &[], 0);
        assert!(s.contains("127.0.0.1:8080") && s.contains("model-x"), "{s}");
        assert!(s.contains("default provider"), "{s}");
        assert_eq!(ask_chat(&mut reader("n\n"), &o).unwrap(), ChatPick::Skip);
        // A typo is asked again, never read as no (review of #631).
        assert_eq!(
            ask_chat(&mut reader("yse\n\n"), &o).unwrap(),
            ChatPick::WriteServer(server.clone())
        );
        // End of input writes nothing (review of #631).
        assert_eq!(ask_chat(&mut reader(""), &o).unwrap(), ChatPick::Skip);
    }

    /// Only optional, unanswered features with a switch are asked about.
    #[test]
    fn only_unanswered_features_are_asked() {
        let step = |id: &str, status: Status, optional: bool| Step {
            id: id.into(),
            title: id.into(),
            status,
            detail: String::new(),
            remedy: None,
            optional,
            undo: None,
        };
        let steps = vec![
            step("config-file", Status::Missing, false),
            step("local-server", Status::Missing, false),
            step("web", Status::Missing, true),
            step("mail", Status::Done, true),
            step("slack", Status::Declined, true),
            step("documents", Status::Missing, true),
            step("charter", Status::Missing, true),
        ];
        assert_eq!(
            feature_questions(&steps),
            vec![Feature::Web, Feature::Documents]
        );
        assert!(!chat_answering(&steps));
    }

    /// Each feature's answer is its own; anything but yes is no.
    #[test]
    fn each_feature_is_a_yes_or_no() {
        let qs = [
            Question {
                feature: Feature::Web,
                bytes: None,
                pieces: Vec::new(),
            },
            Question {
                feature: Feature::Documents,
                bytes: Some(1 << 30),
                pieces: Vec::new(),
            },
            Question {
                feature: Feature::Search,
                bytes: None,
                pieces: Vec::new(),
            },
        ];
        let cfg = mecha_core::config::Config::default();
        assert_eq!(
            ask_features(&mut reader("y\n\nyes\n"), &qs, &cfg).unwrap(),
            Answers {
                yes: vec![Feature::Web, Feature::Search],
                never: vec![],
                answered: 3,
            }
        );
        // A typo is asked again, never read as no (review of #631).
        assert_eq!(
            ask_features(&mut reader("yse\ny\nn\nn\n"), &qs, &cfg).unwrap(),
            Answers {
                yes: vec![Feature::Web],
                never: vec![],
                answered: 3,
            }
        );
        // `never` is kept apart from no (review of #631).
        assert_eq!(
            ask_features(&mut reader("never\nn\n"), &qs, &cfg).unwrap(),
            Answers {
                yes: vec![],
                never: vec![Feature::Web],
                answered: 2,
            }
        );
    }

    /// llama.cpp is in every plan that runs a server on it, and downloaded
    /// once: counted once, and not at all when the chat install brings it.
    #[test]
    fn the_engine_is_counted_once() {
        let q = |f, own: u64| Question {
            feature: f,
            bytes: Some(own + 700),
            pieces: vec![(ENGINE.into(), 700)],
        };
        let qs = [q(Feature::Documents, 100), q(Feature::Graph, 50)];
        let both = [Feature::Documents, Feature::Graph];
        assert_eq!(features_total(&qs, &both, false), 100 + 50 + 700);
        assert_eq!(features_total(&qs, &both, true), 100 + 50);
        assert_eq!(features_total(&qs, &[Feature::Graph], false), 50 + 700);
        assert_eq!(features_total(&qs, &[], false), 0);

        // A model file two plans share is fetched once, and counted once
        // (review of #631): the embeddings GGUF in `graph` and `documents`.
        let embed = ("file:org/embed.gguf".to_string(), 1000);
        let with = |f, own: u64| Question {
            feature: f,
            bytes: Some(own + 1000),
            pieces: vec![embed.clone()],
        };
        let qs = [with(Feature::Documents, 100), with(Feature::Graph, 50)];
        assert_eq!(features_total(&qs, &both, false), 100 + 50 + 1000);
    }

    /// A yes enables the feature with what it needs, parsed from the same
    /// command the step loop runs (review of #631). Since F15 no feature the
    /// step loop offers needs another, so this pins `enable_ids` and
    /// `also_enables` on a part, `dictate`, for the next one that does.
    #[test]
    fn a_yes_brings_what_the_feature_needs() {
        let cfg = mecha_core::config::Config::default();
        let ids = enable_ids(&feature::enable_command(&cfg, Feature::Dictate));
        assert_eq!(ids, ["web", "voice"]);
        assert_eq!(
            enable_ids(&feature::enable_command(&cfg, Feature::Search)),
            ["search"]
        );
        assert!(enable_ids("nothing to run").is_empty());
        // What the question names is what is not on yet.
        assert_eq!(also_enables(&cfg, Feature::Dictate), ["web", "voice"]);
        let mut on = cfg.clone();
        on.features.0.insert("web".into(), true);
        assert_eq!(also_enables(&on, Feature::Dictate), ["voice"]);
        // Incognito is the web app's, never a question of its own (the
        // owner, 2026-10-14): a yes to web is a yes to it.
        assert!(!Feature::Incognito.has_switch());
    }

    /// A yes that did not install stays open; a no, a never, or a yes that
    /// installed is settled (review of #631).
    #[test]
    fn only_what_was_answered_or_done_is_settled() {
        let asked = [Feature::Web, Feature::Documents, Feature::Search];
        let chosen = [Feature::Web, Feature::Documents];
        assert_eq!(
            settled_features(&asked, &chosen, &[Feature::Web]),
            ["web", "search"]
        );
        assert_eq!(settled_features(&asked, &chosen, &[]), ["search"]);
    }

    /// End of input part way down the features stops asking.
    #[test]
    fn end_of_input_stops_the_feature_questions() {
        let q = |f| Question {
            feature: f,
            bytes: None,
            pieces: Vec::new(),
        };
        let qs = [q(Feature::Web), q(Feature::Search), q(Feature::Documents)];
        let cfg = mecha_core::config::Config::default();
        assert_eq!(
            ask_features(&mut reader("y\n"), &qs, &cfg).unwrap(),
            Answers {
                yes: vec![Feature::Web],
                never: vec![],
                answered: 1,
            }
        );
    }

    /// The summary names what will happen and the one total.
    #[test]
    fn the_summary_names_each_install_and_the_total() {
        let s = summary(
            &ChatPick::Recommended,
            22 << 30,
            &[Feature::Web, Feature::Documents],
            23 << 30,
        );
        assert!(s.contains("recommended chat model"), "{s}");
        assert!(
            s.contains("The web app") && s.contains("PDF extraction"),
            "{s}"
        );
        assert!(s.contains("23.0 GiB to download"), "{s}");
        assert!(ask_start(&mut reader("\n")).unwrap());
        assert!(!ask_start(&mut reader("n\n")).unwrap());
        // End of input starts nothing (review of #631).
        assert!(!ask_start(&mut reader("")).unwrap());
    }
}
