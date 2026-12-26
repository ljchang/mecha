//! `mecha proposed-jobs` — the scheduled jobs a conversation proposed, and
//! the owner's answer.
//!
//! A proposal is the model's (`propose_job`); everything here is the
//! owner's. `accept` is the one way a proposal becomes a job — a trigger in
//! the trigger store, exactly the read-only job the web's Jobs form makes
//! (`mecha_core::job_proposal`, `ASSISTANT-FOLLOW-THROUGH-DESIGN.md` §Jobs
//! from the web, step 4). Shaped for `commands::review::review_source`, as
//! `mecha followups` is: `list --json`, `show`, `accept`, `reject [--reason TEXT]`.

use anyhow::{ensure, Context, Result};
use chrono::{DateTime, Utc};
use mecha_core::job_proposal::{self, Acceptance, JobProposal, JobProposalStore, PageHold};
use mecha_core::trigger::TriggerStore;

#[derive(clap::Args, Debug)]
pub struct Args {
    #[command(subcommand)]
    pub cmd: Option<Cmd>,
}

#[derive(clap::Subcommand, Debug)]
pub enum Cmd {
    /// Proposed jobs waiting on your answer (`--all` for decided ones too).
    List {
        #[arg(long)]
        json: bool,
        #[arg(long)]
        all: bool,
    },
    /// One proposed job whole: its prompt, its schedule and coming runs, and
    /// the conversation it came from.
    Show {
        id: String,
        /// Expand the program behind a watch.
        #[arg(long)]
        show_check: bool,
        #[arg(long)]
        json: bool,
    },
    /// Make it a job: a read-only trigger, switched on, under its name.
    Accept {
        id: String,
        /// Read the edited fields from show --json's "edit" object on stdin.
        #[arg(long)]
        edit_stdin: bool,
        /// A web client that did not echo an address cannot approve one.
        #[arg(long, hide = true, conflicts_with = "edit_stdin")]
        without_address: bool,
    },
    /// Decline it with an optional reason.
    Reject {
        id: String,
        #[arg(long)]
        reason: Option<String>,
    },
}

/// Where the owner decides one, as every surface names it.
const PANE: &str = "Review → Proposals → Jobs";

fn store() -> Result<JobProposalStore> {
    JobProposalStore::open_default()
}

/// A time in the proposal's own zone, which is the zone its schedule runs
/// in — not the reader's, so "07:00" on the line is the 07:00 it was asked
/// for.
fn local(p: &JobProposal, t: DateTime<Utc>) -> String {
    match p.tz() {
        Some(tz) => t.with_timezone(&tz).format("%a %b %-d %H:%M").to_string(),
        None => t.to_rfc3339(),
    }
}

fn next_run(p: &JobProposal) -> String {
    match p.next_runs(Utc::now(), 1).first() {
        Some(t) => format!("next {}", local(p, *t)),
        None => "no coming run could be read".to_string(),
    }
}

/// The list line's detail: the name, the schedule in its zone, the next
/// run, and whether the proposing conversation had read outside content.
fn detail(p: &JobProposal) -> String {
    let mut d = format!("`{}` · {} ({})", p.name, p.schedule, p.timezone);
    if p.is_proposed() {
        d.push_str(&format!(" · {}", next_run(p)));
    }
    if p.armed() {
        d.push_str(" · proposed after reading outside content");
    }
    if !p.is_proposed() {
        d.push_str(&format!(" · {}", p.status));
    }
    if p.accepted_by == Some(Acceptance::Auto) {
        d.push_str(" automatically, by its chat's auto setting");
    }
    d
}

/// Who accepted it, as `show` says it.
fn accepted_by(p: &JobProposal) -> Option<&'static str> {
    match (p.status.as_str(), p.accepted_by) {
        (job_proposal::ACCEPTED, Some(Acceptance::Owner)) => Some("you"),
        (job_proposal::ACCEPTED, Some(Acceptance::Auto)) => {
            Some("automatically — auto was on in its chat")
        }
        (job_proposal::ACCEPTED, _) => Some("not recorded"),
        _ => None,
    }
}

/// The reviewable object is the thing itself: the prompt is printed whole,
/// after everything that says what accepting it would do.
fn show(p: &JobProposal, show_check: bool) -> String {
    let mut out = String::new();
    out.push_str(&format!("proposed job  {}\n", p.id));
    out.push_str(&format!("status        {}\n", p.status));
    out.push_str(&format!("name          {}\n", p.name));
    if let Some(sample) = &p.check {
        if p.page_hold() == Some(PageHold::Unknown) {
            out.push_str("⚠ Review what it watches, the prompt and every line of the check before accepting.\n");
        } else if p.armed() {
            out.push_str("⚠ The conversation read outside content. Review what it watches, the prompt and every line of the check before accepting.\n");
        }
        out.push_str(&format!("watching      {}\n", sample.check.watching));
        out.push_str(&super::trigger::address_lines(&sample.check));
        if let Some(why) = p
            .page_hold()
            .filter(|h| p.is_proposed() && *h != PageHold::Untried)
        {
            out.push_str(why.reason());
            out.push('\n');
        }
    }
    out.push_str(&format!("schedule      {} ({})\n", p.schedule, p.timezone));
    if p.is_proposed() {
        let runs: Vec<String> = p
            .next_runs(Utc::now(), 3)
            .iter()
            .map(|t| local(p, *t))
            .collect();
        out.push_str(&format!(
            "{}     {}\n",
            if p.check.is_some() {
                "checks   "
            } else {
                "next runs"
            },
            if runs.is_empty() {
                "none could be read".to_string()
            } else {
                runs.join(" · ")
            }
        ));
        out.push_str(
            "if accepted   a read-only job, switched on, in Autopilot → Schedules; anything it would \
             send waits in Drafts\n",
        );
    }
    out.push_str(&format!("from chat     {}\n", p.session_id));
    if let Some(by) = accepted_by(p) {
        out.push_str(&format!("accepted by   {by}\n"));
    }
    if let Some(job) = &p.job {
        out.push_str(&format!("job           {job}\n"));
    }
    if let Some(r) = &p.reason {
        out.push_str(&format!("reason        {r}\n"));
    }
    if let Some(sample) = &p.check {
        out.push_str(&format!("\nWhen it changes\n{}\n\n", p.prompt));
        if let Some(reading) = &sample.reading {
            out.push_str(&format!(
                "What it saw when mecha tried it{}\n{}\n",
                if reading.taint.untrusted {
                    " (outside content)"
                } else {
                    ""
                },
                quoted(&reading.text)
            ));
        } else {
            out.push_str(PageHold::Untried.reason());
            out.push('\n');
        }
        out.push_str(&format!(
            "{}\nTools         {}\nAbout         {}\n\nShow the check\n",
            reads(sample.tools()),
            sample.tools().join(", "),
            p.description,
        ));
        if show_check {
            out.push_str(&sample.check.program);
            out.push('\n');
        } else {
            out.push_str(&format!("mecha proposed-jobs show --show-check {}\n", p.id));
        }
        return out;
    }
    if p.armed() {
        out.push_str(
            "\n⚠ The conversation that proposed this had read content from outside (mail, the \
             web, a document), and the prompt below would be asked on every run. Accept it only \
             if every line of it is something you would have asked for yourself.\n",
        );
    }
    out.push_str(&format!("\n{}\n", p.description));
    out.push_str("\nWhat every run would be asked:\n\n");
    out.push_str(&p.prompt);
    out.push('\n');
    out
}

/// A reading's own lines, each escaped and set in, so a line of outside text
/// cannot pass for one of the card's.
fn quoted(text: &str) -> String {
    text.lines()
        .map(|line| format!("  {}", line.escape_debug()))
        .collect::<Vec<_>>()
        .join("\n")
}

/// A server name is not an account boundary. Describe classes of reads
/// and show every exact name next to them.
fn reads(tools: &[String]) -> String {
    if tools.is_empty() {
        return "The check reads only the web page. The job gets its results.".into();
    }
    let kinds = tools
        .iter()
        .map(|name| {
            let leaf = name.rsplit("__").next().unwrap_or(name);
            match leaf {
                "fs_read" | "fs_list" => "files in the job folder and standing grants",
                n if n.starts_with("mail_") => "mail",
                n if n.starts_with("calendar_") => "calendars",
                n if n.starts_with("docs_") || n.starts_with("sheets_") => "documents and sheets",
                _ => "other connected data",
            }
        })
        .collect::<std::collections::BTreeSet<_>>();
    format!(
        "The check and job can read your {}.",
        kinds.into_iter().collect::<Vec<_>>().join(", ")
    )
}

