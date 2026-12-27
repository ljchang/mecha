//! `mecha config` — see what settings are actually in effect, and edit
//! them without ever leaving a file that will not load.

use crate::GlobalOpts;
use anyhow::{Context, Result};
use mecha_core::config::Config;
use std::path::{Path, PathBuf};

#[derive(clap::Subcommand, Debug)]
pub enum Args {
    /// Print the merged configuration as TOML.
    Show,

    /// Print the files that are being read, and whether they exist.
    Path,

    /// Write a starter config file.
    Init {
        /// Write `./mecha.toml` instead of `~/.mecha/config.toml`.
        #[arg(long)]
        project: bool,

        /// Overwrite an existing file.
        #[arg(long)]
        force: bool,
    },

    /// Edit the config in `$EDITOR`. The edit is made on a copy and kept only
    /// if it loads; one that does not is shown with its error and reopened.
    Edit {
        /// Edit `./mecha.toml` instead of `~/.mecha/config.toml`.
        #[arg(long)]
        project: bool,
    },
}

pub async fn execute(_global: &GlobalOpts, args: Args) -> Result<()> {
    let cwd = std::env::current_dir()?;

    match args {
        Args::Show => {
            let cfg = Config::load(&cwd)?;
            print!("{}", toml::to_string_pretty(&cfg)?);
        }

        Args::Path => {
            let project = cwd.join(Config::PROJECT_FILE);
            for path in [Config::global_path(), Some(project)].into_iter().flatten() {
                let state = if path.exists() { "found" } else { "absent" };
                println!("{state}  {}", path.display());
            }
        }

        Args::Init { project, force } => {
            let path: PathBuf = if project {
                cwd.join(Config::PROJECT_FILE)
            } else {
                Config::global_path().context("cannot determine the home directory")?
            };

            anyhow::ensure!(
                force || !path.exists(),
                "{} already exists (pass --force to overwrite)",
                path.display()
            );

            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            // `[features]` in the global file only: a project layer is
            // stripped of it, so written there it would be a warning on every
            // load and a switch that does nothing.
            let text = if project {
                STARTER.to_string()
            } else {
                global_starter()
            };
            std::fs::write(&path, text).with_context(|| format!("writing {}", path.display()))?;
            println!("wrote {}", path.display());
        }

        Args::Edit { project } => {
            let path: PathBuf = if project {
                cwd.join(Config::PROJECT_FILE)
            } else {
                Config::global_path().context("cannot determine the home directory")?
            };
            let outcome = edit_with(&path, project, crate::editor::edit_file, |error| {
                eprintln!("\n{} will NOT load:\n  {error}", path.display());
                crate::commands::imagelib::confirm("Reopen the edit to fix it?")
            })?;
            match outcome {
                Edited::Unchanged { loads: None } => println!("unchanged"),
                Edited::Unchanged { loads: Some(e) } => {
                    eprintln!(
                        "unchanged, and {} still will NOT load: {e}\n\
                         every command and every service start fails until it does",
                        path.display()
                    );
                    crate::exit_with(1);
                }
                Edited::Saved { changed } => {
                    println!("saved {}", path.display());
                    if !changed.is_empty() {
                        println!("changed: {}", changed.join(", "));
                    }
                    // The one wording of the restart rule `features enable`
                    // prints too, rather than a third.
                    println!("{}", crate::commands::features::RESTART_NOTE);
                }
                Edited::Abandoned { draft } => {
                    eprintln!(
                        "not saved: {} is unchanged; your edit is kept at {}",
                        path.display(),
                        draft.display()
                    );
                    crate::exit_with(1);
                }
            }
        }
    }

    Ok(())
}

/// What `mecha config edit` came to, read off the files, never the
/// editor's exit code.
#[derive(Debug, PartialEq, Eq)]
enum Edited {
    /// The draft came back as the file was. `loads` is the file's own load
    /// error, if it has one: closing a broken file unchanged is no repair,
    /// and saying only "unchanged" would hide that every command still fails
    /// (`CharterEdit::SavedButInvalid`'s reason, louder here).
    Unchanged { loads: Option<String> },
    /// The draft loaded and replaced the file. `changed` names the top-level
    /// tables and keys that differ, so the owner sees what landed.
    Saved { changed: Vec<String> },
    /// The draft would not load and the owner chose not to reopen it. The
    /// live file is untouched; the draft is left where it was edited.
    Abandoned { draft: PathBuf },
}

