//! Scheduled jobs a conversation proposed, kept until the owner accepts or
//! rejects them.
//!
//! A job here is a scheduled prompt — a trigger (`trigger.rs`), which the web
//! app calls a job — and never `jobs.rs`'s late half of a tool. **The trigger
//! store's front step, and the follow-up store's shape one store over**
//! (`followup.rs`), for the same reason: triggers live in `~/.mecha/` because
//! nothing but the owner may put a cron slot into a trusted session, so no
//! model tool writes that store. The model writes here
//! (`tool::propose_job`), and only an accept writes a trigger
//! (`ASSISTANT-FOLLOW-THROUGH-DESIGN.md` §Jobs from the web, ruling J2).
//!
//! - **The prompt and optional check are the model's.** A job's prompt
//!   rides in every run the job ever makes, so a proposal written after the
//!   conversation read third-party text may be that text scheduling itself.
//!   The taint is recorded, fail-closed; `show` prints the prompt whole
//!   beside the warning. Auto carries the mark into every run.
//! - **What a proposal may say is what the Jobs form owns**: a name, one
//!   line of description, the prompt, a schedule and optionally a check.
//!   Its reach is measured by the harness. Nothing else a trigger
//!   file can carry — a tool list, a permission level, `notify`'s shell
//!   command, a workspace — is a field here, so an accepted job is exactly
//!   the read-only job the form makes ([`trigger_for`]).
//! - **Bounded, and said**: the prompt and the line by length, the schedule
//!   to at most once in [`MIN_GAP`], the undecided proposals of one
//!   conversation to [`MAX_OPEN_PER_SESSION`]. Each refusal is a sentence the
//!   model can act on.
//! - **Who accepted is recorded** ([`Acceptance`]), on the proposal and on
//!   the trigger it became, as a follow-up's is.

use anyhow::{ensure, Context, Result};
use chrono::{DateTime, Utc};
use chrono_tz::Tz;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

use crate::agent::Taint;
use crate::cron::Schedule;
pub use crate::followup::Acceptance;
use crate::trigger::{ScheduleCheck, Trigger};
use crate::wait::{CheckReach, Reading};

/// The program and its evidence travel together. Only the harness can
/// supply a reading, tool names, server bindings and standing grant roots.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ProposedCheck {
    pub check: ScheduleCheck,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reading: Option<Reading>,
    pub reach: CheckReach,
}

impl ProposedCheck {
    pub(crate) fn validate_source(check: &ScheduleCheck) -> Result<()> {
        check.validate()?;
        ensure!(
            renders_as_itself(&check.watching, false) && renders_as_itself(&check.program, true),
            "Keep watching and program to printable text without formatting controls."
        );
        Ok(())
    }

    pub fn tools(&self) -> &[String] {
        self.reading
            .as_ref()
            .map_or_else(|| self.reach.tools(), |r| &r.tools)
    }

    pub(crate) fn validate(&self) -> Result<()> {
        Self::validate_source(&self.check)?;
        ensure!(
            self.check.address.is_some() || !self.tools().is_empty(),
            "This conversation has no reads available for a scheduled check."
        );
        let Some(reading) = &self.reading else {
            ensure!(self.check.address.is_some(), "Missing proposal reading.");
            return Ok(());
        };
        ensure!(
            self.check.address.is_none() || reading.taint.untrusted,
            "Missing page provenance."
        );
        ensure!(
            crate::wait::result_text(&reading.text)? == reading.text,
            "Invalid proposal reading."
        );
        Ok(())
    }
}

/// `proposed` | `accepted` | `rejected`.
pub const PROPOSED: &str = "proposed";
pub const ACCEPTED: &str = "accepted";
pub const REJECTED: &str = "rejected";

/// How long a proposed job's prompt may be. Room for a real brief; a prompt
/// past this is a document, and a document is the owner's to write.
pub const PROMPT_MAX_CHARS: usize = 4000;
/// How long its one line may be: it is the row's title wherever jobs list.
pub const DESCRIPTION_MAX_CHARS: usize = 200;
/// The least time between two runs of a proposed job. The Jobs form's
/// closest shape is every hour; anything tighter holds the model for the
/// owner's own chats, and is theirs to set by hand.
pub const MIN_GAP: chrono::Duration = chrono::Duration::hours(1);
/// How many runs ahead [`admit`] reads a schedule to find its tightest gap.
const GAP_LOOKAHEAD: usize = 48;
/// How many undecided proposals one conversation may hold — fewer than a
/// follow-up's five, since each is a standing run and not one reminder.
pub const MAX_OPEN_PER_SESSION: usize = 3;

