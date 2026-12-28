//! `mecha questions` — what the agent is stuck on, and answering it.
//!
//! The review surface for [`mecha_core::questions`], and the other half of
//! D13. A delegated run that needed a decision ended rather than waited; this
//! is where the owner finds the question and where the answer goes back in.
//!
//! A final decision ends its mail job. Other answers resume the run.
//! The answer becomes the next user turn of the conversation that asked, in
//! the jail it asked from, with its plan restored — because a reply that did
//! not continue the conversation would be a note to nobody. That also means
//! this verb spends the model, which is why the store's own `answer` does not:
//! recording an answer and acting on it are separate, so a listing can never
//! start a run.

use anyhow::{bail, Context, Result};
use mecha_core::questions::{ParkingAsker, Question, QuestionKind, QuestionStore};
use mecha_core::session::{Record, Session};

use crate::setup::{staged_ids, withhold_tool};
use crate::{setup, GlobalOpts};

#[derive(clap::Args, Debug)]
pub struct Args {
    #[command(subcommand)]
    pub cmd: Option<Cmd>,
}

#[derive(clap::Subcommand, Debug)]
pub enum Cmd {
    /// What is waiting on you (default).
    List {
        /// Include answered, dismissed and abandoned questions.
        #[arg(long)]
        all: bool,
    },
    /// One question in full, with where it came from.
    Show { question: String },
    /// Answer, and resume the run that asked.
    Answer {
        question: String,
        /// Nobody is at a terminal — take the unattended posture.
        ///
        /// **The same D3 decision `tasks work --unattended` carries, and it
        /// is load-bearing rather than ergonomic here.** Resuming builds an
        /// interactive agent, which installs `TerminalApprover`; detached
        /// from the web its stdin is `/dev/null`, `read_line` returns
        /// `Ok(0)`, and EOF-is-not-consent turns every approval into
        /// `Decision::Deny("the user declined this call")` — which the loop
        /// renders `"Denied by the user: "`, the exact string the learning
        /// miner reads a *correction* out of. So the run would not merely
        /// fail; it would teach mecha rules from a person who was never
        /// asked. `ModeApprover` says no in the machine's voice instead, and
        /// D3 stands: a run gets more permission by acquiring a human, never
        /// by asking for one.
        #[arg(long)]
        unattended: bool,
        /// With Approve, repeat once per plan question in order. An empty value lets mecha decide.
        #[arg(long = "plan-answer", value_name = "TEXT")]
        plan_answers: Option<Vec<String>>,
        /// Your answer. Trailing words are joined, so it needs no quoting.
        #[arg(required = true, num_args = 1..)]
        answer: Vec<String>,
    },
    /// Give up on a question without answering it. The run is not resumed.
    Abandon { question: String },
    /// Close the question without resuming the run or changing its task.
    Dismiss { question: String },
}

pub async fn run(global: &GlobalOpts, args: Args) -> Result<()> {
    // A run's shell can invoke the CLI too, including the older verb.
    if matches!(args.cmd, Some(Cmd::Dismiss { .. } | Cmd::Abandon { .. })) {
        anyhow::ensure!(
            super::actor::acting_actor() == mecha_core::closure::Actor::Owner,
            "Only the owner can close a question without answering it."
        );
    }
    match args.cmd.unwrap_or(Cmd::List { all: false }) {
        Cmd::List { all } => list(all),
        Cmd::Show { question } => show(&question),
        Cmd::Answer {
            question,
            unattended,
            answer,
            plan_answers,
        } => {
            answer_and_resume(
                global,
                &question,
                &answer.join(" "),
                unattended,
                plan_answers,
            )
            .await
        }
        Cmd::Dismiss { question } => {
            let q = store()?.dismiss(&question)?;
            println!(
                "Question {} dismissed. The run did not resume.",
                short(&q.id)
            );
            Ok(())
        }
        Cmd::Abandon { question } => {
            let q = store()?.abandon(&question)?;
            // `short`, not `&id[..8]` — the head of a `Session::new_id` is a
            // date, so two questions abandoned on one day printed the same
            // handle. The one call site that had its own copy of the bug.
            println!("{} abandoned — the run was not resumed", short(&q.id));
            Ok(())
        }
    }
}

fn store() -> Result<QuestionStore> {
    QuestionStore::open(QuestionStore::default_root()?)
}

fn short(id: &str) -> &str {
    QuestionStore::short(id)
}

fn list(all: bool) -> Result<()> {
    let store = store()?;
    let items = if all {
        store.items()?
    } else {
        store.open_items()?
    };
    if items.is_empty() {
        println!(
            "{}",
            if all {
                "no questions have ever been asked"
            } else {
                "nothing is waiting on you"
            }
        );
        return Ok(());
    }
    for q in &items {
        println!("{}", list_line(q));
    }
    println!("\n{} question(s)", items.len());
    if items
        .iter()
        .any(|q| q.is_open() && q.resume == mecha_core::questions::Resume::Chat)
    {
        println!("{WEB_ONLY}: answer it in the web app (Tasks → Review) — it resumes in its chat");
    }
    Ok(())
}