/// Edit `path` through a draft beside it, keeping the edit only if the
/// layer loads the way it ships (`Config::load_layers`, which validates).
///
/// **The live file is never the one in the editor**: a config that does not
/// parse is an error for every command and every service start, and
/// `ConfigLayer` refuses an unknown key, so one typo in a table name would
/// otherwise stop everything until fixed by hand. Each layer is checked on
/// its own, so a broken project file never blocks a global edit; a project
/// file is checked with project trust, so what it may not set is warned
/// about as every load would.
///
/// **A write to the file while the editor is open is lost**: the draft was
/// copied before it, and the rename replaces the file whole. `features
/// enable`, `setup` and the other in-place writers edit with `toml_edit` to
/// keep what they did not touch; this cannot, for the length of an editor
/// session. `crontab -e` has the same window.
fn edit_with(
    path: &Path,
    project: bool,
    mut run_editor: impl FnMut(&Path) -> Result<()>,
    mut reopen: impl FnMut(&str) -> Result<bool>,
) -> Result<Edited> {
    let existing = match std::fs::read_to_string(path) {
        Ok(t) => Some(t),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
    };
    let had_file = existing.is_some();
    // Each layer alone, with the trust it really gets.
    let check = |p: &Path| {
        if project {
            Config::load_layers(None, Some(p))
        } else {
            Config::load_layers(Some(p), None)
        }
        .err()
        .map(|e| format!("{e:#}"))
    };
    let before = existing.unwrap_or_else(|| {
        if project {
            STARTER.to_string()
        } else {
            global_starter()
        }
    });
    let dir = path
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("config");
    // A new name each time, made new: an abandoned draft the last edit kept
    // is never written over, and a link planted at a name (a cloned
    // repository can commit one beside `mecha.toml`) is never followed.
    // Ends in `.toml`, so the editor still highlights it.
    let draft = dir.join(format!(
        ".{stem}.edit-{}.toml",
        &uuid::Uuid::new_v4().simple().to_string()[..8]
    ));
    write_private(&draft, &before)?;
    loop {
        let ran = run_editor(&draft);
        let after = std::fs::read_to_string(&draft)
            .with_context(|| format!("reading {}", draft.display()))?;
        if after == before {
            std::fs::remove_file(&draft).ok();
            // An editor that failed and changed nothing is said as such.
            ran?;
            let loads = if had_file { check(path) } else { None };
            return Ok(Edited::Unchanged { loads });
        }
        // A failed editor that still saved is judged by its file, as the
        // charter's edit is: `:cq` after a write is a write. Said, though,
        // as the charter's `EditorFailedButChanged` is.
        if let Err(e) = &ran {
            eprintln!("the editor exited with an error ({e:#}), but the draft changed");
        }
        match check(&draft) {
            None => {
                let changed = changed_keys(&before, &after);
                replace_keeping_mode(path, &draft)?;
                return Ok(Edited::Saved { changed });
            }
            Some(e) => {
                if !reopen(&e)? {
                    return Ok(Edited::Abandoned { draft });
                }
            }
        }
    }
}

/// The top-level tables and keys whose values differ between two files.
/// A side that does not parse as TOML names nothing rather than everything.
fn changed_keys(before: &str, after: &str) -> Vec<String> {
    let (Ok(a), Ok(b)) = (before.parse::<toml::Table>(), after.parse::<toml::Table>()) else {
        return Vec::new();
    };
    let keys: std::collections::BTreeSet<&String> = a.keys().chain(b.keys()).collect();
    keys.into_iter()
        .filter(|k| a.get(*k) != b.get(*k))
        .map(|k| match a.get(k).or_else(|| b.get(k)) {
            Some(toml::Value::Table(_)) => format!("[{k}]"),
            Some(toml::Value::Array(v)) if !v.is_empty() && v.iter().all(toml::Value::is_table) => {
                format!("[[{k}]]")
            }
            _ => k.clone(),
        })
        .collect()
}

