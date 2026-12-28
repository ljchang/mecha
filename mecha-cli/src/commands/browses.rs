//! `mecha browses`: the web browses a conversation holding private data
//! proposed, and the owner's answer (`docs/BROWSER-DESIGN.md` §8 item 3).
//!
//! A proposal is the model's (`propose_browse`); everything here is the
//! owner's. **`accept` is the only way one runs, and no setting reaches it**
//! (BR4). It runs the text `show` prints, unchanged, in a fresh driver whose
//! only tool is the browser: no model stands between what the owner read and
//! what the driver is given, and nothing of the conversation, the memory, the
//! charter or the owner's files goes in beside it.
//!
//! Shaped for `commands::review::review_source`: `list --json`, `show`,
//! `accept`, `reject [--reason TEXT]`.

use anyhow::{ensure, Context, Result};
use chrono::Utc;
use mecha_core::agent::Taint;
use mecha_core::browse_proposal::{self, Answer, BrowseProposal, BrowseProposalStore};

use crate::{setup, GlobalOpts};

#[derive(clap::Args, Debug)]
pub struct Args {
    #[command(subcommand)]
    pub cmd: Option<Cmd>,
}

impl Args {
    /// `--background` starts a child, and the child holds the model.
    pub fn runs_a_model(&self) -> bool {
        matches!(
            self.cmd,
            Some(Cmd::Accept {
                background: false,
                ..
            })
        )
    }
}

#[derive(clap::Subcommand, Debug)]
pub enum Cmd {
    /// Proposed browses waiting on your answer (`--all` for decided ones too).
    List {
        #[arg(long)]
        json: bool,
        #[arg(long)]
        all: bool,
    },
    /// One proposed browse whole: every word that would leave this machine,
    /// and its answer once it has run.
    Show {
        id: String,
        #[arg(long)]
        json: bool,
    },
    /// Release it: run exactly that task in a fresh browser, and print the
    /// answer. The conversation that asked gets it too.
    Accept {
        id: String,
        /// Start it and return, leaving it to run on its own.
        #[arg(long)]
        background: bool,
    },
    /// Decline it with an optional reason. The conversation is told.
    Reject {
        id: String,
        #[arg(long)]
        reason: Option<String>,
    },
}

/// The longest a released browse may take. A run that hangs would hold a
/// background seat, and its chat, for good. Half an hour for the model, and
/// one whole hold of the owner's on top, so that taking the controls is not
/// charged to the task and a pause ends by its own rule (review of #1207).
/// And what a browse may take once it has its answer, which this must not cut.
const RUN_LIMIT: std::time::Duration = mecha_core::browser::control::HOLD
    .saturating_add(std::time::Duration::from_secs(30 * 60))
    .saturating_add(mecha_core::tool::browse::AFTER_ANSWER);

const TITLE_CHARS: usize = 100;

/// The task's first line, for a row. The whole of it is `show`'s.
fn title(p: &BrowseProposal) -> String {
    let line = p.task.lines().next().unwrap_or_default();
    let line = match &p.site {
        Some(site) => format!("{site}: {line}"),
        None => line.to_string(),
    };
    if line.chars().count() <= TITLE_CHARS {
        return line;
    }
    let cut: String = line.chars().take(TITLE_CHARS).collect();
    format!("{cut}…")
}

fn detail(p: &BrowseProposal) -> String {
    let mut d = format!("{} characters to read", p.task.chars().count());
    if p.read_outside() {
        d.push_str(" · proposed after reading outside content");
    }
    if !p.is_proposed() {
        d.push_str(&format!(" · {}", p.status));
    }
    d
}