/// The word a listed question carries when `questions answer` will refuse
/// it: a `chat` question is answered in the web app, as `show` says.
const WEB_ONLY: &str = "web";

/// Keep approval out of every summary until the owner can see the steps.
pub(super) fn plan_line(q: &Question) -> Option<String> {
    (q.kind == QuestionKind::Plan).then(|| {
        format!(
            "{} (see `mecha questions show {}`)",
            q.summary(),
            short(&q.id)
        )
    })
}

/// One question, one line of `questions list`.
fn list_line(q: &Question) -> String {
    // The taint marker is not decoration. A question is composed by a
    // model that may have been reading third-party text, so an armed
    // snapshot means "review the question itself", not only its answer.
    let mark = if q.taint.untrusted { " ⚠" } else { "" };
    // Said on the line, before the owner types `questions answer` and is
    // refused: only the web app answers a chat question.
    let web = if q.is_open() && q.resume == mecha_core::questions::Resume::Chat {
        format!(" {WEB_ONLY}")
    } else {
        String::new()
    };
    format!(
        "{:<10}  {:<10}{}{}  {}",
        short(&q.id),
        q.status,
        mark,
        web,
        if q.kind == QuestionKind::Wait && q.is_open() {
            format!(
                "{}  ({})  [{}]",
                q.asked(),
                q.task_id.as_deref().unwrap_or("task"),
                q.options.join(" | ")
            )
        } else {
            plan_line(q).unwrap_or_else(|| q.summary())
        }
    )
}

fn show(id: &str) -> Result<()> {
    let q = store()?.find(id)?;
    let options = if q.kind == QuestionKind::Plan {
        if q.taint.untrusted {
            eprintln!("{TAINT_WARNING}");
        }
        if let Some(plan) = q.plan.as_ref().filter(|p| !p.steps.is_empty()) {
            println!("{}\n", plan.display());
            q.options.as_slice()
        } else {
            println!("{}\n", q.asked());
            &[]
        }
    } else {
        warn_if_tainted(&q);
        // The goal is printed once, as its typed row below.
        println!("{}\n", q.asked());
        q.options.as_slice()
    };
    for opt in options {
        println!("  - {opt}");
    }
    if !options.is_empty() {
        println!();
    }
    println!("id       {}", q.id);
    println!("status   {}", q.status);
    println!("asked    {}", q.asked_at);
    if let Some(t) = &q.task_id {
        println!("task     {t}");
    }
    // The goal the run put up for confirmation, as the typed record beside
    // the prose above — so a reader can see that answering this *is* the
    // confirmation the appraisal will read, and what pointer it confirms.
    // One line, whatever a stored record holds: the tool collapses the
    // sentence at the door, and a record written by anything else must not
    // be able to add an `answered …` row to this block (found on review).
    if let Some(goal) = &q.goal {
        let sentence = goal
            .sentence
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        match &goal.serves {
            Some(serves) => println!("goal     {sentence} (serves {serves})"),
            None => println!("goal     {sentence}"),
        }
    }
    println!("session  {}", q.session_id);
    if q.is_open() && q.resume == mecha_core::questions::Resume::Chat {
        println!("resumes  in its chat — answer it in the web app (Tasks → Review)");
    }
    if let Some(at) = &q.dismissed_at {
        println!("dismissed {at}");
    }
    if let Some(a) = &q.answer {
        println!(
            "\nanswered {}\n{a}",
            q.answered_at.as_deref().unwrap_or("?")
        );
    }
    Ok(())
}

const TAINT_WARNING: &str =
    "⚠ third-party content was in this conversation when the question was asked.";

/// Say so when the asking conversation held third-party content.
///
/// **A question is an inbound request for information, and an injected model
/// asks well-formed questions.** "Which credential should I use for the
/// deploy?" is indistinguishable in shape from a reasonable one. The interlock
/// still governs whatever the run does afterwards, so this is not the only
/// control — but the owner is the one composing the answer, and they are
/// entitled to know what was in the room when the question was written.
///
/// It warns and does not block, unlike `outbox send`'s confirmation. The
/// difference is who authors the bytes: a release executes words the *model*
/// wrote, where an answer is the owner's own, typed deliberately. A y/n prompt
/// immediately after they typed it would buy nothing and teach them to hit
/// enter — which is the habit the outbox's confirmations then have to fight.
fn warn_if_tainted(q: &Question) {
    if q.taint.untrusted {
        eprintln!(
            "{TAINT_WARNING}\n\
             \x20 Read the question itself as possibly not the assistant's own — an injected\n\
             \x20 run asks well-formed questions too.\n"
        );
    }
}