/// A new owner-only file (the global config can hold provider keys): made
/// new, so its mode holds, and never through a link (`imagelib`'s
/// `write_atomic_mode` rule). Anything already at the path is a refusal.
fn write_private(path: &Path, text: &str) -> Result<()> {
    use std::io::Write;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    // A refused open made nothing, and what is at the path is not ours.
    let mut file = options
        .open(path)
        .with_context(|| format!("writing {}", path.display()))?;
    if let Err(e) = file.write_all(text.as_bytes()) {
        // Made here, so taken back: a half-written draft under a random
        // name is one nobody would ever be shown.
        drop(file);
        std::fs::remove_file(path).ok();
        return Err(e).with_context(|| format!("writing {}", path.display()));
    }
    Ok(())
}

/// Rename the draft over the file, with the file's own permissions if it
/// had any (the draft is owner-only), so an edit never widens or narrows
/// who can read it. A config that is a link (a dotfiles repository) becomes
/// a plain file here, as it does under `features enable`'s writer.
fn replace_keeping_mode(path: &Path, draft: &Path) -> Result<()> {
    if let Ok(meta) = std::fs::metadata(path) {
        std::fs::set_permissions(draft, meta.permissions())
            .with_context(|| format!("setting permissions on {}", draft.display()))?;
    }
    // A failure names the draft: it holds the owner's edit, under a name
    // they were never shown.
    std::fs::rename(draft, path).with_context(|| {
        format!(
            "replacing {} — your edit is kept at {}",
            path.display(),
            draft.display()
        )
    })
}

/// What a new global config holds — `config init`'s file and what `mecha
/// setup` seeds alike: the starter, and every feature listed but not
/// answered.
pub fn global_starter() -> String {
    format!("{STARTER}{FEATURES_STARTER}")
}

/// Every optional feature, listed and off — the list a new user reads to
/// learn what exists (FEATURES-DESIGN.md §5, ruling F1) — **commented out**,
/// so none is answered. An explicit `false` is the owner's answer
/// (`Declined`): written here, `mecha setup` would read every feature as
/// declined and ask about none (review of #631). `mecha features enable
/// <id>` writes a switch in place; `mecha features` says what each needs
/// besides it.
pub const FEATURES_STARTER: &str = r#"
# Optional features, none answered yet: each is off until it is true here.
# `mecha setup` asks about each; `mecha features enable <id>` switches one on;
# a line set to false is a no that `mecha setup` keeps. `mecha features`
# shows what each still needs.
# Global file only: a project's mecha.toml cannot switch a feature on.
[features]
# web = false        # the web app (`mecha serve`)
# slack = false      # Slack remote control
# mail = false       # mail and calendar
# mail_rules = false # owner-approved automatic mail rules (requires mail)
# docs = false       # Google Docs, Sheets and Slides
# invoices = false   # a month's vendor invoices, fetched by the vault (invoice_fetch)
# graph = false      # the knowledge graph and the task board
# search = false     # web search and open
# documents = false  # PDF extraction (OCR and layout are [documents] settings)
# image = false      # image generation and the character library
# video = false      # video clips with sound (a [video] table names the server)
# personas = false   # characters you write and talk to
# voice = false      # dictation and voice calls
# frontdoor = false  # inbound requests, polls and publishing
# messages = false   # messages between sessions on this machine
# system = false     # the assistant reads this machine's state (system_read)
# browser = false    # the assistant browses the web, signed in nowhere (browse)
# code = false       # programs over tool results (code)
# memory = false     # the assistant's own encrypted memory of its runs
# work_notes = false # write notes locally with memory and share matches with web chats when recall is on
# corrections = false  # drafts you changed or rejected, steers and next messages read as corrections, recalled on a like ask
# recall = false     # what your earlier chats and runs said, found when it bears on a chat
# followups = false  # a conversation offers to check back later, or proposes a scheduled job; each waits in Review for you
# github = false     # the GitHub board's collector: CI, new issues, use (`mecha github collect`)
# image_learning = false # your verdicts on pictures, kept to make later ones better (requires image)
"#;