/// One proposed job.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct JobProposal {
    pub id: String,
    pub status: String,
    /// The trigger's name if accepted: a file stem, checked as one.
    pub name: String,
    /// One line, the model's: what the job is, where jobs are listed.
    pub description: String,
    /// What every run would be asked — the model's words, whole.
    pub prompt: String,
    /// When, as the cron line the model gave.
    pub schedule: Schedule,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check: Option<ProposedCheck>,
    /// The zone that line was read in when it was proposed, and is written
    /// in on accept: the owner's `[agent] timezone` then, or `UTC`.
    pub timezone: String,
    /// The conversation that proposed it. Required: the auto rule is scoped
    /// by it, `forget` finds the record by it, and a conversation that is
    /// kept nowhere must not leave its words here.
    pub session_id: String,
    /// The conversation's taint when it was proposed; absent is unknown, and
    /// [`armed`](JobProposal::armed) reads unknown as untrusted.
    /// A recorded object that states only one axis reads the other as armed.
    #[serde(default, deserialize_with = "crate::agent::stored_taint_opt")]
    pub taint: Option<Taint>,
    pub proposed_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decided_at: Option<DateTime<Utc>>,
    /// The trigger an accept wrote.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job: Option<String>,
    /// Why the owner rejected it, in their words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accepted_by: Option<Acceptance>,
}

/// A web address needs its own decision in addition to the ordinary
/// session, run and ceiling checks. The sample's taint is never authorship.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PageHold {
    Both,
    Unknown,
    Untried,
}

impl PageHold {
    pub fn reason(self) -> &'static str {
        match self {
            Self::Both => "This chat has read private things and outside content, so the address waits for you.",
            Self::Unknown => "mecha cannot tell what this chat has read, so the address waits for you.",
            Self::Untried => "mecha has not visited this page yet. It will when you accept.",
        }
    }
}

impl JobProposal {
    pub fn page_hold(&self) -> Option<PageHold> {
        let sample = self.check.as_ref()?;
        sample.check.address.as_ref()?;
        match self.taint {
            None => Some(PageHold::Unknown),
            Some(t) if t.trifecta_armed() => Some(PageHold::Both),
            Some(_) if sample.reading.is_none() => Some(PageHold::Untried),
            Some(_) => None,
        }
    }

    pub fn watches_page(&self) -> bool {
        self.check
            .as_ref()
            .is_some_and(|s| s.check.address.is_some())
    }

    pub fn is_proposed(&self) -> bool {
        self.status == PROPOSED
    }

    /// Whether the proposing conversation had read anything from outside.
    /// Unknown is untrusted.
    pub fn armed(&self) -> bool {
        self.taint.is_none_or(|t| t.untrusted)
    }

    /// The taint its prompt carries into a job nobody read first: `None`
    /// where the proposing conversation had read no outside content, and
    /// otherwise everything it had read. A record with no taint is unknown,
    /// which is both legs: its prompt may hold private data and may be an
    /// outsider's instruction.
    pub fn carried_taint(&self) -> Option<Taint> {
        match self.taint {
            Some(t) if !t.untrusted => None,
            Some(t) => Some(t),
            None => Some(Taint {
                private: true,
                untrusted: true,
            }),
        }
    }

    /// The zone its schedule is read in. A name this build cannot read is
    /// `None`, and the caller says so rather than guessing UTC.
    pub fn tz(&self) -> Option<Tz> {
        self.timezone.parse().ok()
    }

    /// Its next `n` runs after `after`, in its own zone.
    pub fn next_runs(&self, after: DateTime<Utc>, n: usize) -> Vec<DateTime<Utc>> {
        match self.tz() {
            Some(tz) => next_runs(&self.schedule, tz, after, n),
            None => Vec::new(),
        }
    }
}

/// The only fields an owner can change at acceptance. No sampled value,
/// provenance, server binding or privilege is read back from a client.
#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WatchEdit {
    name: String,
    description: String,
    prompt: String,
    schedule: String,
    timezone: String,
    watching: String,
    address: Option<String>,
    program: String,
    tools: Vec<String>,
}

impl WatchEdit {
    pub fn apply(&self, p: &JobProposal, now: DateTime<Utc>) -> Result<Trigger> {
        let sample = p.check.as_ref().context("No proposed check")?;
        let tz = self.timezone.parse::<Tz>().context("Unknown timezone")?;
        let asked = admit(
            &self.name,
            &self.description,
            &self.prompt,
            &self.schedule,
            tz,
            now,
        )
        .map_err(anyhow::Error::msg)?;
        ensure!(
            (!self.tools.is_empty() || self.address.as_ref().is_some_and(|s| !s.is_empty()))
                && self.tools.iter().all(|n| sample.tools().contains(n)),
            "Select one or more of the proposed reads."
        );
        let mut t = trigger_for(p, Acceptance::Owner, now);
        t.name = asked.name;
        t.description = Some(asked.description);
        t.prompt = asked.prompt;
        t.schedule = asked.schedule;
        t.timezone = Some(tz.to_string());
        ensure!(
            sample.check.address.is_none() || self.address.is_some(),
            "Review the web address before accepting."
        );
        let mut check = ScheduleCheck {
            address: self.address.clone().filter(|a| !a.is_empty()),
            watching: self.watching.clone(),
            program: self.program.clone(),
        };
        check.normalize_address()?;
        ProposedCheck::validate_source(&check)?;
        t.check = Some(check);
        t.tools.clone_from(&self.tools);
        t.validate()?;
        Ok(t)
    }
}