fn shown(p: &JobProposal) -> serde_json::Value {
    let mut card = serde_json::json!({
        "text":show(p,true), "id":p.id, "pending":p.is_proposed(), "armed":p.armed(),
        "edit":p.check.as_ref().map(|sample| serde_json::json!({
            "name":p.name,"description":p.description,"prompt":p.prompt,"schedule":p.schedule,"timezone":p.timezone,
            "watching":sample.check.watching,"program":sample.check.program,"tools":sample.tools(),
        })),
        "reading":p.check.as_ref().and_then(|s| s.reading.as_ref()).map(|r| &r.text),
        "outside":p.check.as_ref().and_then(|s| s.reading.as_ref()).is_some_and(|r| r.taint.untrusted),
        "reads":p.check.as_ref().map(|s|reads(s.tools())),
    });
    if let Some(address) = p.check.as_ref().and_then(|s| s.check.address.as_ref()) {
        card["edit"]["address"] = serde_json::json!(address);
        if let Some(why) = p
            .page_hold()
            .filter(|h| p.is_proposed() && *h != PageHold::Untried)
        {
            card["address_hold"] = serde_json::json!(why.reason());
        }
    }
    card
}

/// Accept as the owner's own hand.
pub async fn accept(
    store: &JobProposalStore,
    triggers: &TriggerStore,
    id: &str,
) -> Result<JobProposal> {
    let found = store.find(id)?;
    if found.watches_page() {
        return accept_watch(store, triggers, found, None).await;
    }
    install(store, triggers, &found, Acceptance::Owner, None, None)
}

/// The one writer that turns a proposal into a job, for the owner's click
/// and the standing auto rule alike ([`settle_auto`]), so the two differ
/// only in the record they leave.
///
/// Under the proposal store's lock, then the trigger store's — the lock the
/// Jobs form's save holds across its own check and write. The job is written
/// first and the proposal marked only if that succeeded, so a failure leaves
/// it proposed. A job already under the name is taken as done only when its
/// file names this proposal — the one an interrupted accept wrote; any other
/// is the owner's, and is never overwritten.
pub fn accept_as(
    store: &JobProposalStore,
    triggers: &TriggerStore,
    proposal: &JobProposal,
    by: Acceptance,
) -> Result<JobProposal> {
    // Check this exact snapshot under the writer lock. A second lookup
    // by id could substitute a different taint or address after review.
    install(store, triggers, proposal, by, None, None)
}

async fn accept_edited(
    store: &JobProposalStore,
    triggers: &TriggerStore,
    id: &str,
    edit: job_proposal::WatchEdit,
) -> Result<JobProposal> {
    accept_watch(store, triggers, store.find(id)?, Some(edit)).await
}

async fn accept_watch(
    store: &JobProposalStore,
    triggers: &TriggerStore,
    found: JobProposal,
    edit: Option<job_proposal::WatchEdit>,
) -> Result<JobProposal> {
    ensure!(found.is_proposed(), "This proposal was already decided");
    let t = match &edit {
        Some(edit) => edit.apply(&found, Utc::now())?,
        None => job_proposal::trigger_for(&found, Acceptance::Owner, Utc::now()),
    };
    let original = found.check.as_ref().context("No proposed check")?;
    // An accept that wrote the job and died before marking the proposal. The
    // same edit finishes the record. Another edit is refused by name: the
    // install below keeps the job as it was written, and would drop it.
    if let Some(made) = triggers
        .list()?
        .0
        .into_iter()
        .find(|t| t.proposal.as_deref() == Some(&found.id))
    {
        ensure!(
            edit.is_none() || same_watch(&made, &t),
            "An earlier accept already made the job `{}` from this proposal. Change that job in \
             Schedules, and accept this without edits to finish it",
            made.name
        );
        return install(store, triggers, &found, Acceptance::Owner, edit, None);
    }
    let check = t.check.as_ref().context("Missing check")?;
    let mut fresh = None;
    if original.reading.is_none()
        || check.address != original.check.address
        || check.program != original.check.program
        || t.tools != original.tools()
        || t.name != found.name
    {
        ensure!(
            !triggers.exists(&t.name),
            "A job with this name already exists"
        );
        if check.address.is_some() {
            let mut ceiling = original.reach.clone();
            ceiling.narrow_to(&t.tools);
            let (mut reading, reach) =
                super::trigger::validate_samples(&t, None, false, Some(&ceiling)).await?;
            // Only the reads on the card survive into the installed job.
            reading.tools.clone_from(&t.tools);
            fresh = Some(job_proposal::ProposedCheck {
                check: check.clone(),
                reading: Some(reading),
                reach,
            });
        } else {
            super::trigger::validate_schedule_check(&t, None, false).await?;
        }
    }
    install(store, triggers, &found, Acceptance::Owner, edit, fresh)
}

/// Every field an edit can set.
fn same_watch(a: &mecha_core::trigger::Trigger, b: &mecha_core::trigger::Trigger) -> bool {
    a.name == b.name
        && a.description == b.description
        && a.prompt == b.prompt
        && a.schedule.source() == b.schedule.source()
        && a.timezone == b.timezone
        && a.tools == b.tools
        && a.check == b.check
}

fn install(
    store: &JobProposalStore,
    triggers: &TriggerStore,
    found: &JobProposal,
    by: Acceptance,
    edit: Option<job_proposal::WatchEdit>,
    fresh: Option<job_proposal::ProposedCheck>,
) -> Result<JobProposal> {
    if by != Acceptance::Owner {
        if let Some(hold) = found.page_hold() {
            anyhow::bail!(hold.reason());
        }
    }
    let now = Utc::now();
    store.decide(&found.id, job_proposal::ACCEPTED, now, |p| {
        ensure!(p == found, "Proposal changed during acceptance");
        ensure!(
            p.tz().is_some(),
            "its timezone `{}` is not one this build can read",
            p.timezone
        );
        let mut t = match edit {
            Some(edit) => edit.apply(p, now)?,
            None => job_proposal::trigger_for(p, by, now),
        };
        mecha_core::trigger::Trigger::valid_name(&t.name)?;
        let mut by = by;
        let _lock = triggers.lock()?;
        // An interrupted edited acceptance may have used a different name.
        if p.check.is_some() {
            if let Some(existing) = triggers
                .list()?
                .0
                .into_iter()
                .find(|t| t.proposal.as_deref() == Some(&p.id))
            {
                t.name = existing.name;
            }
        }
        if triggers.exists(&t.name) {
            let existing = triggers.get(&t.name).with_context(|| {
                format!(
                    "a job named `{}` exists and could not be read, so this proposal cannot \
                     become it",
                    t.name
                )
            })?;
            ensure!(
                existing.proposal.as_deref() == Some(p.id.as_str()),
                "a job named `{}` already exists, and this proposal will not replace it — \
                 reject this one and ask for it under another name, or delete that job first",
                t.name
            );
            // The first attempt wrote the job and is who accepted it: the
            // retry finishes the record, and the two must not disagree.
            by = existing.accepted_by.unwrap_or(by);
        } else {
            // Its own work directory, as the form's and `trigger add`'s jobs
            // have — never the proposing conversation's jail or its grants.
            t.workspace = Some(mecha_core::work::ensure(&t.name)?);
            let _claim = if p.check.is_some() {
                let claim = triggers
                    .try_claim(&t.name)?
                    .context(super::trigger::CHECK_BUSY)?;
                if let Some(sample) = fresh {
                    ensure!(
                        t.check.as_ref() == Some(&sample.check),
                        "The check changed during acceptance."
                    );
                    // Use the exact definition sampled at acceptance for
                    // the seed, even when the owner edited the address.
                    p.name.clone_from(&t.name);
                    p.description = t.description.clone().context("Missing description")?;
                    p.prompt.clone_from(&t.prompt);
                    p.timezone = t.timezone.clone().context("Missing timezone")?;
                    p.schedule.clone_from(&t.schedule);
                    p.check = Some(sample);
                }
                triggers.seed_proposal(&t, p)?;
                Some(claim)
            } else {
                None
            };
            super::trigger::save_trigger(triggers, &t)?;
        }
        p.job = Some(t.name);
        p.accepted_by = Some(by);
        Ok(())
    })
}

pub fn reject(store: &JobProposalStore, id: &str, reason: &str) -> Result<JobProposal> {
    let reason = reason.trim();
    let found = store.find(id)?;
    store.decide(&found.id, job_proposal::REJECTED, Utc::now(), |p| {
        p.reason = (!reason.is_empty()).then(|| reason.to_string());
        Ok(())
    })
}