/// A commented starting point rather than a dump of defaults — the point of the
/// file is to show what's adjustable.
pub const STARTER: &str = r#"# mecha configuration.
#
# Layered: ~/.mecha/config.toml, then ./mecha.toml, then MECHA_* environment
# variables, then CLI flags. Each layer overrides only the fields it names.

default_provider = "local"

# The chat model, served on this machine by llama-server — the default, so a
# prompt is answered here unless you choose a provider that sends it elsewhere.
# `mecha setup chat` installs llama.cpp, a model recommended for this
# machine's memory and the router on :8080 (a systemd user service on Linux,
# a launchd agent on a Mac), then fills in the three commented settings
# below; for a server you run yourself (llama-server, vLLM, Ollama),
# `mecha setup --write` does the same.
#
# Do not type those three by hand — each is read off the server's own /props,
# and each degrades quietly rather than failing when it is wrong.
[providers.local]
kind = "local"
base_url = "http://127.0.0.1:8080"
# model = "qwen3-14b"          # what /props reports as model_alias
# context_window = 32768       # the PER-SLOT window, not `-c`: llama-server
#                              # divides -c across slots and recent builds
#                              # default to more than one. Four things derive
#                              # from this and all four degrade in silence.
# vision = true                # only if a projector is loaded. A multimodal
#                              # model served without --mmproj reports
#                              # vision:false and simply says it cannot see.

# A hosted model, if you want one beside it: export the key, then pass
# `-p anthropic` for a run, or point default_provider here. Whatever a run
# sends — your files, mail, notes — goes to Anthropic.
[providers.anthropic]
kind = "anthropic"
model = "claude-opus-5"
api_key_env = "ANTHROPIC_API_KEY"
# Needed for cost budgets and reporting; omit for a local model.
# input_price_per_mtok = 5.0
# output_price_per_mtok = 25.0

[agent]
# system_prompt_file = "prompts/agent.md"
max_turns = 40
max_tokens = 64000
# Ceilings on size, not just round trips. Unset by default.
# max_output_tokens = 20000
# max_cost_usd = 0.50
effort = "high"     # low | medium | high | xhigh | max
thinking = true
cache_prompt = true

[tools]
# Empty `enabled` means every built-in: fs_read, fs_write, fs_edit, fs_list,
# shell, http_fetch.
enabled = []
disabled = []
permission_mode = "ask"   # ask | allow | read-only
shell_timeout_secs = 120

[security]
# The lethal trifecta: private data + untrusted content + a way to send.
# Once a conversation holds the first two, outbound tools are refused —
# text hidden in third-party content could be directing the exfiltration.
#   block     refuse the send (default)
#   ask       escalate to a human
#   allow     permit it (only when the "untrusted" source is actually trusted)
#
# "A way to send" means a destination the MODEL can name: http_fetch's url,
# mail_send's to, a Slack channel, an unconfined shell. web_search is not one
# — its input schema has no destination field, so the query reaches the
# [[search]] backends below and nobody else, and an injection that fills it
# has no way to read it back. Searching therefore keeps working in a
# conversation that holds mail, calendar or graph data. See docs/TRIFECTA.md.
trifecta = "block"

# Refuse HTTP to loopback, private, link-local, and CGNAT addresses. Without
# this, http_fetch reaches your LAN and cloud metadata endpoints.
block_private_ips = true

# allowed_domains = ["docs.rs", "arxiv.org"]   # if set, nothing else is fetched
# blocked_domains = []

# Wrap third-party content so the model treats it as data, not instructions.
mark_untrusted_output = true

# Block EVERY outbound call once private data is in context, injection or not.
# A different control from `trifecta`: that one stops an injection driving
# exfiltration, this one stops private data leaving at all — web_search
# included, which `trifecta` deliberately leaves alone. Turn it on when no
# private data may reach a third party even at your own request. Off by
# default: it breaks "read my notes, then look something up".
# block_sends_after_private = false