/// The next `n` times `schedule` fires in `tz` after `after`.
pub fn next_runs(
    schedule: &Schedule,
    tz: Tz,
    after: DateTime<Utc>,
    n: usize,
) -> Vec<DateTime<Utc>> {
    let mut out = Vec::with_capacity(n);
    let mut at = after;
    while out.len() < n {
        match schedule.next_after(at, tz) {
            Some(next) => {
                out.push(next);
                at = next;
            }
            None => break,
        }
    }
    out
}

/// What a model asked for, checked and normalised.
#[derive(Debug, Clone, PartialEq)]
pub struct Admitted {
    pub name: String,
    pub description: String,
    pub prompt: String,
    pub schedule: Schedule,
    pub check: Option<ProposedCheck>,
}

/// Text that renders as itself: no control character past the ones a
/// prompt's own layout uses, and no formatting character. Both are printed
/// at the owner's decision point beside the taint warning, where an escape
/// sequence or a bidi override could rewrite it (`followup::admit`).
fn renders_as_itself(text: &str, multiline: bool) -> bool {
    !text.chars().any(|c| {
        crate::title::is_format_char(c)
            || (c.is_control() && !(multiline && (c == '\n' || c == '\t')))
    })
}

/// Check and normalise a proposal. The error is a sentence the model can act
/// on; nothing is filtered silently.
pub fn admit(
    name: &str,
    description: &str,
    prompt: &str,
    schedule: &str,
    tz: Tz,
    now: DateTime<Utc>,
) -> std::result::Result<Admitted, String> {
    let name = name.trim();
    Trigger::valid_name(name).map_err(|e| {
        format!("`name` is the job's handle: {e:#} (lowercase letters, digits, `-` and `_`)")
    })?;

    if !renders_as_itself(description, true) {
        return Err(
            "keep `description` to printable text: no control or formatting characters".into(),
        );
    }
    let description = description.split_whitespace().collect::<Vec<_>>().join(" ");
    if description.is_empty() {
        return Err("say what the job is in `description`, in one line".into());
    }
    if description.chars().count() > DESCRIPTION_MAX_CHARS {
        return Err(format!(
            "keep `description` to {DESCRIPTION_MAX_CHARS} characters: it is the job's title"
        ));
    }

    // Line endings made one kind first, so a pasted `\r\n` is a newline and
    // never a refused control character.
    let prompt = prompt.replace("\r\n", "\n");
    let prompt = prompt.trim();
    if !renders_as_itself(prompt, true) {
        return Err("keep `prompt` to printable text: no control or formatting characters".into());
    }
    if prompt.is_empty() {
        return Err("say what each run should do in `prompt`".into());
    }
    if prompt.chars().count() > PROMPT_MAX_CHARS {
        return Err(format!(
            "keep `prompt` to {PROMPT_MAX_CHARS} characters; a longer brief is the user's to write \
             in Autopilot → Schedules"
        ));
    }

    let schedule: Schedule = schedule.trim().parse().map_err(|e| {
        format!(
            "`schedule` could not be read ({e:#}); give five cron fields — minute hour \
             day-of-month month day-of-week — such as `0 7 * * 1-5`"
        )
    })?;
    let runs = next_runs(&schedule, tz, now, GAP_LOOKAHEAD);
    if runs.is_empty() {
        return Err("that `schedule` never comes due".into());
    }
    if runs.windows(2).any(|w| w[1] - w[0] < MIN_GAP) {
        return Err(format!(
            "a proposed job may run at most once in {} minutes; the user can make one that runs \
             more often in Autopilot → Schedules",
            MIN_GAP.num_minutes()
        ));
    }

    Ok(Admitted {
        name: name.to_string(),
        description,
        prompt: prompt.to_string(),
        schedule,
        check: None,
    })
}

pub struct JobProposalStore {
    root: PathBuf,
}

/// Holds the store's writer lock for as long as it lives.
pub struct JobProposalLock {
    _file: std::fs::File,
}

impl JobProposalStore {
    pub fn default_root() -> Result<PathBuf> {
        if let Ok(dir) = std::env::var("MECHA_JOB_PROPOSALS_DIR") {
            return Ok(PathBuf::from(dir));
        }
        Ok(crate::work::mecha_home()?.join("job-proposals"))
    }

    pub fn open(root: impl Into<PathBuf>) -> Result<Self> {
        let root = root.into();
        crate::create_private_dir(&root).with_context(|| format!("creating {}", root.display()))?;
        Ok(JobProposalStore { root })
    }

    /// A handle on `root` that creates nothing — for a registry that is
    /// never executed (`setup::surface_only_registry`) and for readers.
    pub fn open_unchecked(root: PathBuf) -> Self {
        JobProposalStore { root }
    }

    pub fn open_default() -> Result<Self> {
        Self::open(Self::default_root()?)
    }