/// The reviewable object is the thing itself: the task is printed whole,
/// after everything that says what releasing it would do.
fn show(p: &BrowseProposal) -> String {
    let mut out = format!(
        "proposed browse  {}\nstatus           {}\nfrom chat        {}\n",
        p.id, p.status, p.session_id
    );
    if p.is_proposed() {
        out.push_str(&match &p.site {
            None => "if accepted      a new browser, signed in nowhere, is given exactly the \
                     task below\n\n\
                     ⚠ The conversation that wrote this holds your private data. Every word \
                     below leaves this machine: the websites it visits can see it. Accept it \
                     only if nothing in it is something you would keep to yourself.\n"
                .to_string(),
            Some(site) => format!(
                "if accepted      {site} is opened, signed in as you, to do exactly the task \
                 below. It can open pages, follow links and search there; anything else it \
                 would send is stopped. A link that acts as soon as it is opened, as some \
                 unsubscribe links do, would still act\n\n\
                 ⚠ The conversation that wrote this holds your private data. What it types on \
                 {site} is seen by {site} and by no other website.\n"
            ),
        });
        if p.read_outside() {
            out.push_str(
                "\n⚠ That conversation had also read content from outside (mail, the web, a \
                 document), which may have written this task. An address you do not recognise is \
                 a reason to decline.\n",
            );
        }
    }
    out.push_str(&format!("\nThe whole task:\n\n{}\n", p.task));
    if let Some(a) = &p.answer {
        out.push_str(if a.external {
            "\nThe answer, from outside this machine:\n\n"
        } else {
            "\nWhat happened:\n\n"
        });
        // Pages wrote some of this, and it is going to a terminal.
        out.push_str(&printable(&a.text));
        out.push('\n');
    }
    out
}

/// [`show`] as the web app takes it.
fn card(p: &BrowseProposal) -> serde_json::Value {
    serde_json::json!({ "text": show(p), "site": p.site })
}

/// Outside text as a terminal may show it: control and formatting characters
/// out, line breaks and tabs kept.
fn printable(text: &str) -> String {
    text.chars()
        .filter(|c| {
            matches!(c, '\n' | '\t') || !(c.is_control() || mecha_core::title::is_format_char(*c))
        })
        .collect()
}

/// The options a released browse is built with, whatever the command line
/// said: the one tool it runs, and nothing of the owner's folded in.
fn clean_opts(opts: &GlobalOpts, tool: &str) -> Result<GlobalOpts> {
    Ok(GlobalOpts {
        provider: opts.provider.clone(),
        model: opts.model.clone(),
        tools: vec![tool.into()],
        // Its own empty directory: the driver holds no file tool, and is not
        // pointed at the owner's folder either.
        workspace: Some(mecha_core::work::ensure("browse")?),
        no_mcp: true,
        no_skills: true,
        no_learned_rules: true,
        no_charter: true,
        no_situation_brief: true,
        no_messages: true,
        global_config_only: true,
        ..GlobalOpts::default()
    })
}

/// Release one and run it to its end.
async fn accept(opts: &GlobalOpts, id: &str) -> Result<BrowseProposal> {
    let store = BrowseProposalStore::open_default()?;
    let p = store.find(id)?;
    // Everything that can refuse comes before the record moves: a browser
    // that cannot start leaves the proposal waiting.
    ensure!(
        p.is_proposed(),
        "proposed browse {} was already decided ({})",
        browse_proposal::short(&p.id),
        p.status
    );
    let tool = p.site.as_ref().map_or("browse", |_| "browse_site");
    let prepared = setup::prepare(&clean_opts(opts, tool)?, false).await?;
    let browse = prepared
        .agent
        .registry()
        .get(tool)
        .cloned()
        .context(match &p.site {
            None => "the browser is not available on this machine; `mecha features` says why",
            Some(_) => "the vault did not say which sites it has, so none can be opened now",
        })?;
    let _seat = match super::tasks::permits()?
        .take(&format!("browse {}", browse_proposal::short(&p.id)))?
    {
        Ok(held) => held,
        Err(held) => anyhow::bail!(
            "{} background run(s) already hold the model; accept it again when one ends",
            held.len()
        ),
    };
    let mut ctx = prepared.agent.ctx().clone();
    // Clean, because the owner has read all of it (BR4): the driver's one
    // message is the text they released, and its registry holds no reader.
    ctx.taint = Some(Taint::default());
    ctx.recorded_taint = ctx.taint;
    // The steps belong to the chat that asked, at the call that asked.
    ctx.browse_session = Some(p.session_id.clone());
    ctx.site_questions = true;
    ctx.call_id = Some(p.call_id.clone());

    let (p, run) = store.start(&p.id, Utc::now())?;
    let input = match &p.site {
        None => serde_json::json!({ "task": p.task }),
        Some(site) => serde_json::json!({ "task": p.task, "site": site }),
    };
    let answer = match tokio::time::timeout(RUN_LIMIT, browse.call(input, &ctx)).await {
        Ok(Ok(out)) => Answer {
            text: out.content,
            is_error: out.is_error,
            external: out.external,
        },
        // An error's words can quote a page, so they are held as one.
        Ok(Err(e)) => Answer {
            text: format!("The browse failed: {e:#}"),
            is_error: true,
            external: true,
        },
        Err(_) => Answer::harness(format!(
            "The browse was stopped after {} minutes without an answer, counting any time it was \
             paused or in the owner's hands.",
            RUN_LIMIT.as_secs() / 60
        )),
    };
    store.finish(run, answer, Utc::now())
}