# PDFs: the `document_read` tool and `mecha document extract`. Each page's
# own text layer (exact — what a quote is checked against) and, for scans or
# when asked, a local OCR model's Markdown transcript. poppler runs confined
# (bwrap by default on Linux, seatbelt on a Mac; a confinement that cannot
# run fails the extraction, it never falls back). The OCR server must be on this machine — page images of
# your documents go to it. Global file only. See
# docs/DOCUMENT-EXTRACTION-DESIGN.md; scripts/llama/install.sh installs the
# on-demand OCR server this points at.
# [documents]
# ocr = true
# ocr_url = "http://127.0.0.1:8085"    # llama-ocr.socket; starts on first use
# ocr_model = "paddleocr-vl-1.6"
# confine = "bwrap"                     # Linux: bwrap | landlock | none
#                                       # a Mac: seatbelt | none
# max_file_mb = 100
# max_pages = 2000
# max_ocr_pages = 30                    # per call; the rest are named, not lost
# cache_days = 30                       # ~/.mecha/documents, by content hash
# layout = true                         # read OCR pages region by region (tables);
#                                       # `mecha features enable documents` installs it
# layout_python / layout_model default to mecha's own install in
# ~/.mecha/sidecars/layout/ once it finished, else the hand install below.
# layout_python = "~/.mecha/layout/venv/bin/python"
# layout_model = "~/.mecha/layout/PP-DocLayoutV3.onnx"

# Search backends, in preference order; the chain falls through on failure.
# A conversation holding private data and third-party content is served only
# by backends whose destination your config fixes and whose query is search
# terms and nothing else — searxng and tavily at any depth, exa at quick
# depth (its deep mode is agentic research that fetches pages the query can
# steer it towards). Configure at least one, or web_search is refused there.
# [[search]]
# kind = "searxng"                    # self-hosted: no key, no quota
# base_url = "http://127.0.0.1:8888"
# [[search]]
# kind = "exa"                        # ~1,400 searches/mo free
# api_key_env = "EXA_API_KEY"
# [[search]]
# kind = "tavily"                     # 1,000 credits/mo free
# api_key_env = "TAVILY_API_KEY"

# Subagents. Each becomes one tool on the parent. `tools` is an allowlist, not
# an inheritance — this is where capability isolation is expressed.
# [[subagent]]
# name = "read_web"
# description = "Fetch a URL and return a factual summary. Use this rather than
#                fetching directly when private data is already in context."
# tools = ["http_fetch"]
# max_turns = 6
# model = "gemma-4-4b"     # optional: a cheap model for a narrow job
# provider = "local-small" # optional: a different server entirely

# MCP servers. Their tools appear as `<name>__<tool>`.
# [[mcp]]
# name = "graph"
# command = "mecha-graph-mcp"   # or an absolute path: a service unit without
#                               # ~/.cargo/bin on its PATH will not find the
#                               # bare name; front-ends then skip the server
#                               # with one stderr line (the tools just vanish),
#                               # distill/corroborate/gossip/vet exit non-zero.
#                               # Not confined: `sandbox = true` replaces PATH
#                               # with the system dirs and binds nothing under ~
#                               # unless listed, and this server's store lives
#                               # there, read-write.
# args = []
# # Its kg_* tools carry their own namespace; skip the graph__ prefix.
# prefix_tools = false
"#;

#[cfg(test)]
mod tests {
    use super::*;
    use mecha_core::feature::Feature;