    /// Open at the default location only if it already exists — for read
    /// paths that must not create state as a side effect.
    pub fn open_existing_default() -> Option<Self> {
        let root = Self::default_root().ok()?;
        root.is_dir().then_some(JobProposalStore { root })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn path(&self, id: &str) -> Result<PathBuf> {
        ensure!(
            !id.is_empty()
                && id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'),
            "invalid job proposal id"
        );
        Ok(self.root.join(format!("{id}.json")))
    }

    /// Take the writer lock. Held across a read-modify-write, never across a
    /// run.
    pub fn lock(&self) -> Result<JobProposalLock> {
        use std::os::unix::fs::OpenOptionsExt;
        use std::os::unix::io::AsRawFd;
        let file = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .mode(0o600)
            .open(self.root.join(".lock"))?;
        // SAFETY: flock on an fd we own, held open by the returned guard.
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) } != 0 {
            return Err(std::io::Error::last_os_error()).context("locking the job proposal store");
        }
        Ok(JobProposalLock { _file: file })
    }

    /// Every proposal, newest first, and how many records could not be read.
    /// An unreadable record is counted, never dropped silently.
    pub fn items_counting(&self) -> Result<(Vec<JobProposal>, usize)> {
        let mut out = Vec::new();
        let mut skipped = 0usize;
        let dir = match std::fs::read_dir(&self.root) {
            Ok(d) => d,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok((out, 0)),
            Err(e) => return Err(e).context("reading the job proposal store"),
        };
        for entry in dir {
            let path = match entry {
                Ok(entry) => entry.path(),
                Err(e) => {
                    skipped += 1;
                    tracing::warn!("skipping an unreadable job proposal entry: {e}");
                    continue;
                }
            };
            if path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            match std::fs::read_to_string(&path)
                .ok()
                .and_then(|t| Self::decode(&t).ok())
            {
                Some(p) => out.push(p),
                None => {
                    skipped += 1;
                    tracing::warn!(path = %path.display(), "skipping an unreadable job proposal");
                }
            }
        }
        out.sort_by(|a, b| b.proposed_at.cmp(&a.proposed_at).then(b.id.cmp(&a.id)));
        Ok((out, skipped))
    }

    pub fn items(&self) -> Result<Vec<JobProposal>> {
        self.items_counting().map(|(items, _)| items)
    }

    pub fn get(&self, id: &str) -> Result<JobProposal> {
        let text = std::fs::read_to_string(self.path(id)?)
            .with_context(|| format!("no such job proposal: {id}"))?;
        let p = Self::decode(&text).with_context(|| format!("unreadable job proposal: {id}"))?;
        ensure!(p.id == id, "job proposal id does not match its file name");
        Ok(p)
    }

    /// Resolve an abbreviated id — head or tail — and refuse an ambiguous
    /// one. A record that is there and cannot be read is said as that.
    pub fn find(&self, needle: &str) -> Result<JobProposal> {
        match self.get(needle) {
            Ok(p) => return Ok(p),
            Err(e) if self.path(needle).is_ok_and(|p| p.exists()) => return Err(e),
            Err(_) => {}
        }
        let matches: Vec<JobProposal> = self
            .items()?
            .into_iter()
            .filter(|p| p.id.starts_with(needle) || p.id.ends_with(needle))
            .collect();
        match matches.len() {
            0 => anyhow::bail!("no such job proposal: {needle}"),
            1 => Ok(matches.into_iter().next().expect("just checked")),
            n => anyhow::bail!("{needle} matches {n} job proposals — use more of the id"),
        }
    }

    fn decode(text: &str) -> Result<JobProposal> {
        let mut v: serde_json::Value = serde_json::from_str(text)?;
        let checked = v.get_mut("checked_schedule").map(serde_json::Value::take);
        let has_check = checked.is_some();
        if let Some(schedule) = checked {
            ensure!(v.get("schedule").is_none(), "Ambiguous proposal schedule");
            v["schedule"] = schedule;
        }
        // Keep a watch reviewable even if its authorship stamp is torn.
        // Both booleans must be readable. Ordinary proposals retain their
        // existing per-axis defaults and decoding errors.
        if v.pointer("/check/check/address")
            .is_some_and(|a| a.is_string())
            && !(v["taint"]["private"].is_boolean() && v["taint"]["untrusted"].is_boolean())
        {
            v["taint"] = serde_json::Value::Null;
        }
        let p: JobProposal = serde_json::from_value(v)?;
        ensure!(
            has_check == p.check.is_some(),
            "Incomplete checked proposal"
        );
        if let Some(check) = &p.check {
            check.validate()?;
            check.check.validate_interval(&p.schedule)?;
        }
        Ok(p)
    }

    pub fn put(&self, p: &JobProposal) -> Result<()> {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let path = self.path(&p.id)?;
        let tmp = path.with_extension("json.tmp");
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .mode(0o600)
            .open(&tmp)?;
        if let Some(check) = &p.check {
            check.validate()?;
            check.check.validate_interval(&p.schedule)?;
            // Older builds ignore extra fields. Withhold their required
            // schedule so they cannot turn a watch into an unconditional job.
            let mut v = serde_json::to_value(p)?;
            let schedule = v.as_object_mut().unwrap().remove("schedule").unwrap();
            v["checked_schedule"] = schedule;
            serde_json::to_writer_pretty(&mut file, &v)?;
        } else {
            file.write_all(serde_json::to_string_pretty(p)?.as_bytes())?;
        }
        file.sync_all()?;
        std::fs::rename(&tmp, &path)?;
        Ok(())
    }

    /// Record a proposal the caller has already [`admit`]ted, and hand back
    /// what was stored.
    pub fn propose(
        &self,
        asked: Admitted,
        tz: Tz,
        session_id: &str,
        taint: Taint,
        now: DateTime<Utc>,
    ) -> Result<JobProposal> {
        ensure!(
            !session_id.is_empty(),
            "a proposed job needs its conversation"
        );
        if let Some(check) = &asked.check {
            check.validate()?;
            check.check.validate_interval(&asked.schedule)?;
        }
        let p = JobProposal {
            id: crate::session::Session::new_id(),
            status: PROPOSED.into(),
            name: asked.name,
            description: asked.description,
            prompt: asked.prompt,
            schedule: asked.schedule,
            check: asked.check,
            timezone: tz.to_string(),
            session_id: session_id.into(),
            taint: Some(taint),
            proposed_at: now,
            decided_at: None,
            job: None,
            reason: None,
            accepted_by: None,
        };
        let _lock = self.lock()?;
        // Counted under the lock, so two calls in one batch cannot both
        // squeeze under the cap; a store that cannot be read whole refuses
        // with its own reason — unknown is never "fewer than three".
        let (items, skipped) = self.items_counting()?;
        ensure!(
            skipped == 0,
            "the job proposal store could not be read whole ({skipped} unreadable record(s) under {})",
            self.root.display()
        );
        let open: Vec<&JobProposal> = items.iter().filter(|o| o.is_proposed()).collect();
        // Two waiting under one name could not both be accepted, and the
        // second would read as a failure of the first.
        ensure!(
            !open.iter().any(|o| o.name == p.name),
            "a job named `{}` is already proposed and waiting on the user's answer; mention it \
             instead of proposing it again",
            p.name
        );
        let mine = open.iter().filter(|o| o.session_id == p.session_id).count();
        ensure!(
            mine < MAX_OPEN_PER_SESSION,
            "this conversation already has {mine} proposed jobs waiting on the user's answer \
             (at most {MAX_OPEN_PER_SESSION}); mention it instead of proposing another"
        );
        ensure!(
            !self.path(&p.id)?.try_exists()?,
            "job proposal id collision"
        );
        self.put(&p)?;
        Ok(p)
    }

    /// Decide a proposal, under the lock: `f` sees the current record and
    /// may fail, in which case nothing is written. A decision is made once.
    pub fn decide(
        &self,
        id: &str,
        status: &str,
        now: DateTime<Utc>,
        f: impl FnOnce(&mut JobProposal) -> Result<()>,
    ) -> Result<JobProposal> {
        ensure!(
            status == ACCEPTED || status == REJECTED,
            "a proposed job is accepted or rejected"
        );
        let _lock = self.lock()?;
        let mut item = self.get(id)?;
        ensure!(
            item.is_proposed(),
            "proposed job {} was already {}",
            short(&item.id),
            item.status
        );
        f(&mut item)?;
        item.status = status.into();
        item.decided_at = Some(now);
        self.put(&item)?;
        Ok(item)
    }
}