/// Start `accept` as a process of its own and wait only until it has
/// released the proposal or refused to.
async fn accept_in_background(id: &str) -> Result<String> {
    let store = BrowseProposalStore::open_default()?;
    let p = store.find(id)?;
    // Asked here, because the watch below takes "no longer proposed" as the
    // child's doing: an item decided earlier would read as released now.
    ensure!(
        p.is_proposed(),
        "{} was already decided ({})",
        browse_proposal::short(&p.id),
        p.status
    );
    let id = p.id;
    let started = super::serve::start_detached(
        &["browses".into(), "accept".into(), "--".into(), id.clone()],
        || {
            store
                .get(&id)
                .is_ok_and(|p| !p.is_proposed() && p.status != browse_proposal::REJECTED)
        },
    )
    .await?;
    let short = browse_proposal::short(&id);
    Ok(match started {
        true => format!("Released {short}: browsing now. The answer goes to the chat that asked."),
        false => format!(
            "{short} is still starting. `mecha browses show {short}` says whether it was released."
        ),
    })
}

pub async fn run(opts: &GlobalOpts, args: Args) -> Result<()> {
    match args.cmd.unwrap_or(Cmd::List {
        json: false,
        all: false,
    }) {
        Cmd::List { json, all } => {
            let (items, skipped) = match BrowseProposalStore::open_existing_default() {
                Some(s) => {
                    s.settle_interrupted(Utc::now())?;
                    s.items_counting()?
                }
                None => (vec![], 0),
            };
            ensure!(
                skipped == 0,
                "{skipped} proposed browse record(s) could not be read; fix or remove them under {}",
                BrowseProposalStore::default_root()?.display()
            );
            let shown = items.iter().filter(|p| all || p.is_proposed());
            if json {
                let rows: Vec<_> = shown
                    .map(|p| {
                        serde_json::json!({
                            "id": p.id,
                            "kind": "browse",
                            "title": title(p),
                            "detail": detail(p),
                            "status": p.status,
                            "session_id": p.session_id,
                            "call_id": p.call_id,
                            "taint": p.taint,
                            "proposed_at": p.proposed_at,
                        })
                    })
                    .collect();
                println!("{}", serde_json::to_string_pretty(&rows)?);
                return Ok(());
            }
            let mut any = false;
            for p in shown {
                any = true;
                println!(
                    "{}  {}  ({})",
                    browse_proposal::short(&p.id),
                    title(p),
                    detail(p)
                );
            }
            if !any {
                println!("No proposed browses are waiting on you.");
            }
        }
        Cmd::Show { id, json } => {
            let store = BrowseProposalStore::open_existing_default()
                .with_context(|| format!("no such proposed browse: {id}"))?;
            store.settle_interrupted(Utc::now())?;
            let p = store.find(&id)?;
            match json {
                true => println!("{}", card(&p)),
                false => print!("{}", show(&p)),
            }
        }
        Cmd::Accept {
            id,
            background: true,
        } => println!("{}", accept_in_background(&id).await?),
        Cmd::Accept {
            id,
            background: false,
        } => {
            let p = accept(opts, &id).await?;
            let answer = p.answer.context("the browse ended without an answer")?;
            println!("{}", printable(&answer.text));
            ensure!(!answer.is_error, "the browse did not finish its task");
        }
        Cmd::Reject { id, reason } => {
            let store = BrowseProposalStore::open_default()?;
            let p = store.reject(
                &store.find(&id)?.id,
                &reason.unwrap_or_default(),
                Utc::now(),
            )?;
            println!("Declined {}.", browse_proposal::short(&p.id));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn proposed(task: &str, untrusted: bool) -> BrowseProposal {
        let home = crate::testenv::HomeGuard::new("browses-show");
        let p = BrowseProposalStore::open_default()
            .unwrap()
            .propose(
                browse_proposal::admit(task).unwrap(),
                None,
                "chat-1",
                "call-1",
                Taint {
                    private: true,
                    untrusted,
                },
                Utc::now(),
            )
            .unwrap();
        drop(home);
        p
    }

    /// Step 3's gate, first half: the owner sees the whole task, however
    /// long, with the warning ahead of it.
    #[test]
    fn show_prints_every_word_that_would_leave() {
        let task = format!("start\n{}\nend of the task", "word ".repeat(380));
        let p = proposed(&task, false);
        let said = show(&p);
        assert!(said.contains(&task), "{said}");
        assert!(said.find("⚠").unwrap() < said.find("The whole task").unwrap());
        assert!(!said.contains("had also read content from outside"));
        assert!(show(&proposed("x", true)).contains("had also read content from outside"));
        assert!(title(&p).chars().count() <= TITLE_CHARS + 1);
    }

    /// A site is not the open web, and the owner is told which this is.
    #[test]
    fn a_site_is_named_wherever_it_is_decided() {
        let mut p = proposed("Read the orders", false);
        assert!(show(&p).contains("signed in nowhere"));
        p.site = Some("acme".into());
        let said = show(&p);
        assert!(said.contains("acme is opened, signed in as you"), "{said}");
        assert!(!said.contains("signed in nowhere") && said.contains("⚠"));
        // What is stopped is the method, so a link that acts is said to act.
        assert!(said.contains("as soon as it is opened"), "{said}");
        assert_eq!(title(&p), "acme: Read the orders");
        // And beside the buttons, which the text alone does not reach.
        assert_eq!(card(&p)["site"], "acme");
        assert_eq!(card(&p)["text"], said);
    }

    /// A second click is told so, and starts no process.
    #[tokio::test]
    async fn a_decided_browse_is_not_reported_as_released() {
        let _home = crate::testenv::HomeGuard::new("browses-twice");
        let store = BrowseProposalStore::open_default().unwrap();
        let taint = Taint {
            private: true,
            untrusted: false,
        };
        let task = browse_proposal::admit("x").unwrap();
        let p = store
            .propose(task, None, "chat-1", "call-1", taint, Utc::now())
            .unwrap();
        store.reject(&p.id, "no", Utc::now()).unwrap();
        let e = accept_in_background(&p.id).await.unwrap_err().to_string();
        assert!(e.contains("already decided (rejected)"), "{e}");
    }

    #[test]
    fn an_answer_cannot_drive_the_terminal() {
        let mut p = proposed("x", false);
        p.answer = Some(Answer {
            text: "a\u{1b}[2Jb\u{202e}c\nd".into(),
            is_error: false,
            external: true,
        });
        let said = show(&p);
        assert!(said.contains("a[2Jbc\nd") && !said.contains('\u{1b}'));
    }

    /// The other half: what a released browse is built from carries nothing
    /// of the owner's, whatever the command line asked for.
    #[test]
    fn a_released_browse_is_built_with_browse_and_nothing_of_the_owners() {
        let _home = crate::testenv::HomeGuard::new("browses-opts");
        let asked = GlobalOpts {
            tools: vec!["fs_read".into()],
            system: Some("the owner's private notes".into()),
            workspace: Some("/".into()),
            yes: true,
            ..GlobalOpts::default()
        };
        let o = clean_opts(&asked, "browse").unwrap();
        assert_eq!(o.tools, ["browse"]);
        assert!(o.system.is_none() && !o.yes);
        assert!(o.workspace.unwrap().ends_with("browse"));
        assert!(o.no_mcp && o.no_skills && o.no_learned_rules && o.no_charter);
        assert!(o.no_situation_brief && o.no_messages && o.global_config_only);
    }
}