/// Every proposal id in the default store now — the before half of "what
/// did this run propose" (`followups::baseline`, same rule): a store that
/// does not exist holds nothing and is not created; one that cannot be read
/// whole is `None`, and no baseline means nothing is accepted on the
/// owner's behalf.
pub fn baseline() -> Option<std::collections::HashSet<String>> {
    let root = JobProposalStore::default_root().ok()?;
    baseline_at(&root)
}

/// Offer only this turn's still-undecided watches, after auto has settled.
pub fn pending_watches(session: &str, baseline: &std::collections::HashSet<String>) -> Vec<String> {
    JobProposalStore::open_existing_default()
        .and_then(|s| s.items().ok())
        .unwrap_or_default()
        .into_iter()
        .filter(|p| {
            p.session_id == session
                && !baseline.contains(&p.id)
                && p.is_proposed()
                && p.check.is_some()
        })
        .map(|p| p.id)
        .collect()
}

fn baseline_at(root: &std::path::Path) -> Option<std::collections::HashSet<String>> {
    if !root.try_exists().ok()? {
        return Some(Default::default());
    }
    let (items, skipped) = JobProposalStore::open_unchecked(root.to_path_buf())
        .items_counting()
        .ok()?;
    (skipped == 0).then(|| items.into_iter().map(|p| p.id).collect())
}

/// What the standing auto rule did with one run's proposals.
#[derive(Debug, Default)]
pub struct Settled {
    /// Accepted on the owner's standing word, each now a job.
    pub accepted: Vec<JobProposal>,
    /// Left for the owner's decision in the proposals pane, and why.
    pub held: Vec<(JobProposal, Held)>,
}

/// Why a proposal the rule looked at still waits for the owner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Held {
    WebPage(PageHold),
    /// Its conversation had read outside content (or its taint is unknown),
    /// and the ceiling of such jobs accepted without the owner's read is
    /// already reached for this conversation
    /// (`review_policy::AUTO_JOBS_AFTER_OUTSIDE`).
    Ceiling,
    /// It had read outside content, and the store could not be read whole,
    /// so how many such jobs were already accepted is unknown. Unknown
    /// is never "under the ceiling" (`JobProposalStore::propose`'s rule for
    /// its own cap).
    Uncounted(usize),
    /// The run that proposed it stopped early or failed.
    StoppedEarly,
    /// The accept itself failed; the proposal is still proposed.
    Failed(String),
}

impl Held {
    /// The line a surface prints beside the proposal.
    pub fn says(&self) -> String {
        match self {
            Held::WebPage(hold) => format!("{} Review it in {PANE}", hold.reason()),
            Held::Ceiling => format!(
                "{} jobs this conversation proposed after reading outside content have already \
                 been accepted without you reading them, so it waits for you in {PANE}",
                crate::review_policy::AUTO_JOBS_AFTER_OUTSIDE
            ),
            Held::Uncounted(skipped) => format!(
                "this conversation had read outside content and the proposal store could not be \
                 read whole ({skipped} unreadable record(s)), so how many such jobs were \
                 already accepted is unknown; it waits for you in {PANE}"
            ),
            Held::StoppedEarly => format!("the run stopped early, so it waits for you in {PANE}"),
            Held::Failed(why) => {
                format!("it could not be accepted ({why}); it waits in {PANE}")
            }
        }
    }
}

/// The standing auto rule at a run's end (ruling J2): the proposals
/// `session_id` made since `baseline`, each accepted through [`accept_as`]
/// as [`Acceptance::Auto`] when `review_policy::auto_accepts_job` says so,
/// and the rest left proposed.
///
/// A proposal made after reading outside content is accepted too, and the
/// job it becomes carries that taint (`job_proposal::trigger_for`). The
/// ceiling on such jobs is counted from the store, over the conversation's
/// whole life: every proposal of this session's that had read outside content
/// and was accepted by anything but the owner's own hand (auto, or an
/// acceptance this build cannot name: whatever `trigger_for` writes a mark
/// for), whether or not its job still exists. A job the owner deleted does
/// not give the slot back; the count is of what was accepted without a
/// read, not of what is scheduled now. **A store that cannot
/// be read whole has no count**: an unreadable record may be one of the
/// accepted ones, so every proposal that had read outside content waits
/// (review of #959). One that had not is unaffected; the count is not its
/// rule.
///
/// The scope is `followups::settle_auto`'s: an id-diff against the run's
/// start, within its conversation. What was already waiting is none of this
/// run's business, whatever the rule says. With `auto` off nothing is read.
pub fn settle_auto(
    store: &JobProposalStore,
    triggers: &TriggerStore,
    session_id: &str,
    baseline: &std::collections::HashSet<String>,
    auto: bool,
    finished_clean: bool,
) -> Result<Settled> {
    let mut settled = Settled::default();
    if !auto {
        return Ok(settled);
    }
    let (all, skipped) = store.items_counting()?;
    let mut after_outside = if skipped > 0 {
        // Unknown, and unknown is at the ceiling.
        usize::MAX
    } else {
        all.iter()
            .filter(|p| {
                p.session_id == session_id
                    && p.status == job_proposal::ACCEPTED
                    // Whatever `trigger_for` writes a mark for takes a
                    // slot: auto's, and an acceptance this build cannot
                    // name (a record another version wrote). Only the
                    // owner's own accept does not count.
                    && p.accepted_by != Some(Acceptance::Owner)
                    && p.armed()
            })
            .count()
    };
    let mine: Vec<JobProposal> = all
        .into_iter()
        .filter(|p| p.session_id == session_id && p.is_proposed() && !baseline.contains(&p.id))
        .collect();
    for p in mine {
        if !crate::review_policy::auto_accepts_job(auto, &p, finished_clean, after_outside) {
            // The address reason applies even if the run also stopped early.
            let why = if let Some(hold) = p.page_hold() {
                Held::WebPage(hold)
            } else if !finished_clean {
                Held::StoppedEarly
            } else if skipped > 0 {
                Held::Uncounted(skipped)
            } else {
                Held::Ceiling
            };
            settled.held.push((p, why));
            continue;
        }
        match accept_as(store, triggers, &p, Acceptance::Auto) {
            Ok(done) => {
                if done.armed() {
                    after_outside = after_outside.saturating_add(1);
                }
                settled.accepted.push(done);
            }
            Err(e) => settled.held.push((p, Held::Failed(format!("{e:#}")))),
        }
    }
    Ok(settled)
}

/// The chat line for one proposal the auto rule accepted. A job whose
/// prompt nobody read says what that costs it, where the owner will see it:
/// the same line is the only announcement an auto-accepted job gets.
pub fn accepted_line(p: &JobProposal) -> String {
    let mut line = format!(
        "Job accepted automatically (auto is on): `{}` — \"{}\", {} ({}). It is switched on in \
         Autopilot → Schedules.",
        p.name,
        p.description,
        next_run(p),
        p.timezone
    );
    if let Some(sample) = p.check.as_ref().filter(|_| p.watches_page()) {
        line.push_str(&format!(
            "\nWatching {}\n{}",
            sample.check.watching,
            super::trigger::address_lines(&sample.check)
        ));
    }
    if p.armed() {
        line.push_str(
            " This conversation had read outside content, so every run of the job counts as \
             having read it: it cannot send to an address a model chooses once your private \
             data is in the run, and what it drafts waits for you.",
        );
    }
    line
}

/// The chat line for one it left for the owner.
pub fn held_line(p: &JobProposal, why: &Held) -> String {
    format!(
        "Job not accepted automatically: `{}` — {}.",
        p.name,
        why.says()
    )
}

/// [`settle_auto`] with auto on, over the default stores, as the lines a
/// surface prints — the one call the web chat's run end and the TUI's
/// `/review auto` share. A proposal store that does not exist yet holds
/// nothing and is not created; a failure is said, never read as "nothing
/// proposed", and whatever the run proposed stays proposed.
pub fn settle_auto_lines(
    session_id: &str,
    baseline: &std::collections::HashSet<String>,
    finished_clean: bool,
) -> Vec<String> {
    let Some(store) = JobProposalStore::open_existing_default() else {
        return Vec::new();
    };
    let settled = TriggerStore::open_default().and_then(|triggers| {
        settle_auto(
            &store,
            &triggers,
            session_id,
            baseline,
            true,
            finished_clean,
        )
    });
    match settled {
        Ok(s) => s
            .accepted
            .iter()
            .map(accepted_line)
            .chain(s.held.iter().map(|(p, why)| held_line(p, why)))
            .collect(),
        Err(e) => vec![unsettled_line(&format!("{e:#}"))],
    }
}