/// The distinguishing tail of an id, for display (`followup::short`).
pub fn short(id: &str) -> &str {
    id.rsplit_once('-').map(|(_, tail)| tail).unwrap_or(id)
}

/// The trigger an accepted proposal becomes, read-only and switched on.
/// A watch pins its sample's reachable reads for the job as well as the
/// program. Both kinds record their origin and acceptance. The work
/// directory is the caller's to make, once the job is known to be writable.
///
/// **A prompt nobody read keeps what its conversation had read.** The owner
/// accepting by hand is shown the whole prompt first, and that read is the
/// gate. Any other acceptance (a chat's auto setting; a hand this build
/// cannot name) read nothing, so where the proposing conversation had read
/// outside content the job carries that taint into every run
/// ([`JobProposal::carried_taint`], `Trigger::prompt_taint`): the run is one
/// that has read outside content from its first turn.
pub fn trigger_for(p: &JobProposal, by: Acceptance, now: DateTime<Utc>) -> Trigger {
    let mut t = Trigger::new(&p.name, p.schedule.clone(), &p.prompt);
    if let Some(sample) = &p.check {
        t.check = Some(sample.check.clone());
        t.tools = sample.tools().to_vec();
    }
    t.description = Some(p.description.clone());
    t.timezone = Some(p.timezone.clone());
    t.created_at = Some(now);
    t.proposal = Some(p.id.clone());
    t.accepted_by = Some(by);
    t.prompt_taint = match by {
        Acceptance::Owner => None,
        Acceptance::Auto | Acceptance::Unknown => p.carried_taint(),
    };
    t
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(s: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc)
    }

    fn now() -> DateTime<Utc> {
        at("2026-12-07T12:00:00Z")
    }

    fn asked(name: &str, schedule: &str) -> Admitted {
        admit(
            name,
            "A weekday summary",
            "Summarise what changed since yesterday.",
            schedule,
            chrono_tz::UTC,
            now(),
        )
        .unwrap()
    }

    fn clean() -> Taint {
        Taint::default()
    }

    fn store(tag: &str) -> (JobProposalStore, PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "mecha-job-proposals-{tag}-{}-{}",
            std::process::id(),
            crate::session::Session::new_id()
        ));
        (JobProposalStore::open(&dir).unwrap(), dir)
    }

    #[test]
    fn a_proposal_is_normalised_and_bounded_in_words_the_model_can_act_on() {
        let tz = chrono_tz::UTC;
        let ok = admit(
            "  weekday-summary ",
            "  A weekday\n summary ",
            "Line one.\r\n\tLine two.\n",
            " 0 7 * * 1-5 ",
            tz,
            now(),
        )
        .unwrap();
        assert_eq!(ok.name, "weekday-summary");
        assert_eq!(ok.description, "A weekday summary");
        assert_eq!(ok.prompt, "Line one.\n\tLine two.");
        assert_eq!(ok.schedule.to_string(), "0 7 * * 1-5");

        let refused = |name: &str, d: &str, p: &str, s: &str| {
            admit(name, d, p, s, tz, now()).expect_err("refused")
        };
        // A name is a file stem.
        assert!(refused("Weekday Summary", "d", "p", "@daily").contains("`name`"));
        assert!(refused("../x", "d", "p", "@daily").contains("`name`"));
        assert!(refused("", "d", "p", "@daily").contains("`name`"));
        // The line and the prompt render as themselves, and are not empty.
        assert!(refused("j", " ", "p", "@daily").contains("`description`"));
        assert!(refused("j", "a\u{1b}[2Jb", "p", "@daily").contains("`description`"));
        assert!(refused("j", "a\u{202e}b", "p", "@daily").contains("`description`"));
        assert!(
            refused("j", &"d".repeat(DESCRIPTION_MAX_CHARS + 1), "p", "@daily")
                .contains("`description`")
        );
        assert!(refused("j", "d", " \n ", "@daily").contains("`prompt`"));
        assert!(refused("j", "d", "a\u{1b}[2Jb", "@daily").contains("`prompt`"));
        assert!(refused("j", "d", "a\u{202e}b", "@daily").contains("`prompt`"));
        assert!(
            refused("j", "d", &"p".repeat(PROMPT_MAX_CHARS + 1), "@daily").contains("`prompt`")
        );
        // The longest of each is taken.
        assert!(admit(
            "j",
            &"d".repeat(DESCRIPTION_MAX_CHARS),
            &"p".repeat(PROMPT_MAX_CHARS),
            "@daily",
            tz,
            now()
        )
        .is_ok());
        // A schedule that does not parse says what one looks like.
        assert!(refused("j", "d", "p", "every morning").contains("five cron fields"));
    }

    #[test]
    fn a_schedule_tighter_than_the_gap_is_refused_and_an_hourly_one_is_not() {
        let tz: Tz = "America/New_York".parse().unwrap();
        let said = |s: &str| admit("j", "d", "p", s, tz, now());
        assert!(
            said("0 * * * *").is_ok(),
            "every hour is the tightest taken"
        );
        assert!(said("@hourly").is_ok());
        assert!(said("0 7 * * *").is_ok());
        for tight in ["* * * * *", "*/5 * * * *", "0,30 * * * *", "0,59 9 * * 1"] {
            let why = said(tight).expect_err(tight);
            assert!(why.contains("at most once in 60 minutes"), "{tight}: {why}");
        }
        // Not fooled by a gap that is only tight once a day.
        assert!(said("0 9,10 * * *").is_ok());
        assert!(said("30 9 * * *").is_ok());
    }

    #[test]
    fn a_recorded_taint_arms_the_axis_it_does_not_state() {
        let (s, dir) = store("partial-taint");
        let p = s
            .propose(
                asked("lamp-count", "@daily"),
                chrono_tz::UTC,
                "chat-1",
                clean(),
                now(),
            )
            .unwrap();
        let read = |taint: serde_json::Value| -> JobProposal {
            let mut v = serde_json::to_value(&p).unwrap();
            v["taint"] = taint;
            serde_json::from_value(v).unwrap()
        };
        assert!(read(serde_json::json!({"private": true})).armed());
        assert!(read(serde_json::json!({})).armed());
        assert!(read(serde_json::Value::Null).taint.is_none());
        // A clean record stated in full stays clean.
        assert!(!read(serde_json::json!({"private": false, "untrusted": false})).armed());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_proposal_round_trips_and_is_armed_unless_its_taint_says_clean() {
        let (s, dir) = store("round-trip");
        let p = s
            .propose(
                asked("weekday-summary", "0 7 * * 1-5"),
                chrono_tz::UTC,
                "chat-1",
                clean(),
                now(),
            )
            .unwrap();
        assert!(p.is_proposed() && !p.armed());
        assert_eq!(s.get(&p.id).unwrap(), p);
        assert_eq!(s.find(short(&p.id)).unwrap().id, p.id);
        assert_eq!(
            p.next_runs(now(), 2),
            vec![at("2026-12-08T07:00:00Z"), at("2026-12-09T07:00:00Z")]
        );

        let tainted = Taint {
            private: false,
            untrusted: true,
        };
        let q = s
            .propose(
                asked("other", "@daily"),
                chrono_tz::UTC,
                "chat-1",
                tainted,
                now(),
            )
            .unwrap();
        assert!(q.armed());
        // Private alone does not arm; a record with no taint is unknown, and armed.
        let private = Taint {
            private: true,
            untrusted: false,
        };
        let r = s
            .propose(
                asked("third", "@daily"),
                chrono_tz::UTC,
                "chat-1",
                private,
                now(),
            )
            .unwrap();
        assert!(!r.armed());
        let mut unknown = r.clone();
        unknown.taint = None;
        assert!(unknown.armed());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn legacy_records_load_but_legacy_readers_cannot_accept_a_checked_schedule_as_plain() {
        let (s, root) = store("watch-wire");
        let old = serde_json::json!({"id":"old","name":"basket","description":"Basket","session_id":"chat","status":"proposed","prompt":"Count","schedule":"@daily","timezone":"UTC","proposed_at":now()});
        std::fs::write(s.path("old").unwrap(), old.to_string()).unwrap();
        let mut p = s.get("old").unwrap();
        assert!(p.check.is_none() && p.armed());
        p.check = Some(ProposedCheck {
            check: ScheduleCheck {
                address: None,
                watching: "cart count".into(),
                program: "'one'".into(),
            },
            reading: Some(Reading {
                text: "one".into(),
                taint: clean(),
                tools: vec!["fs_list".into()],
            }),
            reach: CheckReach::default(),
        });
        s.put(&p).unwrap();
        let wire = std::fs::read(s.path("old").unwrap()).unwrap();
        // Like the old JobProposal, this reader requires schedule and ignores additions.
        #[derive(Deserialize)]
        struct Legacy {
            #[serde(rename = "schedule")]
            _schedule: Schedule,
        }
        assert!(serde_json::from_value::<Legacy>(old).is_ok());
        assert!(serde_json::from_slice::<Legacy>(&wire).is_err());
        assert_eq!(s.get("old").unwrap(), p);
        assert_eq!(s.items_counting().unwrap(), (vec![p.clone()], 0));
        // A build with ordinary checks requires both fields and rejects
        // unknown ones, even if a reading is already present.
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct BeforePages {
            #[serde(rename = "watching")]
            _watching: String,
            #[serde(rename = "program")]
            _program: String,
        }
        let old_check = |wire: &[u8]| {
            let doc: serde_json::Value = serde_json::from_slice(wire).unwrap();
            serde_json::from_value::<BeforePages>(doc["check"]["check"].clone())
        };
        assert!(old_check(&wire).is_ok());
        let sample = p.check.as_mut().unwrap();
        sample.check.address = Some("https://example.org/".into());
        sample.reading.as_mut().unwrap().taint.untrusted = true;
        s.put(&p).unwrap();
        let wire = std::fs::read(s.path("old").unwrap()).unwrap();
        assert!(old_check(&wire).is_err());
        assert!(serde_json::from_slice::<Legacy>(&wire).is_err());
        assert_eq!(s.get("old").unwrap(), p);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_conversation_holds_a_bounded_number_and_no_name_waits_twice() {
        let (s, dir) = store("caps");
        let tz = chrono_tz::UTC;
        for i in 0..MAX_OPEN_PER_SESSION {
            s.propose(
                asked(&format!("job-{i}"), "@daily"),
                tz,
                "chat-1",
                clean(),
                now(),
            )
            .unwrap();
        }
        let full = s
            .propose(asked("one-more", "@daily"), tz, "chat-1", clean(), now())
            .expect_err("capped");
        assert!(format!("{full:#}").contains("at most 3"), "{full:#}");
        // Another conversation is not held by this one's count, but is by a
        // name already waiting.
        s.propose(asked("theirs", "@daily"), tz, "chat-2", clean(), now())
            .unwrap();
        let twice = s
            .propose(asked("job-0", "@daily"), tz, "chat-2", clean(), now())
            .expect_err("the name is waiting");
        assert!(
            format!("{twice:#}").contains("already proposed"),
            "{twice:#}"
        );
        // A decided one frees its place and its name.
        let first = s
            .items()
            .unwrap()
            .into_iter()
            .find(|p| p.name == "job-0")
            .unwrap();
        s.decide(&first.id, REJECTED, now(), |p| {
            p.reason = Some("not needed".into());
            Ok(())
        })
        .unwrap();
        s.propose(asked("job-0", "@daily"), tz, "chat-1", clean(), now())
            .unwrap();
        // No conversation at all is refused.
        assert!(s
            .propose(asked("nobody", "@daily"), tz, "", clean(), now())
            .is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_store_that_cannot_be_read_whole_takes_no_proposal() {
        let (s, dir) = store("unreadable");
        std::fs::write(dir.join("torn.json"), "{").unwrap();
        let why = s
            .propose(
                asked("j", "@daily"),
                chrono_tz::UTC,
                "chat-1",
                clean(),
                now(),
            )
            .expect_err("not read whole");
        assert!(
            format!("{why:#}").contains("could not be read whole"),
            "{why:#}"
        );
        assert_eq!(s.items_counting().unwrap().1, 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_decision_is_made_once_and_a_failed_one_writes_nothing() {
        let (s, dir) = store("decide");
        let p = s
            .propose(
                asked("j", "@daily"),
                chrono_tz::UTC,
                "chat-1",
                clean(),
                now(),
            )
            .unwrap();
        assert!(s
            .decide(&p.id, ACCEPTED, now(), |_| anyhow::bail!(
                "the job could not be written"
            ))
            .is_err());
        assert!(s.get(&p.id).unwrap().is_proposed());
        let done = s
            .decide(&p.id, ACCEPTED, now(), |p| {
                p.job = Some(p.name.clone());
                p.accepted_by = Some(Acceptance::Auto);
                Ok(())
            })
            .unwrap();
        assert_eq!(done.status, ACCEPTED);
        assert_eq!(done.decided_at, Some(now()));
        assert!(s.decide(&p.id, REJECTED, now(), |_| Ok(())).is_err());
        assert!(s.decide(&p.id, "pending", now(), |_| Ok(())).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The rule that lets a chat's auto setting accept a proposal from a
    /// conversation that read outside content: nobody read that prompt, so
    /// the job keeps what its conversation had read and every run starts
    /// with it. The owner's own accept is a read, and carries nothing.
    #[test]
    fn a_prompt_nobody_read_keeps_what_its_conversation_had_read() {
        let (s, dir) = store("carried");
        let outside = Taint {
            private: false,
            untrusted: true,
        };
        let both = Taint {
            private: true,
            untrusted: true,
        };
        let private = Taint {
            private: true,
            untrusted: false,
        };
        let proposed = s
            .propose(
                asked("weekday-summary", "0 7 * * 1-5"),
                chrono_tz::UTC,
                "chat-1",
                clean(),
                now(),
            )
            .unwrap();
        for (recorded, by, carried) in [
            // Auto, over outside content: carried whole, each leg as recorded.
            (Some(outside), Acceptance::Auto, Some(outside)),
            (Some(both), Acceptance::Auto, Some(both)),
            // No record is unknown: both legs.
            (None, Acceptance::Auto, Some(both)),
            // No outside content: the job starts clean, as it always did.
            (Some(clean()), Acceptance::Auto, None),
            (Some(private), Acceptance::Auto, None),
            // The owner read the prompt: that read is the gate.
            (Some(both), Acceptance::Owner, None),
            (None, Acceptance::Owner, None),
            // A hand this build cannot name read nothing it can vouch for.
            (Some(both), Acceptance::Unknown, Some(both)),
        ] {
            let mut p = proposed.clone();
            p.taint = recorded;
            let t = trigger_for(&p, by, now());
            assert_eq!(
                t.browse_refusal().is_none(),
                by == Acceptance::Owner,
                "recorded {recorded:?}, accepted by {by:?}"
            );
            assert_eq!(
                t.prompt_taint, carried,
                "recorded {recorded:?}, accepted by {by:?}"
            );
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn an_accepted_proposal_is_the_job_the_form_would_make_and_says_where_it_came_from() {
        let (s, dir) = store("trigger");
        let tz: Tz = "Europe/Lisbon".parse().unwrap();
        let p = s
            .propose(
                asked("weekday-summary", "0 7 * * 1-5"),
                tz,
                "chat-1",
                clean(),
                now(),
            )
            .unwrap();
        let t = trigger_for(&p, Acceptance::Auto, now());
        assert_eq!(t.name, "weekday-summary");
        assert_eq!(t.prompt, p.prompt);
        assert_eq!(t.description.as_deref(), Some("A weekday summary"));
        assert_eq!(t.timezone.as_deref(), Some("Europe/Lisbon"));
        assert_eq!(t.proposal.as_deref(), Some(p.id.as_str()));
        assert_eq!(t.accepted_by, Some(Acceptance::Auto));
        // Nothing a proposal cannot say is set: read-only, on, no tools, no
        // command, no workspace of the conversation's.
        assert_eq!(t.permission_mode, crate::config::PermissionMode::ReadOnly);
        assert!(t.enabled && t.tools.is_empty() && t.skills.is_empty());
        assert!(t.notify.is_none() && t.workspace.is_none() && t.provider.is_none());
        // Its conversation had read no outside content: its runs start clean.
        assert!(t.prompt_taint.is_none());
        assert!(t.validate().is_ok());
        let _ = std::fs::remove_dir_all(dir);
    }
}