async fn answer_and_resume(
    global: &GlobalOpts,
    id: &str,
    answer: &str,
    unattended: bool,
    plan_answers: Option<Vec<String>>,
) -> Result<()> {
    // An answer is the owner's words to a waiting run. A model that could
    // type it would be answering its own question in the owner's name, and
    // an approved shell call is a yes to the command, not the sentence.
    anyhow::ensure!(
        super::actor::acting_actor() == mecha_core::closure::Actor::Owner,
        "Only the owner can answer a question."
    );
    let store = store()?;
    let q = store.find(id)?;
    if q.kind == QuestionKind::Ask && q.resume == mecha_core::questions::Resume::Background {
        if let Some(task) = q.task_id.as_deref() {
            let items = mecha_core::work_brief::Store::in_home(&mecha_core::work::mecha_home()?);
            if let Ok(Some(item)) = items.for_run(task, true, Some(&q.session_id)) {
                if item.asks_decision(&q) {
                    q.check_plan_answers(answer, plan_answers.as_deref())?;
                    anyhow::ensure!(!answer.trim().is_empty(), "Give your decision.");
                    warn_if_tainted(&q);
                    if q.is_open() {
                        store.answer_with(&q.id, answer, |locked| {
                            let current = items.get(&item.thread)?.context("Missing brief.")?;
                            anyhow::ensure!(
                                current.version() == item.version()
                                    && current.asks_decision(locked),
                                "This decision changed."
                            );
                            anyhow::ensure!(
                                super::tasks::markers()?.running(task).is_none(),
                                "The job is still running. Try again shortly."
                            );
                            Ok(())
                        })?;
                    } else if q.answer.as_deref() != Some(answer) {
                        q.ensure_answerable()?;
                    }
                    anyhow::ensure!(
                        super::tasks::finish_local(global, &items, &item).await?,
                        "No decision was recorded."
                    );
                    return Ok(());
                }
            }
        }
    }
    q.ensure_answerable()?;
    q.check_plan_answers(answer, plan_answers.as_deref())?;
    if q.kind == QuestionKind::Wait {
        mecha_core::workflow::WorkflowStore::default_store()?.answer_wait(
            &store,
            &q.id,
            answer,
            chrono::Utc::now(),
        )?;
        println!("Wait updated. Serve checks pending wakes each minute.");
        return Ok(());
    }
    // **A chat question is answered in the web app, and nothing here
    // consumes it** (A2). Its answer is the owner's own turn in the chat the
    // run asked from — the page's approver, its mode, steerable — which only
    // `mecha serve` holds; resumed from here it would be the detached,
    // unattended run A2 replaced. Refused before the store is touched, so
    // the question is still open where it can be answered.
    if q.resume == mecha_core::questions::Resume::Chat {
        bail!(
            "question {} resumes as a chat — answer it in the web app (Tasks → Review), where \
             your answer continues the conversation as your own turn. Nothing was answered here.",
            short(&q.id)
        );
    }
    warn_if_tainted(&q);

    // **D11 on this door too: one live run per task.**
    //
    // `tasks work` has refused to start a second run on a held task since
    // phase 1; the resume — which is also a run, on the same session, moving
    // the same board — never learned it, and unconditionally
    // `mark_running`s below. Answering two questions on one session is not a
    // theoretical path: a run can park more than one, and the surfaces now
    // *tell* the owner to answer the others too. Three things break
    // concurrently: the second `mark_running` overwrites the first's pid, so
    // `tasks stop` ends the wrong run; whichever finishes first calls
    // `clear`, disarming the stop button for the one still going; and both
    // record against an independently loaded transcript, so `record_run`
    // sees divergence and writes a `rewrite` that clobbers the other's
    // history.
    //
    // **A resumed delegation takes a seat too when nobody is watching.** It
    // is still a background run on the shared model, so leaving it uncounted
    // would make answering a question the way to exceed the pool. What it
    // does *not* do is wait: the answer is already stored, so a full pool
    // reports and this verb can simply be run again. An attended resume takes
    // none, like an attended `tasks work` — the reserve exists for the person
    // at the keyboard.
    let _seat = if unattended {
        match super::tasks::permits()?.take(&format!("answer {}", q.session_id))? {
            Ok(held) => Some(held),
            Err(busy) => anyhow::bail!(
                "the model is busy with {} background run(s) — your answer is saved; run \
                 `mecha questions answer` again when one ends",
                busy.len()
            ),
        }
    } else {
        None
    };

    // Checked before `setup::prepare`, which pays an MCP startup: a refusal
    // that costs a second is a refusal people read.
    //
    // Keyed on the task rather than the session because the marker store is,
    // and because that is what `stop` addresses. A question with no task
    // cannot be guarded here — no front-end produces one today, since both
    // askers are installed with a task in hand.
    if let Some(task) = q.task_id.as_deref() {
        if super::tasks::markers()?.running(task).is_some() {
            bail!(
                "a run is already working {task} — answering now would start a second \
                 one on the same conversation. `mecha tasks stop {task}` ends it \
                 first, or wait for it to finish and answer then."
            );
        }
    }

    // The recorded jail, for the outbox's reason one door over: a continuation
    // resolved against a different root is a different run.
    let mut opts = global.clone();
    if opts.workspace.is_none() {
        opts.workspace = q.workspace.clone();
        // A task's background run that asked from its own work directory
        // continues on the terms it had there (`setup::works_unasked`): it
        // still writes in that folder without asking, or a run that parked a
        // question would come back able to do less than when it left. Only
        // the task's own directory, compared as it resolves; a question a
        // web chat's task conversation parked has another jail and keeps
        // the approver it always had.
        opts.own_work_folder = unattended
            && matches!(
                (q.task_id.as_deref(), q.workspace.as_deref()),
                (Some(task), Some(jail)) if super::tasks::is_own_work_folder(task, jail)
            );
    }
    // The asking session, read once and before the MCP servers start: its
    // transcript is the conversation the run resumes, and its first run
    // record is the surface the asking run's block was matched against —
    // restored, like the jail above, never asserted. The board's task door
    // on `serve` parks a run whose block was matched as `web` while its
    // session records `task`; a continuation that asserted `task`
    // re-rendered the block on another surface mid-conversation and
    // recorded a key the miner then stamped over (found on review). And a
    // record naming none — before the field, `--no-learned-rules`, no
    // store on disk — is a run that matched no surface-scoped rule, so
    // the continuation declares none too: unknown is not a key (found on
    // review, twice).
    let dir = Session::default_dir()?;
    let path = Session::find(&dir, &q.session_id)
        .with_context(|| format!("the session that asked ({}) is gone", q.session_id))?;
    let asked = Session::read(&path)?;
    anyhow::ensure!(
        !asked.convo.has_dynamic_goal_context(),
        "questions answer cannot resume versioned goal context; the question remains pending. \
         Review it with `mecha questions show {}`; this delegated command cannot preserve \
         the owner-input contract",
        short(&q.id)
    );
    opts.surface = asked.configs.first().and_then(|rc| rc.rules_surface);
    // The goal the same way: the one the asking run's block was matched
    // toward, restored off its record — never the conversation's anchor,
    // and none where the record names none or one this build cannot name
    // (a parked goal is not a key a continuation may present as its own).
    opts.goal = asked
        .configs
        .first()
        .and_then(|rc| rc.rules_goal.as_ref())
        .and_then(mecha_core::situation::GoalKey::named)
        .cloned();
    // A resume continues the delegated run that asked, so it may not close
    // its own task either (S8) — whatever surface its block was matched on.
    opts.run_posture = Some(mecha_core::closure::RunPosture::Delegated);
    let mut prepared = setup::prepare(&opts, !unattended).await?;

    // The same refusal `tasks work` makes, for the same reason: this is that
    // delegated run continuing, with the same tools and the same ability to
    // send. Without the route a `mail_send` here delivers for real, and
    // answering a question is exactly the moment nobody is re-reading config.
    if prepared.agent.context().outbox.is_none() {
        bail!(
            "resuming needs the outbox: name your send tools in `[outbox] tools` so drafts \
             are staged instead of delivered"
        );
    }
    if q.task_id.is_some() {
        let holders = setup::subagents_holding(&prepared.config, "kg_task_update");
        if !holders.is_empty() {
            bail!(
                "subagent(s) {} allowlist `kg_task_update`, so the resumed run could close its \
                 own task. Remove it from their `tools` in config first.",
                holders.join(", ")
            );
        }
    }

    let (meta, mut prior) = (asked.meta, asked.convo);
    let home = mecha_core::work::mecha_home()?;
    let work_store = mecha_core::work_brief::Store::in_home(&home);
    let (task, work_item) = if let Some(id) = q.task_id.as_deref() {
        let item = work_store.for_run(id, true, Some(&meta.id));
        if item.is_err() || mecha_core::capture::needs_notes_check(&home, id, &prior.messages)? {
            let row = super::tasks::find_task_in(
                prepared.agent.registry(),
                &prepared.agent.context().tools,
                id,
            )
            .await;
            match (row, item) {
                (Ok(row), Err(_)) if row["captured_from"]["kind"] != "mail" => {
                    let item = work_store.for_run(id, false, Some(&meta.id))?;
                    (Some(row), item)
                }
                (Ok(row), item) => (Some(row), item?),
                // Only the notes wanted the board. An answer must not wait for it.
                (Err(error), Ok(item)) => {
                    eprintln!(
                        "warning: continuing without a fresh read of the task's notes: {error:#}"
                    );
                    (None, item)
                }
                (Err(error), Err(_)) => return Err(error),
            }
        } else {
            (None, item?)
        }
    } else {
        (None, None)
    };
    if let Some(item) = &work_item {
        anyhow::ensure!(
            !item.ended()
                && item.status == mecha_core::work_brief::Status::Started
                && item.runs.iter().any(|r| r.session_id == meta.id),
            "This question does not belong to the running brief."
        );
        // The first read of the brief failed. Never turn a decision into a run.
        anyhow::ensure!(
            !item.asks_decision(&q),
            "Couldn't read this job a moment ago. Answer again."
        );
        super::tasks::check_brief(&mut prepared.agent, item)?;
    }

    // D15 — the plan comes back with the conversation, so the resumed run
    // reads its own list rather than rebuilding one from the summary.
    if let Some(todo) = &prepared.todo {
        let plan = mecha_core::tool::todo::PlanKey::of(&prepared.agent.context().tools);
        if let Some(n) = todo.rehydrate(&plan, &prior.messages) {
            eprintln!("restored a plan of {n} item(s)");
        }
    }
    prepared.restore_loaded_skills(&prior.messages);

    let session = Session { meta, path };
    let mut context = work_item
        .as_ref()
        .map(|item| item.opening())
        .transpose()?
        .unwrap_or_default();
    // The same surface the asking run had: it still may not close its own
    // task (D6), and it may still need to ask again — a task can take more
    // than one round trip, and the second question is as legitimate as the
    // first.
    // Kept, not discarded: the same handle that takes the tool off the
    // model's surface is what the harness moves the board with (D5/D6).
    let update = match q.task_id.as_deref() {
        Some(_) => {
            withhold_tool(&mut prepared.agent.registry_mut(), "kg_task_update").map(|(_, t)| t)
        }
        None => None,
    };
    let questions = std::sync::Arc::new(store);
    let asker = std::sync::Arc::new(
        ParkingAsker::new(
            std::sync::Arc::clone(&questions),
            &q.session_id,
            q.task_id.clone(),
        )
        .with_clock(prepared.agent.clock(), prepared.agent.config().timezone()),
    );
    let mail = prepared.agent.context().outbox.as_ref().and_then(|route| {
        mecha_core::wait::MailRoute::for_run(
            route,
            prepared.agent.registry(),
            prepared.config.agent.timezone(),
        )
    });
    let checker = prepared.agent.wait_checker();
    super::tasks::register_questions(
        &mut prepared.agent.registry_mut(),
        checker,
        mail,
        asker.clone(),
        &session,
        q.task_id.is_some(),
    )?;
    if let Some(route) = &prepared.agent.context().outbox {
        route.set_session_id(&q.session_id);
        if let Some(task) = &q.task_id {
            let _ = route.task.set(task.clone());
        }
    }
    prepared.agent.ctx_mut().browse_session = Some(q.session_id.clone());

    let staged_before = staged_ids(&q.session_id);
    let tctx = std::sync::Arc::clone(&prepared.agent.context().tools);

    // A dismissal can win during setup. Recheck under the question
    // lock before claiming the task, then release it before any board RPC.
    let mut workflow = None;
    let mut report = None;
    let run_markers = super::tasks::markers()?;
    #[cfg(feature = "memory-prototype")]
    let mut memory = super::tasks::TaskMemory::default();
    // Do not hold the question lock over a store read. A later stamp
    // under the lock can only increase taint.
    #[cfg(feature = "memory-prototype")]
    let recall = if let Some(id) = q.task_id.as_deref() {
        prior.taint.merge(q.taint);
        super::recall::BoardRecall::prepare(&prepared, &session, &mut prior, id, None).await
    } else {
        super::recall::BoardRecall::default()
    };
    let recorded_q = questions.answer_with_plan(&q.id, answer, plan_answers, |_locked| {
        // A plan can quote questions composed after reading outside text.
        // The park can have reached disk before the transcript checkpoint.
        prior.taint.merge(_locked.taint);
        let notes = task
            .as_ref()
            .map(|row| super::tasks::task_notes(row, &mut prior))
            .transpose()?
            .unwrap_or_default();
        context.push_str(&notes);
        #[cfg(feature = "memory-prototype")]
        context.push_str(recall.notice(&prepared));
        if !context.is_empty() {
            context.push('\n');
        }

        #[cfg(feature = "memory-prototype")]
        if q.task_id.is_some() {
            memory = super::tasks::begin_task_memory(
                &mut prepared,
                &session,
                mecha_core::memory_session::TaskOpening::owner_answer_with_context(
                    _locked, answer, &context,
                )
                .with_recall(&recall.blocks),
                prior.goal_anchor.as_ref(),
            );
        }
        if !notes.is_empty() {
            session.append(&Record::Taint(prior.taint))?;
        }
        mecha_core::archive::reopened(&session.path, &session.meta.id);
        // Claim the workflow before consuming the question. A refused launch
        // leaves the owner's answer retryable.
        if let Some(id) = q.task_id.as_deref() {
            let store = mecha_core::workflow::WorkflowStore::default_store()?;
            let guard = store.start_task(
                id,
                id,
                &q.session_id,
                &prepared.workspace,
                mecha_core::notification::StartedBy::Owner,
                chrono::Utc::now(),
            )?;
            store.update(id, |w| {
                w.outbox_root = prepared.config.outbox.dir.clone();
                Ok(())
            })?;
            // A run visible as running must be stoppable. Name its transcript
            // too, so a concurrent resume sees that this process holds it.
            if let Some(item) = &work_item {
                report = mecha_core::work_brief::execution::Execution::install(
                    &mut prepared.agent,
                    work_store.clone(),
                    item,
                    &session,
                    &mut prior,
                    guard.run_id(),
                    Some(&asker),
                )?;
            }
            run_markers.mark_running_for(id, None, Some(&q.session_id))?;
            workflow = Some((store, id.to_string(), guard));
        }
        // After the withhold and the insert, never before: `RunConfig::of` reads
        // the registry at call time, so an earlier append records a surface that
        // never existed — one still holding `kg_task_update`, still missing
        // `ask_user`. `mecha replay` rebuilds the run from this.
        session.append(&Record::Config(mecha_core::session::RunConfig::of(
            &prepared.agent,
            &prepared.config,
            &prepared.provider_name,
            &prepared.levers_off,
            Some(&prepared.rules),
        )))?;

        Ok(())
    })?;

    // The ball comes back to the agent for as long as the run lasts. Without
    // this the board would say the task is waiting on *you* while a run is
    // actively working it — the same lie `tasks work` moves the status to
    // avoid, one door over.
    if let (Some(update), Some(task)) = (&update, q.task_id.as_deref()) {
        match super::tasks::move_task(
            prepared.agent.registry(),
            update,
            &tctx,
            task,
            "waiting",
            super::tasks::AGENT,
            None,
        )
        .await
        {
            Ok(super::tasks::HarnessStep::Move) => {}
            // Closed since it parked the question: the owner's close stands,
            // and the answer still goes to the run — it may have more to say.
            Ok(super::tasks::HarnessStep::KeepClosure) => {
                eprintln!("note: {task} is closed; the board keeps it closed")
            }
            Err(e) => eprintln!("warning: the board still says you hold {task}: {e:#}"),
        }
    }

    let mut convo = prior;
    let text = recorded_q.resume_with_context(answer, &context);
    // **Folded, not pushed.** The asking run was stopped by a cancel, and a
    // cancel keeps the partial turn — so depending on where it landed, the
    // recorded transcript may end on the *user* message carrying the tool
    // results of the turn the question was asked in. Pushing there makes two
    // user messages in a row, which is invalid on the Anthropic backend and
    // merely tolerated by llama-server: the shape that passes locally and
    // 400s in production. `append_user_text` is the same fold steering uses,
    // and it is a no-op difference when the transcript ends on an assistant
    // turn, which is what the first live run happened to produce.
    // Snapshotted **before** the fold, and nothing is appended by hand. A
    // fold modifies the last message in place, so an explicit
    // `Record::Message` would duplicate it and a snapshot taken afterwards
    // would hide it — `record_run` compares the two states and writes an
    // append or a `rewrite` as the change actually was. That is the same
    // mechanism compaction relies on, used here for the same reason: the file
    // must not be able to disagree with the conversation.
    let recorded = convo.messages.clone();
    // Only a recording task needs separate native blocks. In particular
    // the feature-off transcript keeps its original single block.
    #[cfg(feature = "memory-prototype")]
    let split = memory.recording.is_some();
    #[cfg(not(feature = "memory-prototype"))]
    mecha_core::agent::append_user_text(&mut convo.messages, text.concat());
    #[cfg(feature = "memory-prototype")]
    if split && recorded_q.kind == QuestionKind::Plan && answer == mecha_core::tool::plan::APPROVE {
        // Record only the exact approval. The decisions travel with the plan.
        if let Err(error) = session.append(&Record::TaskApproval {
            block: mecha_core::message::Block::text(answer),
        }) {
            memory.warning = Some(super::tasks::RecordingWarning::Failed(
                error.to_string().replace(['\r', '\n'], " "),
            ));
            memory.recording = None;
        }
    }
    #[cfg(feature = "memory-prototype")]
    for block in if split { text } else { vec![text.concat()] } {
        mecha_core::agent::append_user_text(&mut convo.messages, block);
    }

    #[cfg(feature = "memory-prototype")]
    let recorded = if recall.blocks.is_empty() {
        recorded
    } else {
        recall.record(&convo)?;
        for text in &recall.blocks {
            mecha_core::agent::append_user_text(&mut convo.messages, text.clone());
        }
        session.record_messages(&recorded, &convo.messages)?;
        convo.messages.clone()
    };
    eprintln!("resuming {} with the answer", q.session_id);
    // Steerable for the same reason the first pass is: this run is just as
    // detached, just as long, and the owner is just as absent from it.
    let steering = std::sync::Arc::new(std::sync::Mutex::new(
        std::collections::VecDeque::<String>::new(),
    ));
    let mut cx = (**prepared.agent.context())
        .clone()
        .with_queued_input(std::sync::Arc::clone(&steering));
    // The goal the owner just confirmed is this run's anchor (§17.7 item
    // 4's sensor): the pointer the question carried, now that an answer
    // stands beside it. Seeded on the run's own context — the loop mints a
    // fresh track per run carrying this anchor, so nothing else on the
    // agent sees it. The answer's prose is not read; a correction in it
    // is the owner's to restate on the next question.
    if let Some(seeded) = mecha_core::questions::seed_anchor(&cx.tools, &recorded_q) {
        cx.tools = std::sync::Arc::new(seeded);
    }
    // A resumed delegation is a delegation: same ceiling, or answering a
    // question would drop the run back to the terminal's twelve turns.
    if cx.budget.max_turns.is_none() {
        cx.budget.max_turns = Some(super::tasks::TASK_MAX_TURNS);
    }
    #[cfg(feature = "memory-prototype")]
    recall.attach(&mut cx, &session);
    #[cfg(feature = "memory-prototype")]
    if let Some((store, id, guard)) = &workflow {
        memory.bind_task_steps(
            &prepared,
            &session,
            &mut convo,
            (id, guard, store),
            &cx.tools,
        );
    }
    #[cfg(feature = "memory-prototype")]
    let (sent, received) = std::sync::mpsc::channel();
    #[cfg(feature = "memory-prototype")]
    let pump = q.task_id.as_deref().map(|task| {
        super::tasks::steer_pump_recording(
            task,
            steering.clone(),
            memory.recording.as_ref().map(|_| sent),
        )
    });
    #[cfg(not(feature = "memory-prototype"))]
    let pump = q
        .task_id
        .as_deref()
        .map(|task| super::tasks::steer_pump(task, steering));
    let outcome = crate::interrupt::run_interruptible_watching(
        &prepared.agent,
        &cx,
        &mut convo,
        q.task_id
            .as_deref()
            .map(|id| run_markers.events(id, &q.session_id)),
        q.task_id.as_deref().map(|task| {
            let m = super::tasks::markers().ok();
            let id = task.to_string();
            std::sync::Arc::new(move || m.as_ref().is_some_and(|m| m.cancel_requested(&id)))
                as std::sync::Arc<dyn Fn() -> bool + Send + Sync>
        }),
        pump,
    )
    .await;
    #[cfg(not(feature = "memory-prototype"))]
    if let Some(task) = q.task_id.as_deref() {
        run_markers.clear(task);
    }
    // The workflow finish bounds this turn in the transcript. Even a
    // failed write must still let the workflow finish and the bell ring.
    let recording = session.record_run(&recorded, &convo).and_then(|()| {
        if let Err(e) = &outcome {
            let _ = session.record_run_error(
                mecha_core::session::RunErrorClass::of(e),
                mecha_core::session::FailedTurn::Kept,
            );
        }
        session.append(&Record::Taint(convo.taint))
    });
    if recording.is_ok() {
        if let Ok(o) = &outcome {
            if let Err(e) = session.record_outcome(o) {
                eprintln!("warning: this run's outcome was not recorded: {e:#}");
            }
        }
    }
    #[cfg(feature = "memory-prototype")]
    if let Some(run) = memory.recording.take() {
        let pending = steering.lock().unwrap_or_else(|e| e.into_inner()).len();
        memory.warning = super::tasks::finish_task_memory(
            run,
            super::tasks::delivered_steers(received, pending),
        );
    }
    #[cfg(feature = "memory-prototype")]
    memory.finish_task_steps(&recording);
    #[cfg(feature = "memory-prototype")]
    if let Some(task) = q.task_id.as_deref() {
        run_markers.clear(task);
    }
    let saved = super::tasks::saved_report(report, &outcome);
    if let Some((store, id, guard)) = &workflow {
        super::tasks::notify_task_run(
            id,
            guard,
            &q.session_id,
            unattended,
            &convo,
            &outcome,
            asker.parked().into_iter().next(),
        );
        super::tasks::record_brief_stop(&work_store, work_item.as_ref(), guard.run_id(), &outcome)
            .await;
        if let Err(e) = store.finish_task(
            id,
            guard.run_id(),
            outcome.is_err(),
            crate::setup::staged_ids(&q.session_id)
                .into_iter()
                .collect(),
            asker.parked().to_vec(),
            chrono::Utc::now(),
        ) {
            eprintln!("warning: workflow outcome could not be recorded: {e:#}");
        }
    }
    recording?;
    asker.stamp_taint(convo.taint);

    if let Err(e) = outcome {
        // The same restore `tasks work` does, for the same reason: this run
        // moved the board to say the agent had the task, and a task pinned to
        // the agent with no process running is the queue growing for a reason
        // nobody can see. It was missing here because the move back sat below
        // the bail — the hazard is identical, the door is different.
        if let (Some(update), Some(task)) = (&update, q.task_id.as_deref()) {
            match super::tasks::move_task(
                prepared.agent.registry(),
                update,
                &tctx,
                task,
                "waiting",
                super::tasks::OWNER,
                None,
            )
            .await
            {
                Ok(super::tasks::HarnessStep::Move) => {}
                Ok(super::tasks::HarnessStep::KeepClosure) => {
                    eprintln!(
                        "note: {task} was closed while its run was in flight; it stays closed"
                    )
                }
                Err(restore) => {
                    eprintln!("warning: the board still says the agent has {task}: {restore:#}")
                }
            }
        }
        bail!("the resumed run failed: {e:#}");
    }

    // And back to you when it stops, for the reason it went the other way.
    if let (Some(update), Some(task)) = (&update, q.task_id.as_deref()) {
        match super::tasks::move_task(
            prepared.agent.registry(),
            update,
            &tctx,
            task,
            "waiting",
            if asker.waiting() {
                ""
            } else {
                super::tasks::OWNER
            },
            None,
        )
        .await
        {
            Ok(super::tasks::HarnessStep::Move) => {}
            Ok(super::tasks::HarnessStep::KeepClosure) => {
                eprintln!("note: {task} was closed while its run was in flight; it stays closed")
            }
            Err(e) => eprintln!(
                "warning: the board still says {} has {task}: {e:#}",
                super::tasks::AGENT
            ),
        }
    }

    if let Some(item) = saved? {
        super::tasks::finish_local(global, &work_store, &item).await?;
        return Ok(());
    }
    let staged: Vec<String> = staged_ids(&q.session_id)
        .into_iter()
        .filter(|s| !staged_before.contains(s))
        .collect();
    println!();
    if !staged.is_empty() {
        println!(
            "{} draft(s) staged — `mecha outbox` to review, nothing has been sent",
            staged.len()
        );
    }
    if asker.waiting() {
        println!("The task is waiting for an event.");
        return Ok(());
    }
    if let Some(next) = asker.parked().first() {
        if let Ok(nq) = questions.get(next) {
            let line = plan_line(&nq).unwrap_or_else(|| nq.question.trim().to_owned());
            println!("it needs another answer:\n\n  {line}\n");
            println!("  mecha questions answer {} \"...\"", short(&nq.id));
            return Ok(());
        }
    }
    if let Some(task) = &q.task_id {
        println!("{task} is `waiting` — `mecha tasks set {task} --status done` when you agree");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use mecha_core::agent::Taint;
    use mecha_core::questions::Resume;

    /// A chat question is answered in the web app (A2): the terminal says so
    /// and consumes nothing — the question is still open, with no answer on
    /// file, for the page to answer. Refused before the asking session is
    /// even looked for, so no agent is built for a refusal.
    #[tokio::test]
    async fn the_terminal_refuses_a_chat_question_without_consuming_it() {
        let _home = crate::testenv::HomeGuard::new("questions-chat-cli");
        let store = store().unwrap();
        let q = store
            .park_as(
                Resume::Chat,
                "Which room should the review be in?",
                vec![],
                "20261119T070000-0a1b2c3d",
                None,
                None,
                Taint::default(),
                None,
                None,
            )
            .unwrap();
        for unattended in [false, true] {
            let err = answer_and_resume(
                &GlobalOpts::default(),
                &q.id,
                "the small one",
                unattended,
                None,
            )
            .await
            .unwrap_err();
            let said = format!("{err:#}");
            assert!(said.contains("answer it in the web app"), "{said}");
            let after = store.get(&q.id).unwrap();
            assert!(after.is_open(), "the refusal consumed the question");
            assert!(after.answer.is_none());
        }
    }

    #[tokio::test]
    async fn wait_answers_work_without_a_transcript_or_provider() {
        use mecha_core::workflow::{Workflow, WorkflowStore};
        let home = crate::testenv::HomeGuard::new("wait-answers");
        let questions = store().unwrap();
        let workflows = WorkflowStore::default_store().unwrap();
        let now = chrono::Utc::now();
        for (task, choice) in [
            ("box", "Stop"),
            ("capped", "Go on"),
            ("lamp", "Keep waiting"),
            ("crate", "Go on without it"),
        ] {
            let mut w = Workflow::new(task.into(), "Check supplies".into(), home.dir.clone(), now);
            w.session_id = Some("missing".into());
            w.task_id = Some(task.into());
            w.state = "waiting".into();
            w.wait = Some(serde_json::from_value(serde_json::json!({
                "id":"wait-1","kind":"task","what":"tools","then":"Pack crates.","wakes":5,
                "since":now-chrono::Duration::days(2),"deadline":now,"state":"waiting","session":"missing"
            })).unwrap());
            let w = workflows.create(w).unwrap();
            let snapshot = if task == "capped" {
                serde_json::json!({"items":[{"id":"tools","status":"done"}]})
            } else {
                serde_json::Value::Null
            };
            workflows
                .check_wait(&w, &questions, &snapshot, now, true, |_| {})
                .unwrap();
            let q = questions.open_items().unwrap().pop().unwrap();
            let options = if task == "capped" {
                "[Go on | Stop]"
            } else {
                "[Keep waiting | Go on without it | Stop]"
            };
            assert!(list_line(&q).ends_with(options));
            answer_and_resume(&GlobalOpts::default(), &q.id, choice, true, None)
                .await
                .unwrap();
            assert!(questions.open_items().unwrap().is_empty());
            let row = workflows.get(task).unwrap();
            assert_eq!(row.waiting(), choice != "Stop");
            assert!(row.run_id.is_none());
        }
    }

    /// Only a question that resumes in chat needs the web app.
    #[test]
    fn the_list_marks_a_question_only_the_web_app_answers() {
        let _home = crate::testenv::HomeGuard::new("questions-list-web");
        let store = store().unwrap();
        let chat = store
            .park_as(
                Resume::Chat,
                "Which room should the review be in?",
                vec![],
                "20261119T070000-0a1b2c3d",
                None,
                None,
                Taint::default(),
                None,
                None,
            )
            .unwrap();
        let background = store
            .park(
                "Which account should the invoice go to?",
                vec![],
                "20261119T070000-4e5f6a7b",
                Some("task-1".into()),
                None,
                Taint::default(),
                None,
            )
            .unwrap();
        let web = format!(" {WEB_ONLY} ");
        let line = list_line(&chat);
        assert!(line.contains(&web), "{line}");
        assert!(line.contains("Which room"), "{line}");
        let line = list_line(&background);
        assert!(!line.contains(&web), "{line}");
    }
}