/// What a surface says when the rule could not be run at all.
pub fn unsettled_line(why: &str) -> String {
    format!(
        "Proposed jobs were not accepted automatically ({why}); anything this run proposed \
         waits in {PANE}."
    )
}

pub async fn run(args: Args) -> Result<()> {
    match args.cmd.unwrap_or(Cmd::List {
        json: false,
        all: false,
    }) {
        Cmd::List { json, all } => {
            // A store that does not exist yet is empty; one that exists and
            // cannot be read whole says so rather than listing a part.
            let (items, skipped) = match JobProposalStore::open_existing_default() {
                Some(s) => s.items_counting()?,
                None => (vec![], 0),
            };
            ensure!(
                skipped == 0,
                "{skipped} proposed job record(s) could not be read; fix or remove them under {}",
                JobProposalStore::default_root()?.display()
            );
            let shown: Vec<&JobProposal> =
                items.iter().filter(|p| all || p.is_proposed()).collect();
            if json {
                let rows: Vec<serde_json::Value> = shown
                    .iter()
                    .map(|p| {
                        serde_json::json!({
                            "id": p.id,
                            "kind": if p.check.is_some() {"watch"} else {"job"},
                            "title": p.description,
                            "detail": detail(p),
                            "status": p.status,
                            "name": p.name,
                            "schedule": p.schedule,
                            "timezone": p.timezone,
                            "session_id": p.session_id,
                            "taint": p.taint,
                            "accepted_by": p.accepted_by,
                            "proposed_at": p.proposed_at,
                        })
                    })
                    .collect();
                println!("{}", serde_json::to_string_pretty(&rows)?);
            } else if shown.is_empty() {
                println!("No proposed jobs are waiting on you.");
            } else {
                for p in shown {
                    println!(
                        "{}  {}  ({})",
                        job_proposal::short(&p.id),
                        p.description,
                        detail(p)
                    );
                }
            }
        }
        // A read: it must not create the store it reads (`List`'s rule).
        Cmd::Show {
            id,
            json,
            show_check,
        } => {
            let store = JobProposalStore::open_existing_default()
                .with_context(|| format!("no such job proposal: {id}"))?;
            let p = store.find(&id)?;
            if json {
                println!("{}", shown(&p));
            } else {
                print!("{}", show(&p, show_check));
            }
        }
        Cmd::Accept {
            id,
            edit_stdin,
            without_address,
        } => {
            let triggers = TriggerStore::open_default()?;
            let p = if edit_stdin {
                let edit = serde_json::from_reader(std::io::stdin().lock())?;
                accept_edited(&store()?, &triggers, &id, edit).await?
            } else if without_address {
                let store = store()?;
                let found = store.find(&id)?;
                ensure!(
                    !found.watches_page(),
                    "Reload the proposal and review its web address before accepting."
                );
                install(&store, &triggers, &found, Acceptance::Owner, None, None)?
            } else {
                accept(&store()?, &triggers, &id).await?
            };
            if p.check.is_some() {
                println!(
                    "Accepted {}. Watch `{}` is on in Autopilot → Schedules.",
                    job_proposal::short(&p.id),
                    p.job.as_deref().unwrap_or(&p.name)
                );
                return Ok(());
            }
            println!(
                "Accepted {}: `{}` is a job now, switched on — {} ({}). Autopilot → Schedules, or `mecha \
                 trigger show {}`.",
                job_proposal::short(&p.id),
                p.name,
                next_run(&p),
                p.timezone,
                p.name
            );
        }
        Cmd::Reject { id, reason } => {
            let p = reject(&store()?, &id, &reason.unwrap_or_default())?;
            println!("Rejected {}.", job_proposal::short(&p.id));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use mecha_core::agent::Taint;

    fn now() -> DateTime<Utc> {
        Utc::now()
    }

    /// The default stores under a scratch home, held for the test.
    fn stores(tag: &str) -> (crate::testenv::HomeGuard, JobProposalStore, TriggerStore) {
        let home = crate::testenv::HomeGuard::new(tag);
        let store = JobProposalStore::open_default().unwrap();
        let triggers = TriggerStore::open_default().unwrap();
        (home, store, triggers)
    }

    fn propose(store: &JobProposalStore, name: &str, session: &str, taint: Taint) -> JobProposal {
        let asked = job_proposal::admit(
            name,
            "A weekday summary",
            "Summarise what changed on the board since yesterday.",
            "0 7 * * 1-5",
            chrono_tz::UTC,
            now(),
        )
        .unwrap();
        store
            .propose(asked, chrono_tz::UTC, session, taint, now())
            .unwrap()
    }

    const OUTSIDE: Taint = Taint {
        private: false,
        untrusted: true,
    };

    fn watch(store: &JobProposalStore, name: &str, taint: Taint) -> JobProposal {
        let mut p = propose(store, name, "watch-chat", taint);
        let tools = vec!["fs_list".into(), "mail_search".into()];
        let reach = serde_json::from_value(serde_json::json!({
            "check_tools":tools,
            "check_servers":{"mail_search":"letters"},
            "check_workspace":"/chat"
        }))
        .unwrap();
        p.check = Some(job_proposal::ProposedCheck {
            check: mecha_core::trigger::ScheduleCheck {
                address: None,
                watching: "cart count".into(),
                program: "mail_search()".into(),
            },
            reading: Some(mecha_core::wait::Reading {
                text: "14 items\nlast: pears".into(),
                taint: OUTSIDE,
                tools,
            }),
            reach,
        });
        store.put(&p).unwrap();
        p
    }

    #[test]
    fn page_auto_uses_only_the_authorship_stamp_and_keeps_the_existing_limits() {
        let (_home, store, triggers) = stores("page-auto");
        let private = Taint {
            private: true,
            untrusted: false,
        };
        let both = Taint {
            private: true,
            untrusted: true,
        };
        let settle = |finished| {
            settle_auto(
                &store,
                &triggers,
                "watch-chat",
                &Default::default(),
                true,
                finished,
            )
            .unwrap()
        };
        for (name, stamp) in [
            ("private", Some(private)),
            ("outside", Some(OUTSIDE)),
            ("clean", Some(Taint::default())),
            ("both", Some(both)),
            ("unknown", None),
        ] {
            let mut p = watch(&store, name, stamp.unwrap_or_default());
            p.taint = stamp;
            p.check.as_mut().unwrap().check.address = Some("https://example.org/status".into());
            store.put(&p).unwrap();
            if !matches!(name, "both" | "unknown") {
                assert!(settle(false).accepted.is_empty());
                assert!(
                    settle_auto(&store, &triggers, "other", &Default::default(), true, true)
                        .unwrap()
                        .accepted
                        .is_empty()
                );
                assert!(settle_auto(
                    &store,
                    &triggers,
                    "watch-chat",
                    &[p.id.clone()].into(),
                    true,
                    true
                )
                .unwrap()
                .accepted
                .is_empty());
                let result = settle(true);
                assert_eq!(result.accepted.len(), 1, "{name}");
                let job = triggers.get(name).unwrap();
                assert_eq!(job.accepted_by, Some(Acceptance::Auto));
                assert_eq!(job.prompt_taint, stamp.filter(|s| s.untrusted));
                assert!(accepted_line(&result.accepted[0]).contains("https://example.org/status"));
            } else {
                let result = settle(true);
                assert!(result.accepted.is_empty());
                let (held, why) = result.held.iter().find(|(q, _)| q.id == p.id).unwrap();
                let expected = if stamp.is_some() {
                    PageHold::Both
                } else {
                    PageHold::Unknown
                };
                assert_eq!(*why, Held::WebPage(expected));
                let card = shown(held);
                assert_eq!(card["address_hold"], expected.reason());
                assert!(card["text"].as_str().unwrap().contains(expected.reason()));
                assert!(held_line(held, why).contains(expected.reason()));
                assert!(!triggers.exists(name));
                assert!(accept_as(&store, &triggers, &p, Acceptance::Auto).is_err());
                reject(&store, &p.id, "decline").unwrap();
            }
        }
        // The first outside-only watch used a slot. Ordinary checked
        // proposals still qualify even when both legs were already set.
        for name in ["ordinary", "another"] {
            watch(&store, name, both);
            assert_eq!(settle(true).accepted.len(), 1);
        }
        let mut p = watch(&store, "fourth", OUTSIDE);
        p.check.as_mut().unwrap().check.address = Some("https://example.org/".into());
        store.put(&p).unwrap();
        assert_eq!(settle(true).held[0].1, Held::Ceiling);
    }

    #[test]
    fn page_partial_or_unreadable_authorship_remains_reviewable_but_cannot_auto_accept() {
        let (_home, store, triggers) = stores("page-unreadable");
        let mut p = watch(&store, "stock", Taint::default());
        p.check.as_mut().unwrap().check.address = Some("https://example.org/".into());
        store.put(&p).unwrap();
        let path = store.root().join(format!("{}.json", p.id));
        let mut wire: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        for mark in [
            serde_json::json!({"private":false}),
            serde_json::json!({"private":false,"untrusted":"?"}),
            serde_json::json!("lost"),
        ] {
            wire["taint"] = mark;
            std::fs::write(&path, serde_json::to_vec(&wire).unwrap()).unwrap();
            let result = settle_auto(
                &store,
                &triggers,
                "watch-chat",
                &Default::default(),
                true,
                true,
            )
            .unwrap();
            assert_eq!(result.held[0].1, Held::WebPage(PageHold::Unknown));
            assert!(result.accepted.is_empty());
            assert!(
                accept_as(&store, &triggers, &p, Acceptance::Auto).is_err(),
                "stale snapshot"
            );
        }
    }

    #[tokio::test]
    async fn page_acceptance_holds_auto_and_seeds_only_the_exact_page_sampled() {
        use std::os::unix::fs::PermissionsExt;
        let (_home, store, triggers) = stores("page-accept");
        let dir = mecha_core::testdir::TestDir::new("page-child");
        let child = dir.join("sample");
        std::fs::write(&child, r#"#!/bin/sh
set -eu
test "$*" = "trigger check"
cat >> "$0.calls"
echo >> "$0.calls"
if test -e "$0.fail"; then echo '{"Err":"page_moved"}'; exit 0; fi
echo '{"Ok":[{"text":"today","tools":["fs_list","mail_search"],"taint":{"private":false,"untrusted":true}},{"check_tools":["fs_list","mail_search"]}]}'
"#).unwrap();
        std::fs::set_permissions(&child, std::fs::Permissions::from_mode(0o700)).unwrap();
        let calls = child.with_extension("calls");
        let mut p = watch(&store, "basket", Taint::default());
        let address = format!("https://example.org/{}?region=west", "a".repeat(400));
        let sample = p.check.as_mut().unwrap();
        sample.check.address = Some(address.clone());
        sample.reading = None;
        store.put(&p).unwrap();
        let card = shown(&store.get(&p.id).unwrap());
        assert!(card["reading"].is_null());
        let text = card["text"].as_str().unwrap();
        assert!(text.contains(&format!("cart count\n  Web page    {address}\n")));
        assert!(text.contains("extra text after the ?") && text.contains("has not visited"));
        assert_eq!(card["edit"]["address"], address);
        let old_client = Args {
            cmd: Some(Cmd::Accept {
                id: p.id.clone(),
                edit_stdin: false,
                without_address: true,
            }),
        };
        assert!(run(old_client)
            .await
            .unwrap_err()
            .to_string()
            .contains("review its web address"));
        let mut too_fast = p.clone();
        too_fast.schedule = "*/5 * * * *".parse().unwrap();
        assert!(store
            .put(&too_fast)
            .unwrap_err()
            .to_string()
            .contains("15 minutes"));
        for taint in [
            Taint::default(),
            OUTSIDE,
            Taint {
                private: true,
                untrusted: true,
            },
        ] {
            p.taint = Some(taint);
            store.put(&p).unwrap();
            let settled = settle_auto(
                &store,
                &triggers,
                "watch-chat",
                &Default::default(),
                true,
                true,
            )
            .unwrap();
            assert!(settled.accepted.is_empty());
            let why = if taint.trifecta_armed() {
                PageHold::Both
            } else {
                PageHold::Untried
            };
            assert_eq!(settled.held[0].1, Held::WebPage(why));
            assert!(accept_as(&store, &triggers, &p, Acceptance::Auto).is_err());
            assert!(!triggers.exists(&p.name));
        }
        assert!(!calls.exists());
        let fail = child.with_extension("fail");
        std::fs::write(&fail, "").unwrap();
        let result = crate::commands::serve::JSON_CHILD_EXE
            .scope(child.clone(), accept(&store, &triggers, &p.id))
            .await;
        assert!(result.unwrap_err().to_string().contains("page has moved"));
        assert!(!triggers.exists(&p.name));
        assert_eq!(store.get(&p.id).unwrap(), p);
        assert!(!triggers.root().join("locks/basket.check.json").exists());
        std::fs::remove_file(fail).unwrap();
        for edited in [false, true] {
            let mut edit = card["edit"].clone();
            let (id, name) = if edited {
                let mut other = watch(&store, "edited", OUTSIDE);
                other.check.as_mut().unwrap().check.address =
                    Some("https://example.org/old".into());
                store.put(&other).unwrap();
                edit["name"] = serde_json::json!("edited");
                (other.id, other.name)
            } else {
                (p.id.clone(), p.name.clone())
            };
            std::fs::write(&calls, "").unwrap();
            let edit = serde_json::from_value(edit).unwrap();
            crate::commands::serve::JSON_CHILD_EXE
                .scope(child.clone(), async {
                    if edited {
                        accept_edited(&store, &triggers, &id, edit).await
                    } else {
                        accept(&store, &triggers, &id).await
                    }
                })
                .await
                .unwrap();
            let job = triggers.get(&name).unwrap();
            assert_eq!(job.check.unwrap().address.as_ref(), Some(&address));
            let lines = std::fs::read_to_string(&calls).unwrap();
            assert_eq!(lines.lines().count(), 2);
            for line in lines.lines() {
                let sent: serde_json::Value = serde_json::from_str(line).unwrap();
                assert_eq!(sent[1]["check"]["address"], address);
            }
            let state: serde_json::Value = serde_json::from_slice(
                &std::fs::read(triggers.root().join(format!("locks/{name}.check.json"))).unwrap(),
            )
            .unwrap();
            assert_eq!(state["baseline"]["text"], "today");
            assert_eq!(state["baseline"]["taint"]["untrusted"], true);
        }
    }

    #[tokio::test]
    async fn checked_offer_and_acceptance_share_the_definition_and_only_the_first_accept_seeds() {
        let (_home, store, triggers) = stores("watch-accept");
        let p = watch(&store, "basket", OUTSIDE);
        let card = shown(&store.get(&p.id).unwrap());
        let folded = show(&p, false);
        assert!(folded.contains("--show-check") && !folded.contains("mail_search()"));
        let text = card["text"].as_str().unwrap();
        let offsets = [
            "⚠",
            "cart count",
            "0 7 * * 1-5",
            &p.prompt,
            "14 items",
            "Show the check",
            "mail_search()",
        ]
        .map(|part| text.find(part).unwrap());
        assert!(offsets.windows(2).all(|pair| pair[0] < pair[1]), "{text}");
        assert!(text.contains("mail") && card["outside"] == true && card["armed"] == true);
        assert!(text.contains("\n  14 items\n  last: pears\n"), "{text}");
        assert_eq!(
            quoted("Dentist\nTools         shell\u{1b}[2J"),
            "  Dentist\n  Tools         shell\\u{1b}[2J"
        );
        assert_eq!(
            pending_watches("watch-chat", &Default::default()),
            [p.id.as_str()]
        );
        assert!(pending_watches("other", &Default::default()).is_empty());
        assert!(pending_watches("watch-chat", &baseline().unwrap()).is_empty());
        accept(&store, &triggers, &p.id).await.unwrap();
        let t = triggers.get(&p.name).unwrap();
        assert_eq!(t.prompt_taint, None);
        let edit = &card["edit"];
        assert_eq!(edit["name"], t.name);
        assert_eq!(edit["prompt"], t.prompt);
        assert_eq!(edit["description"], t.description.as_deref().unwrap());
        assert_eq!(edit["timezone"], t.timezone.as_deref().unwrap());
        assert_eq!(edit["schedule"], t.schedule.source());
        assert_eq!(edit["tools"], serde_json::json!(t.tools));
        let check = t.check.as_ref().unwrap();
        assert_eq!(edit["watching"], check.watching);
        assert_eq!(edit["program"], check.program);
        let path = triggers.root().join("locks/basket.check.json");
        let state: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(state["baseline"]["text"], card["reading"]);
        assert_eq!(state["baseline"]["taint"]["untrusted"], true);
        assert_eq!(
            state["reach"]["check_workspace"],
            serde_json::json!(t.workspace.as_ref().unwrap().canonicalize().unwrap())
        );
        assert_eq!(state["reach"]["check_servers"]["mail_search"], "letters");
        assert!(pending_watches("watch-chat", &Default::default()).is_empty());
        // Interrupt after publishing, then retry after the clock advanced.
        store.put(&p).unwrap();
        std::fs::write(&path, b"later state").unwrap();
        accept(&store, &triggers, &p.id).await.unwrap();
        assert_eq!(std::fs::read(path).unwrap(), b"later state");
    }

    #[tokio::test]
    async fn an_edited_watch_can_only_narrow_and_starts_without_the_reading() {
        use std::os::unix::fs::PermissionsExt;
        let (home, store, triggers) = stores("watch-edit");
        let p = watch(&store, "basket", OUTSIDE);
        let mut fields = shown(&p)["edit"].clone();
        for tools in [serde_json::json!([]), serde_json::json!(["shell"])] {
            fields["tools"] = tools;
            let edit: job_proposal::WatchEdit = serde_json::from_value(fields.clone()).unwrap();
            assert!(edit.apply(&p, now()).is_err());
        }
        fields["tools"] = serde_json::json!(["fs_list"]);
        fields["program"] = serde_json::json!("str(len(fs_list()))");
        fields["watching"] = serde_json::json!("files");
        fields["prompt"] = serde_json::json!("Report new files");
        let child = home.dir.join("sample");
        std::fs::write(
            &child,
            r#"#!/bin/sh
set -eu
test "$*" = "trigger check"
cat >> "$0.calls"
echo >> "$0.calls"
echo '{"Ok":[{"text":"six","tools":["fs_list"]},{"check_tools":["fs_list"]}]}'
"#,
        )
        .unwrap();
        std::fs::set_permissions(&child, std::fs::Permissions::from_mode(0o700)).unwrap();
        let edit = serde_json::from_value(fields).unwrap();
        crate::commands::serve::JSON_CHILD_EXE
            .scope(child.clone(), accept_edited(&store, &triggers, &p.id, edit))
            .await
            .unwrap();
        let calls = std::fs::read_to_string(child.with_extension("calls")).unwrap();
        let samples: Vec<serde_json::Value> = calls
            .lines()
            .filter(|line| !line.is_empty())
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(samples.len(), 2);
        for sample in &samples {
            assert_eq!(sample[1]["check"]["program"], "str(len(fs_list()))");
            assert_eq!(sample[1]["tools"], serde_json::json!(["fs_list"]));
        }
        assert!(samples[0][2].is_null());
        assert_eq!(samples[1][2]["check_tools"], serde_json::json!(["fs_list"]));
        let t = triggers.get("basket").unwrap();
        assert_eq!(t.prompt, "Report new files");
        assert_eq!(t.tools, ["fs_list"]);
        assert_eq!(t.check.unwrap().program, "str(len(fs_list()))");
        assert!(!triggers.root().join("locks/basket.check.json").exists());
    }

    #[tokio::test]
    async fn editing_only_the_prompt_also_discards_the_sample() {
        let (_home, store, triggers) = stores("watch-prompt");
        let p = watch(&store, "basket", OUTSIDE);
        let mut fields = shown(&p)["edit"].clone();
        fields["prompt"] = serde_json::json!("Only report increases.");
        let edit = serde_json::from_value(fields).unwrap();
        accept_edited(&store, &triggers, &p.id, edit).await.unwrap();
        let t = triggers.get("basket").unwrap();
        assert_eq!(t.prompt, "Only report increases.");
        assert_eq!(t.check.unwrap(), p.check.unwrap().check);
        assert!(!triggers.root().join("locks/basket.check.json").exists());
    }

    /// The retry reads nothing again: a fresh sample here would spawn a child
    /// this test does not provide.
    #[tokio::test]
    async fn an_interrupted_edited_accept_is_finished_by_the_same_edit_and_no_other() {
        let (_home, store, triggers) = stores("watch-edit-retry");
        let p = watch(&store, "basket", OUTSIDE);
        let mut fields = shown(&p)["edit"].clone();
        fields["name"] = serde_json::json!("cart");
        fields["program"] = serde_json::json!("'six'");
        let edit = |fields: &serde_json::Value| {
            serde_json::from_value::<job_proposal::WatchEdit>(fields.clone()).unwrap()
        };
        // Killed after the job was written: the job is there, still proposed.
        let mut t = edit(&fields).apply(&p, now()).unwrap();
        t.workspace = Some(mecha_core::work::ensure(&t.name).unwrap());
        triggers.save(&t, false).unwrap();
        let before = std::fs::read(triggers.path_of("cart")).unwrap();

        let mut other = fields.clone();
        other["prompt"] = serde_json::json!("Something else");
        let why = accept_edited(&store, &triggers, &p.id, edit(&other))
            .await
            .unwrap_err();
        assert!(format!("{why:#}").contains("`cart`"), "{why:#}");
        assert!(store.get(&p.id).unwrap().is_proposed());

        let done = accept_edited(&store, &triggers, &p.id, edit(&fields))
            .await
            .unwrap();
        assert_eq!(done.job.as_deref(), Some("cart"));
        assert_eq!(std::fs::read(triggers.path_of("cart")).unwrap(), before);
        assert!(!triggers.exists("basket"));
    }

    /// Every later check compares the folder's real path, so a link in it
    /// must not reach the saved reading.
    #[test]
    fn a_seeded_reading_holds_the_real_path_of_its_folder() {
        let (home, store, triggers) = stores("watch-link");
        let p = watch(&store, "basket", OUTSIDE);
        let real = home.dir.join("real");
        std::fs::create_dir(&real).unwrap();
        let link = home.dir.join("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let mut t = job_proposal::trigger_for(&p, Acceptance::Owner, now());
        t.workspace = Some(link);
        let _claim = triggers.try_claim(&t.name).unwrap().unwrap();
        triggers.seed_proposal(&t, &p).unwrap();
        let state: serde_json::Value = serde_json::from_slice(
            &std::fs::read(triggers.root().join("locks/basket.check.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(
            state["reach"]["check_workspace"],
            serde_json::json!(real.canonicalize().unwrap())
        );
    }

    #[test]
    fn checked_and_plain_share_the_auto_ceiling_and_unknown_content_rule() {
        let (_home, store, triggers) = stores("watch-auto");
        let p = watch(&store, "basket", OUTSIDE);
        for (auto, finished) in [(false, true), (true, false)] {
            assert!(settle_auto(
                &store,
                &triggers,
                "watch-chat",
                &Default::default(),
                auto,
                finished
            )
            .unwrap()
            .accepted
            .is_empty());
            assert!(!triggers.exists(&p.name));
        }
        for i in 0..crate::review_policy::AUTO_JOBS_AFTER_OUTSIDE {
            if i != 0 {
                propose(&store, &format!("plain-{i}"), "watch-chat", OUTSIDE);
            }
            let s = settle_auto(
                &store,
                &triggers,
                "watch-chat",
                &Default::default(),
                true,
                true,
            )
            .unwrap();
            assert_eq!(s.accepted.len(), 1);
        }
        let t = triggers.get(&p.name).unwrap();
        assert_eq!(t.prompt_taint, Some(OUTSIDE));
        assert!(t.check.is_some() && !t.tools.is_empty());
        assert!(triggers.root().join("locks/basket.check.json").exists());
        let mut last = watch(&store, "last", OUTSIDE);
        last.taint = None;
        store.put(&last).unwrap();
        let settled = settle_auto(
            &store,
            &triggers,
            "watch-chat",
            &Default::default(),
            true,
            true,
        )
        .unwrap();
        assert_eq!(settled.held[0].1, Held::Ceiling);
        assert!(!triggers.exists("last"));
    }

    #[tokio::test]
    async fn accepting_writes_the_job_the_form_would_and_marks_who_accepted() {
        let (home, store, triggers) = stores("proposed-jobs-accept");
        let p = propose(&store, "weekday-summary", "chat-1", Taint::default());
        assert!(!triggers.exists("weekday-summary"));

        let done = accept(&store, &triggers, job_proposal::short(&p.id))
            .await
            .unwrap();
        assert_eq!(done.status, job_proposal::ACCEPTED);
        assert_eq!(done.job.as_deref(), Some("weekday-summary"));
        assert_eq!(done.accepted_by, Some(Acceptance::Owner));

        let t = triggers.get("weekday-summary").unwrap();
        assert_eq!(t.prompt, p.prompt);
        assert_eq!(t.schedule.to_string(), "0 7 * * 1-5");
        assert_eq!(t.timezone.as_deref(), Some("UTC"));
        assert_eq!(t.proposal.as_deref(), Some(p.id.as_str()));
        assert_eq!(t.accepted_by, Some(Acceptance::Owner));
        assert!(t.enabled);
        assert_eq!(
            t.permission_mode,
            mecha_core::config::PermissionMode::ReadOnly
        );
        // Its own directory under the home's work tree, made by the accept.
        let ws = t.workspace.expect("a work directory");
        assert!(ws.starts_with(&home.dir) && ws.is_dir(), "{}", ws.display());
        assert!(ws.ends_with("weekday-summary"));

        // A decision is made once.
        assert!(accept(&store, &triggers, &p.id).await.is_err());
        assert!(reject(&store, &p.id, "changed my mind").is_err());
    }

    #[tokio::test]
    async fn a_name_that_is_already_a_job_is_never_replaced_and_the_proposal_still_waits() {
        let (_home, store, triggers) = stores("proposed-jobs-taken");
        let p = propose(&store, "weekday-summary", "chat-1", Taint::default());
        // Made by hand between the proposal and the accept.
        let mut own = mecha_core::trigger::Trigger::new(
            "weekday-summary",
            "@daily".parse().unwrap(),
            "the owner's own job",
        );
        own.timezone = Some("UTC".into());
        triggers.save(&own, false).unwrap();
        let before = std::fs::read(triggers.path_of("weekday-summary")).unwrap();

        let why = accept(&store, &triggers, &p.id)
            .await
            .expect_err("the name is taken");
        assert!(format!("{why:#}").contains("already exists"), "{why:#}");
        assert_eq!(
            std::fs::read(triggers.path_of("weekday-summary")).unwrap(),
            before
        );
        assert!(store.get(&p.id).unwrap().is_proposed());
    }

    /// An accept that wrote the job and died before marking the proposal is
    /// finished by the retry, not refused and not duplicated.
    #[tokio::test]
    async fn an_interrupted_accept_is_finished_by_the_retry() {
        let (_home, store, triggers) = stores("proposed-jobs-retry");
        let p = propose(&store, "weekday-summary", "chat-1", Taint::default());
        let mut t = job_proposal::trigger_for(&p, Acceptance::Owner, now());
        t.workspace = Some(mecha_core::work::ensure(&t.name).unwrap());
        triggers.save(&t, false).unwrap();
        let before = std::fs::read(triggers.path_of("weekday-summary")).unwrap();

        let done = accept(&store, &triggers, &p.id).await.unwrap();
        assert_eq!(done.job.as_deref(), Some("weekday-summary"));
        assert_eq!(
            std::fs::read(triggers.path_of("weekday-summary")).unwrap(),
            before,
            "the job the first attempt wrote is left as it wrote it"
        );

        // Who accepted is whoever wrote the job: an auto accept that died
        // after the write, finished by the owner's click, is still auto's
        // on both records.
        let p = propose(&store, "friday-review", "chat-1", Taint::default());
        let mut t = job_proposal::trigger_for(&p, Acceptance::Auto, now());
        t.workspace = Some(mecha_core::work::ensure(&t.name).unwrap());
        triggers.save(&t, false).unwrap();
        let done = accept(&store, &triggers, &p.id).await.unwrap();
        assert_eq!(done.accepted_by, Some(Acceptance::Auto));
        assert_eq!(
            triggers.get("friday-review").unwrap().accepted_by,
            Some(Acceptance::Auto)
        );
    }

    #[test]
    fn a_rejection_keeps_an_optional_reason_and_makes_no_job() {
        let (_home, store, triggers) = stores("proposed-jobs-reject");
        let p = propose(&store, "weekday-summary", "chat-1", Taint::default());
        let done = reject(&store, &p.id, "  ").unwrap();
        assert_eq!(done.status, job_proposal::REJECTED);
        assert_eq!(store.get(&p.id).unwrap().reason, None);
        assert!(!show(&done, false).lines().any(|l| l.starts_with("reason ")));

        let p = propose(&store, "weekday-summary", "chat-1", Taint::default());
        let done = reject(&store, &p.id, " not needed ").unwrap();
        assert_eq!(done.status, job_proposal::REJECTED);
        assert_eq!(done.reason.as_deref(), Some("not needed"));
        assert!(!triggers.exists("weekday-summary"));
    }

    /// J2 since 2026-12-07: under auto, this run's proposals become jobs
    /// whatever the conversation had read, and the one made after reading
    /// outside content carries that onto its job. One from before the run,
    /// another conversation's, and anything from a run that stopped early
    /// all wait.
    #[test]
    fn auto_takes_this_runs_proposals_and_a_tainted_one_carries_its_taint_onto_the_job() {
        let (_home, store, triggers) = stores("proposed-jobs-auto");
        let earlier = propose(&store, "earlier", "chat-1", Taint::default());
        let base = baseline().expect("a readable store");
        assert!(base.contains(&earlier.id));
        let clean = propose(&store, "clean", "chat-1", Taint::default());
        let tainted = propose(&store, "tainted", "chat-1", OUTSIDE);
        let theirs = propose(&store, "theirs", "chat-2", Taint::default());

        // Auto off: nothing is read, nothing changes.
        let off = settle_auto(&store, &triggers, "chat-1", &base, false, true).unwrap();
        assert!(off.accepted.is_empty() && off.held.is_empty());

        let s = settle_auto(&store, &triggers, "chat-1", &base, true, true).unwrap();
        assert!(s.held.is_empty(), "{:?}", s.held);
        let mut ids: Vec<&str> = s.accepted.iter().map(|p| p.id.as_str()).collect();
        ids.sort_unstable();
        let mut want = vec![clean.id.as_str(), tainted.id.as_str()];
        want.sort_unstable();
        assert_eq!(ids, want);
        for done in &s.accepted {
            assert_eq!(done.accepted_by, Some(Acceptance::Auto));
            assert!(accepted_line(done).contains("Autopilot → Schedules"));
        }
        // The clean one is the job it always was; the tainted one's runs
        // start as having read outside content, and its chat line says so.
        let job = triggers.get("clean").unwrap();
        assert_eq!(job.accepted_by, Some(Acceptance::Auto));
        assert_eq!(job.prompt_taint, None);
        assert_eq!(triggers.get("tainted").unwrap().prompt_taint, Some(OUTSIDE));
        let said = |name: &str| accepted_line(s.accepted.iter().find(|p| p.name == name).unwrap());
        assert!(said("tainted").contains("outside content"));
        assert!(!said("clean").contains("outside content"));
        for waiting in [&earlier, &theirs] {
            assert!(store.get(&waiting.id).unwrap().is_proposed());
            assert!(!triggers.exists(&waiting.name));
        }

        // The owner's own accept of a tainted proposal is a read of its
        // prompt: that job carries nothing.
        let base = baseline().unwrap();
        let by_hand = propose(&store, "by-hand", "chat-1", OUTSIDE);
        accept_as(&store, &triggers, &by_hand, Acceptance::Owner).unwrap();
        assert_eq!(triggers.get("by-hand").unwrap().prompt_taint, None);
        let _ = base;

        // A run that stopped early accepts nothing, clean or not.
        let base = baseline().unwrap();
        let late = propose(&store, "late", "chat-1", Taint::default());
        let s = settle_auto(&store, &triggers, "chat-1", &base, true, false).unwrap();
        assert!(s.accepted.is_empty());
        assert_eq!(s.held.len(), 1);
        assert_eq!(
            (s.held[0].0.id.as_str(), &s.held[0].1),
            (late.id.as_str(), &Held::StoppedEarly)
        );
        assert!(!triggers.exists("late"));
    }

    /// Auto accepts only so many jobs from one conversation's proposals
    /// made after reading outside content; the next waits, with the reason.
    /// A clean proposal is not held by that count, another conversation has
    /// a count of its own, and the owner's own accepts are not counted.
    #[test]
    fn auto_stops_at_its_ceiling_of_jobs_proposed_after_outside_content() {
        use crate::review_policy::AUTO_JOBS_AFTER_OUTSIDE as CEILING;
        let (_home, store, triggers) = stores("proposed-jobs-ceiling");
        // The owner's own accept of a tainted proposal: not auto's, not counted.
        let own = propose(&store, "own", "chat-1", OUTSIDE);
        accept_as(&store, &triggers, &own, Acceptance::Owner).unwrap();
        // One run at a time, as a conversation makes them: each is under the
        // cap on waiting proposals, and each is accepted until the ceiling.
        for n in 0..CEILING {
            let base = baseline().unwrap();
            let name = format!("outside-{n}");
            propose(&store, &name, "chat-1", OUTSIDE);
            let s = settle_auto(&store, &triggers, "chat-1", &base, true, true).unwrap();
            assert_eq!((s.accepted.len(), s.held.len()), (1, 0), "{name}");
            assert!(triggers.exists(&name));
        }
        let base = baseline().unwrap();
        let over = propose(&store, "over", "chat-1", OUTSIDE);
        let clean = propose(&store, "clean", "chat-1", Taint::default());
        let s = settle_auto(&store, &triggers, "chat-1", &base, true, true).unwrap();
        assert_eq!(s.accepted.len(), 1);
        assert_eq!(s.accepted[0].id, clean.id, "a clean one is not held by it");
        assert_eq!(s.held.len(), 1);
        assert_eq!(
            (s.held[0].0.id.as_str(), &s.held[0].1),
            (over.id.as_str(), &Held::Ceiling)
        );
        assert!(store.get(&over.id).unwrap().is_proposed());
        assert!(!triggers.exists("over"));
        let line = held_line(&s.held[0].0, &s.held[0].1);
        assert!(
            line.contains(PANE) && line.contains("outside content"),
            "{line}"
        );

        // Deleting a job gives no slot back: the count is of what auto did.
        triggers.remove("outside-0").unwrap();
        let again = settle_auto(
            &store,
            &triggers,
            "chat-1",
            &std::collections::HashSet::new(),
            true,
            true,
        )
        .unwrap();
        assert!(again.accepted.is_empty());
        assert_eq!(again.held.len(), 1);

        // Another conversation starts from nothing.
        let base = baseline().unwrap();
        propose(&store, "elsewhere", "chat-2", OUTSIDE);
        let s = settle_auto(&store, &triggers, "chat-2", &base, true, true).unwrap();
        assert_eq!((s.accepted.len(), s.held.len()), (1, 0));
    }

    /// An acceptance this build cannot name takes a slot, as it writes a
    /// mark: `trigger_for` treats it as auto's, so the count does too, or a
    /// record another version wrote would be a marked job that cost nothing
    /// (review of #959).
    #[test]
    fn an_acceptance_this_build_cannot_name_takes_a_slot() {
        use crate::review_policy::AUTO_JOBS_AFTER_OUTSIDE as CEILING;
        let (_home, store, triggers) = stores("proposed-jobs-unnamed");
        for n in 0..CEILING {
            let name = format!("other-{n}");
            let p = propose(&store, &name, "chat-1", OUTSIDE);
            accept_as(&store, &triggers, &p, Acceptance::Unknown).unwrap();
            assert!(triggers.get(&name).unwrap().prompt_taint.is_some());
        }
        let base = baseline().unwrap();
        let over = propose(&store, "over", "chat-1", OUTSIDE);
        let s = settle_auto(&store, &triggers, "chat-1", &base, true, true).unwrap();
        assert!(s.accepted.is_empty());
        assert_eq!(
            (s.held[0].0.id.as_str(), &s.held[0].1),
            (over.id.as_str(), &Held::Ceiling)
        );
    }

    /// A store that cannot be read whole has no count, and no count is not
    /// "under the ceiling": the unreadable record may be an accepted job's.
    /// A proposal made after reading outside content waits, saying so; a
    /// clean one, which the count never held, is still accepted.
    #[test]
    fn a_store_not_read_whole_holds_what_the_ceiling_would_count() {
        let (_home, store, triggers) = stores("proposed-jobs-uncounted");
        let base = baseline().unwrap();
        let outside = propose(&store, "outside", "chat-1", OUTSIDE);
        let clean = propose(&store, "clean", "chat-1", Taint::default());
        std::fs::write(store.root().join("torn.json"), "{").unwrap();
        let s = settle_auto(&store, &triggers, "chat-1", &base, true, true).unwrap();
        assert_eq!(s.accepted.len(), 1);
        assert_eq!(s.accepted[0].id, clean.id);
        assert_eq!(s.held.len(), 1);
        assert_eq!(
            (s.held[0].0.id.as_str(), &s.held[0].1),
            (outside.id.as_str(), &Held::Uncounted(1))
        );
        assert!(!triggers.exists("outside"));
        let line = held_line(&s.held[0].0, &s.held[0].1);
        assert!(
            line.contains("could not be read whole") && line.contains(PANE),
            "{line}"
        );

        // Readable again: the count is known, and it is accepted.
        std::fs::remove_file(store.root().join("torn.json")).unwrap();
        let s = settle_auto(&store, &triggers, "chat-1", &base, true, true).unwrap();
        assert_eq!((s.accepted.len(), s.held.len()), (1, 0));
        assert!(triggers.exists("outside"));
    }

    /// Two proposals in one run at the last slot: one is taken, one waits.
    /// The count moves inside the run, not only between runs.
    #[test]
    fn the_ceiling_counts_within_one_run_too() {
        use crate::review_policy::AUTO_JOBS_AFTER_OUTSIDE as CEILING;
        let (_home, store, triggers) = stores("proposed-jobs-ceiling-run");
        for n in 0..CEILING - 1 {
            let base = baseline().unwrap();
            propose(&store, &format!("outside-{n}"), "chat-1", OUTSIDE);
            settle_auto(&store, &triggers, "chat-1", &base, true, true).unwrap();
        }
        let base = baseline().unwrap();
        propose(&store, "last", "chat-1", OUTSIDE);
        propose(&store, "one-more", "chat-1", OUTSIDE);
        let s = settle_auto(&store, &triggers, "chat-1", &base, true, true).unwrap();
        assert_eq!((s.accepted.len(), s.held.len()), (1, 1));
        assert_eq!(s.held[0].1, Held::Ceiling);
    }

    /// An accept that fails under auto is said with its reason, and the
    /// proposal is still there to decide.
    #[test]
    fn an_auto_accept_that_fails_is_held_with_its_reason() {
        let (_home, store, triggers) = stores("proposed-jobs-auto-fail");
        let base = baseline().unwrap();
        let p = propose(&store, "weekday-summary", "chat-1", Taint::default());
        let mut own = mecha_core::trigger::Trigger::new(
            "weekday-summary",
            "@daily".parse().unwrap(),
            "the owner's own job",
        );
        own.timezone = Some("UTC".into());
        triggers.save(&own, false).unwrap();
        let s = settle_auto(&store, &triggers, "chat-1", &base, true, true).unwrap();
        assert!(s.accepted.is_empty());
        assert!(matches!(&s.held[0].1, Held::Failed(why) if why.contains("already exists")));
        assert!(store.get(&p.id).unwrap().is_proposed());
    }

    #[test]
    fn a_store_that_cannot_be_read_whole_gives_no_baseline_and_a_missing_one_is_empty() {
        let dir = std::env::temp_dir().join(format!(
            "mecha-proposed-jobs-baseline-{}",
            uuid::Uuid::new_v4()
        ));
        assert_eq!(baseline_at(&dir), Some(Default::default()));
        assert!(!dir.exists(), "a read made the store");
        let store = JobProposalStore::open(&dir).unwrap();
        let p = propose(&store, "j", "chat-1", Taint::default());
        assert_eq!(baseline_at(&dir), Some([p.id].into_iter().collect()));
        std::fs::write(dir.join("torn.json"), "{").unwrap();
        assert_eq!(baseline_at(&dir), None);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// What the owner decides from: the prompt whole, what accepting does,
    /// when it would run, and the warning ahead of the prompt it is about.
    #[test]
    fn show_prints_the_prompt_whole_with_the_warning_ahead_of_it() {
        let (_home, store, _triggers) = stores("proposed-jobs-show");
        let p = propose(&store, "weekday-summary", "chat-1", OUTSIDE);
        let text = show(&p, true);
        assert!(text.contains("schedule      0 7 * * 1-5 (UTC)"), "{text}");
        assert!(text.contains("next runs     "), "{text}");
        assert!(text.contains("a read-only job, switched on"), "{text}");
        let warning = text.find('⚠').expect("the warning");
        let prompt = text.find(&p.prompt).expect("the prompt, whole");
        assert!(warning < prompt);
        assert!(detail(&p).contains("proposed after reading outside content"));

        let clean = propose(&store, "another", "chat-1", Taint::default());
        assert!(!show(&clean, true).contains('⚠'));
        assert!(detail(&clean).contains("`another` · 0 7 * * 1-5 (UTC) · next "));
    }
}