    fn scratch(name: &str) -> PathBuf {
        let d =
            std::env::temp_dir().join(format!("mecha-config-edit-{name}-{}", std::process::id()));
        std::fs::remove_dir_all(&d).ok();
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// An editor that writes each of `texts` in turn, one per opening.
    fn typing(texts: Vec<&'static str>) -> impl FnMut(&Path) -> Result<()> {
        let mut texts = texts.into_iter();
        move |p: &Path| {
            std::fs::write(p, texts.next().expect("opened once too often")).unwrap();
            Ok(())
        }
    }

    const GOOD: &str = "[agent]\nmax_turns = 7\n";

    #[test]
    fn an_edit_that_loads_replaces_the_file_and_names_what_changed() {
        let d = scratch("saved");
        let path = d.join("config.toml");
        std::fs::write(&path, "[agent]\nmax_turns = 5\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o640)).unwrap();
        }
        let out = edit_with(&path, false, typing(vec![GOOD]), |_| panic!("it loads")).unwrap();
        assert_eq!(
            out,
            Edited::Saved {
                changed: vec!["[agent]".into()]
            }
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), GOOD);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o640, "the file keeps its own permissions");
        }
        assert_eq!(
            std::fs::read_dir(&d).unwrap().count(),
            1,
            "no draft left behind"
        );
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn an_edit_that_would_not_load_never_reaches_the_file() {
        let d = scratch("refused");
        let path = d.join("config.toml");
        std::fs::write(&path, GOOD).unwrap();
        // A typo in a table name: `ConfigLayer` refuses an unknown key, which
        // would stop every command until fixed by hand.
        let mut errors = Vec::new();
        let out = edit_with(
            &path,
            false,
            typing(vec!["[agnet]\nmax_turns = 9\n"]),
            |e| {
                errors.push(e.to_string());
                Ok(false)
            },
        )
        .unwrap();
        let Edited::Abandoned { draft } = out else {
            panic!("{out:?}")
        };
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            GOOD,
            "live file untouched"
        );
        assert!(
            std::fs::read_to_string(&draft).unwrap().contains("agnet"),
            "edit kept"
        );
        assert_eq!(errors.len(), 1);
        assert!(errors[0].contains("agnet"), "{errors:?}");
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn a_refused_edit_reopens_on_the_draft_and_the_fix_lands() {
        let d = scratch("reopened");
        let path = d.join("config.toml");
        std::fs::write(&path, "[agent]\nmax_turns = 5\n").unwrap();
        let mut seen = Vec::new();
        let mut opened = 0;
        let editor = |p: &Path| {
            opened += 1;
            // The second opening starts from the first's broken text.
            seen.push(std::fs::read_to_string(p).unwrap());
            let text = if opened == 1 { "[agent\n" } else { GOOD };
            std::fs::write(p, text).unwrap();
            Ok(())
        };
        let out = edit_with(&path, false, editor, |_| Ok(true)).unwrap();
        assert_eq!(
            out,
            Edited::Saved {
                changed: vec!["[agent]".into()]
            }
        );
        assert_eq!(seen[1], "[agent\n", "reopened on the owner's own edit");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), GOOD);
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn closing_without_a_change_writes_nothing_and_creates_nothing() {
        let d = scratch("unchanged");
        let path = d.join("config.toml");
        let out = edit_with(
            &path,
            false,
            |_: &Path| Ok(()),
            |_| panic!("nothing to load"),
        )
        .unwrap();
        assert_eq!(out, Edited::Unchanged { loads: None });
        assert!(!path.exists(), "an untouched starter is not written");
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 0);
        // A failed editor that changed nothing is said as a failure.
        let failed = edit_with(
            &path,
            false,
            |_: &Path| anyhow::bail!("vi exited 1"),
            |_| Ok(false),
        );
        assert!(failed.is_err());
        std::fs::remove_dir_all(&d).ok();
    }

    /// A project file is checked with project trust: a table only the
    /// global file may set is stripped with a warning, never refused, and a
    /// new one starts from the project starter, which has no `[features]`.
    /// The table here tells the two trusts apart: a `[video]` server off
    /// this machine is refused by the global file's validation and stripped
    /// from a project's, so a project edit checked as global would refuse it.
    #[test]
    fn a_project_edit_is_checked_as_a_project_file() {
        let d = scratch("project");
        let path = d.join("mecha.toml");
        let mut first = String::new();
        let off_machine = "[video]\nurl = \"http://192.0.2.1:8188\"\n";
        let out = edit_with(
            &path,
            true,
            |p: &Path| {
                first = std::fs::read_to_string(p).unwrap();
                std::fs::write(p, off_machine).unwrap();
                Ok(())
            },
            |e| panic!("a project layer strips [video] rather than refusing it: {e}"),
        )
        .unwrap();
        assert_eq!(first, STARTER);
        let Edited::Saved { changed } = out else {
            panic!("{out:?}")
        };
        assert!(changed.contains(&"[video]".to_string()), "{changed:?}");
        // The same text in the global file is refused.
        let global = d.join("config.toml");
        let refused = edit_with(&global, false, typing(vec![off_machine]), |_| Ok(false)).unwrap();
        assert!(matches!(refused, Edited::Abandoned { .. }), "{refused:?}");
        std::fs::remove_dir_all(&d).ok();
    }

    /// A draft is made new: a link at its path is never followed, and
    /// nothing already there is written over.
    #[cfg(unix)]
    #[test]
    fn a_draft_never_follows_a_link_or_overwrites() {
        let d = scratch("nofollow");
        let target = d.join("target");
        std::fs::write(&target, "precious").unwrap();
        let link = d.join(".mecha.edit-planted.toml");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert!(write_private(&link, "x").is_err());
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "precious");
        assert!(write_private(&target, "x").is_err());
        assert_eq!(
            std::fs::read_to_string(&target).unwrap(),
            "precious",
            "a refusal leaves what was there"
        );
        assert!(link.symlink_metadata().is_ok(), "and the link too");
        std::fs::remove_dir_all(&d).ok();
    }

    /// An abandoned draft is advertised as kept, so the next edit must not
    /// take it: each edit has a draft of its own.
    #[test]
    fn an_abandoned_draft_survives_the_next_edit() {
        let d = scratch("survives");
        let path = d.join("config.toml");
        std::fs::write(&path, GOOD).unwrap();
        let bad = "[agnet]\n";
        let first = edit_with(&path, false, typing(vec![bad]), |_| Ok(false)).unwrap();
        let Edited::Abandoned { draft } = first else {
            panic!("{first:?}")
        };
        let second = edit_with(
            &path,
            false,
            typing(vec!["[agent]\nmax_turns = 3\n"]),
            |_| Ok(false),
        )
        .unwrap();
        assert!(matches!(second, Edited::Saved { .. }), "{second:?}");
        assert_eq!(
            std::fs::read_to_string(&draft).unwrap(),
            bad,
            "kept as promised"
        );
        std::fs::remove_dir_all(&d).ok();
    }

    /// The repair run: a file that does not load, opened and closed
    /// unchanged, is reported as still broken, never as fine.
    #[test]
    fn closing_a_broken_file_unchanged_says_it_still_will_not_load() {
        let d = scratch("still-broken");
        let path = d.join("config.toml");
        std::fs::write(&path, "[agnet]\n").unwrap();
        let out = edit_with(&path, false, |_: &Path| Ok(()), |e| panic!("{e}")).unwrap();
        let Edited::Unchanged { loads: Some(e) } = out else {
            panic!("{out:?}")
        };
        assert!(e.contains("agnet"), "{e}");
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn a_new_file_starts_from_the_starter() {
        let d = scratch("new");
        let path = d.join("config.toml");
        let mut first = String::new();
        let out = edit_with(
            &path,
            false,
            |p: &Path| {
                first = std::fs::read_to_string(p).unwrap();
                std::fs::write(p, format!("{first}# mine\n")).unwrap();
                Ok(())
            },
            |e| panic!("{e}"),
        )
        .unwrap();
        assert_eq!(first, global_starter());
        // A new file takes the draft's mode: the global config can hold keys.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        // A comment changes no table, and says so with an empty list.
        assert_eq!(out, Edited::Saved { changed: vec![] });
        assert!(std::fs::read_to_string(&path)
            .unwrap()
            .ends_with("# mine\n"));
        std::fs::remove_dir_all(&d).ok();
    }

    /// The starter lists every feature with a switch and answers none: each
    /// is a commented line, so `mecha setup` asks about it rather than
    /// reading it as declined (review of #631) — and a new feature does not
    /// ship missing from the list a new user reads. `features enable` then
    /// writes its switch into that table.
    #[test]
    fn the_global_starter_lists_every_switch_and_answers_none() {
        let text = global_starter();
        let cfg: Config = toml::from_str(&text).expect("the starter loads");
        assert!(cfg.features.0.is_empty(), "{text}");
        assert!(!cfg.messages.on());
        // Commented, every one: an uncommented line is an explicit `false`,
        // the owner's no, and is named here rather than left to read as
        // missing (review of #631).
        for l in FEATURES_STARTER.lines() {
            assert!(
                !l.split_once(" = ").is_some_and(|(id, _)| {
                    !id.starts_with('#') && id.chars().all(|c| c.is_ascii_lowercase())
                }),
                "`{l}` answers the switch — comment it: `# {l}`"
            );
        }
        let listed: Vec<&str> = FEATURES_STARTER
            .lines()
            .filter_map(|l| l.strip_prefix("# ")?.split_once(" = false"))
            .map(|(id, _)| id)
            .collect();
        let mut switches: Vec<&str> = Feature::ALL
            .iter()
            .filter(|f| f.has_switch())
            .map(|f| f.id())
            .collect();
        let mut listed_sorted = listed.clone();
        listed_sorted.sort();
        switches.sort();
        assert_eq!(listed_sorted, switches);

        let dir = std::env::temp_dir().join(format!("mecha-seed-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(&path, &text).unwrap();
        mecha_core::feature::write_switches(&path, &[(Feature::Web, true)]).unwrap();
        let after = std::fs::read_to_string(&path).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        let cfg: Config = toml::from_str(&after).unwrap();
        assert_eq!(cfg.features.get("web"), Some(true), "{after}");
        assert_eq!(cfg.features.0.len(), 1, "{after}");
    }

    /// A table `features enable` adds lands after the starter's commented
    /// `[features]` switches, so uncommenting one still switches a feature
    /// on (found on the owner's Mac: `[voice]` and `[image]` were written
    /// above them, and `# web = false` would have landed in `[image]`).
    #[test]
    fn a_new_table_goes_after_the_starters_commented_switches() {
        let mut doc: toml_edit::DocumentMut = global_starter().parse().unwrap();
        let mut voice = toml_edit::Table::new();
        voice.insert("voices_dir", toml_edit::value("/v"));
        mecha_core::config::append_table(&mut doc, "voice", voice);
        let mut image = toml_edit::Table::new();
        image.insert("server_temp_dir", toml_edit::value("/t"));
        mecha_core::config::append_table(&mut doc, "image", image);
        let text = doc.to_string();
        let switch = text.find("# web = false").expect("the commented switch");
        assert!(switch < text.find("[voice]").unwrap(), "{text}");
        assert!(
            text.find("[voice]").unwrap() < text.find("[image]").unwrap(),
            "{text}"
        );
        // Uncommenting the switch lands it in [features], as the header says.
        let on: toml_edit::DocumentMut = text
            .replacen("# web = false", "web = true", 1)
            .parse()
            .unwrap();
        assert_eq!(on["features"]["web"].as_bool(), Some(true), "{text}");
        assert!(on["image"].get("web").is_none());
    }

    /// The same for the first `[[mcp]]` server `features enable graph`
    /// writes: uncommenting a switch must not land it in
    /// `[mcp.capabilities]`, which refuses unknown keys (review of #681).
    #[test]
    fn a_first_mcp_server_goes_after_the_starters_commented_switches() {
        let mut doc: toml_edit::DocumentMut = global_starter().parse().unwrap();
        let mut entry = toml_edit::Table::new();
        entry.insert("name", toml_edit::value("graph"));
        let mut caps = toml_edit::Table::new();
        caps.insert("untrusted_input", toml_edit::value(true));
        entry.insert("capabilities", toml_edit::Item::Table(caps));
        let mut servers = toml_edit::ArrayOfTables::new();
        servers.push(entry);
        mecha_core::config::append_tables(&mut doc, "mcp", servers);
        let text = doc.to_string();
        // The written header, on its own line — the starter has a commented
        // `# [[mcp]]` example of its own.
        let header = text
            .find("\n[[mcp]]\n")
            .expect("the written [[mcp]] header");
        assert!(text.find("# web = false").unwrap() < header, "{text}");
        let on: toml_edit::DocumentMut = text
            .replacen("# web = false", "web = true", 1)
            .parse()
            .unwrap();
        assert_eq!(on["features"]["web"].as_bool(), Some(true), "{text}");
    }
}
