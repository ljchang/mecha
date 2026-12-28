//! `propose_job`: the model asks for a scheduled job to be set up.
//!
//! A proposal and nothing more (`crate::job_proposal`): the call writes one
//! record to the job proposal store and returns. Nothing is scheduled until
//! the proposal is accepted, and the accept — never this tool — writes the
//! trigger (`ASSISTANT-FOLLOW-THROUGH-DESIGN.md` §Jobs from the web, step 4).
//!
//! Registered where `propose_follow_up` is, as a part of that feature
//! (`Feature::ProposedJobs`), and refused at call time where the run has no
//! recorded conversation: an incognito chat's words are kept nowhere, and a
//! proposal is its words.

use super::{Capabilities, Tool, ToolCtx, ToolOutput};
use crate::agent::Taint;
use crate::clock::Clock;
use crate::job_proposal::{self, JobProposalStore};
use anyhow::Result;
use async_trait::async_trait;
use chrono_tz::Tz;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::Arc;

pub const NAME: &str = "propose_job";

/// How many coming runs the confirmation reads back.
const RUNS_SAID: usize = 3;

/// Stands in for the work directory an accepted job is given.
struct EmptyFolder(PathBuf);

impl EmptyFolder {
    fn new() -> Result<Self> {
        use std::os::unix::fs::DirBuilderExt;
        let dir = std::env::temp_dir().join(format!("mecha-check-{}", uuid::Uuid::new_v4()));
        std::fs::DirBuilder::new().mode(0o700).create(&dir)?;
        let mut folder = Self(dir);
        folder.0 = folder.0.canonicalize()?;
        Ok(folder)
    }
}

impl Drop for EmptyFolder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub struct ProposeJob {
    store: Arc<JobProposalStore>,
    /// The trigger store's root, read only to refuse a name already taken.
    triggers: PathBuf,
    clock: Arc<dyn Clock>,
    /// The owner's zone (`[agent] timezone`): what the cron line is read in.
    tz: Tz,
    checker: Option<super::code::Checker>,
}

impl ProposeJob {
    pub fn new(
        store: Arc<JobProposalStore>,
        triggers: PathBuf,
        clock: Arc<dyn Clock>,
        tz: Option<Tz>,
    ) -> Self {
        ProposeJob {
            checker: None,
            store,
            triggers,
            clock,
            // The Jobs form's fallback, so a proposal and a hand-made job
            // on one machine read their schedules in one zone.
            tz: tz.unwrap_or(chrono_tz::UTC),
        }
    }
    pub fn with_checker(mut self, checker: Option<super::code::Checker>) -> Self {
        self.checker = checker;
        self
    }

    fn checked(input: &Value) -> bool {
        input.get("watching").is_some()
            || input.get("program").is_some()
            || input.get("address").is_some()
    }

    async fn sample(&self, input: &Value, ctx: &ToolCtx) -> Result<job_proposal::ProposedCheck> {
        use anyhow::Context as _;
        let checker = self
            .checker
            .as_ref()
            .context("This run does not offer code mode.")?;
        let field = |key: &str| {
            input
                .get(key)
                .and_then(Value::as_str)
                .with_context(|| format!("A checked job needs `{key}` as text."))
        };
        let watching = field("watching")?.to_owned();
        let program = field("program")?.to_owned();
        let address = input
            .get("address")
            .map(|_| field("address").map(str::to_owned))
            .transpose()?;
        let mut check = crate::trigger::ScheduleCheck {
            watching,
            program,
            address,
        };
        check.normalize_address()?;
        job_proposal::ProposedCheck::validate_source(&check)?;
        // Tried where the job will run it. A file in this conversation's
        // folder would read well here and fail at every slot.
        let folder = EmptyFolder::new()?;
        let ctx = ToolCtx {
            workspace: folder.0.clone(),
            ..ctx.clone()
        };
        let reading = if let Some(address) = &check.address {
            if let Some(reach) = checker.proposal_reach(&ctx, address).await? {
                return Ok(job_proposal::ProposedCheck {
                    check,
                    reading: None,
                    reach,
                });
            }
            checker.stable_page(&check.program, address, &ctx).await
        } else {
            checker.stable_reading(&check.program, &ctx).await
        }
        .map_err(|e| {
            let why = e.to_string();
            if why.contains(crate::wait::Failure::LocalRead.reason()) {
                e.context(
                    "The check is tried in the job's own folder, which starts empty: a file \
                         in this conversation's folder is not in it, and `code` would still find \
                         it here",
                )
            } else {
                e
            }
        })?;
        Ok(job_proposal::ProposedCheck {
            check,
            reach: crate::wait::CheckReach::capture(&ctx, checker, &reading),
            reading: Some(reading),
        })
    }

    fn description_for(checks: bool) -> &'static str {
        if checks {
            return "Propose one read-only job for the user to accept. For a recurring time, give a plain schedule. For an ongoing watch, add both `watching` and `program` to run only on change. To continue a task once something happens use `wait_for` in that task. Each job starts fresh: give a stand-alone prompt. A watch and its job have only the check's available reads and their own work directory, which starts empty: no file from this conversation is in it. At most hourly. A watch's run is given what the check returned before and now, so do not copy the current state into `prompt`. For a web page the job has no fetch of its own and works from the two quoted texts. Auto needs a sampled page and waits for the user if the chat read both private and outside content. If the chat cannot fetch it without asking, it is tried on acceptance.";
        }
        "Propose a scheduled job — work that runs on its own on a repeating schedule, such as \
         a morning summary or a weekly check — when the user asks for something to recur. It \
         is only a proposal: the user accepts or rejects it, and nothing is scheduled until \
         they accept.\n\
         \n\
         Every run of a job starts fresh and has read none of this conversation, so `prompt` \
         must stand alone: say everything a run needs, in full, as a brief for someone who \
         was not here. A job reads; anything it would send is held as a draft for the user to \
         review. `schedule` is five cron fields (minute hour day-of-month month day-of-week) \
         in the user's timezone, at most once an hour. `name` is a short lowercase handle \
         (letters, digits, `-`, `_`), and `description` is one line the user will recognise \
         the job by. Do not propose a job for work that happens once, and propose at most one \
         per request."
    }

    fn schema_for(checks: bool) -> Value {
        let mut schema = json!({
            "type": "object",
            "properties": {
                "name": {
                    "type": "string",
                    "description": "A short lowercase handle, e.g. weekday-summary."
                },
                "description": {
                    "type": "string",
                    "description": "What the job is, in one line."
                },
                "prompt": {
                    "type": "string",
                    "description": "What each run is asked. It must stand alone."
                },
                "schedule": {
                    "type": "string",
                    "description": "Five cron fields in the user's timezone, e.g. 0 7 * * 1-5."
                }
            },
            "required": ["name", "description", "prompt", "schedule"]
        });
        if checks {
            schema["properties"]["watching"] = json!({"type":"string", "minLength":1,
                "description":"For an ongoing watch, one line saying what the program watches, at most 300 characters."});
            schema["properties"]["address"] = json!({"type":"string",
                "description":"The one https page to watch, exactly, at most 500 characters. `page` is the decoded body with HTML and links, as you saw it if you opened this address. `page_text` is the extracted text, identical to `page` for non-HTML. No login or JavaScript."});
            // Measured on Qwen4 (2026-12-23), each check run against made-up
            // data: with "holding only what matters" it hashed the state or
            // kept its own copy to diff, and 1 of 16 was usable; with these
            // words 16 of 16, half of them on a request they were not tuned on.
            schema["properties"]["program"] = json!({"type":"string", "minLength":1,
                "description":"Code mode Python, up to 8192 bytes. Use up to eight plain file or MCP reads, no models or library. End with a string expression of 1–2000 characters, the same each time nothing has changed: no clock, no whole page. The user reads this text before accepting, and a run is given the text before and after a change, so return what is there now, one short sorted line per item, not a hash or a count, and not only what is new: the comparison is made for you. Do not catch a failed read: it has to fail, or it looks like a change. Import what you use (`json`, `re`), and make the last line the expression itself, not an if. Tried twice now."});
        }
        schema
    }
}

#[async_trait]
impl Tool for ProposeJob {
    fn name(&self) -> &str {
        "propose_job"
    }

    fn description(&self) -> &str {
        Self::description_for(self.checker.is_some())
    }

    fn input_schema(&self) -> Value {
        Self::schema_for(self.checker.is_some())
    }

    fn spec_without_checks(&self) -> crate::message::ToolSpec {
        crate::message::ToolSpec {
            name: self.name().into(),
            description: Self::description_for(false).into(),
            input_schema: Self::schema_for(false),
        }
    }

    fn hosts_programs(&self) -> bool {
        self.checker.is_some()
    }

    /// Available while planning. Each sample read still takes the live
    /// gate and cannot prompt for additional access.
    fn read_only(&self) -> bool {
        true
    }

    fn capabilities(&self) -> Capabilities {
        self.checker
            .as_ref()
            .map_or_else(Capabilities::default, super::code::Checker::capabilities)
    }

    fn capabilities_for(&self, input: &Value) -> Capabilities {
        if Self::checked(input) {
            let mut caps = self.capabilities();
            caps.untrusted_input |= input.get("address").is_some();
            caps
        } else {
            Capabilities::default()
        }
    }

    fn effect(&self) -> Option<crate::tool::effect::Effect> {
        Some(crate::tool::effect::Effect::StoreWrite)
    }

    async fn call(&self, input: Value, ctx: &ToolCtx) -> Result<ToolOutput> {
        const INSTEAD: &str = "Tell the user the schedule and the prompt instead; they can make \
                               the job in Autopilot → Schedules.";
        let Some(session) = ctx.recorded_session.as_deref().filter(|s| !s.is_empty()) else {
            return Ok(ToolOutput::err(format!(
                "This conversation is not recorded, so nothing it proposes is kept either. \
                 {INSTEAD}"
            )));
        };
        if input.get("project").is_some() {
            return Ok(ToolOutput::err(
                "Only the owner can choose a project for a schedule.",
            ));
        }
        let field = |key: &str| input.get(key).and_then(Value::as_str).unwrap_or("");
        let now = self.clock.now();
        let mut asked = match job_proposal::admit(
            field("name"),
            field("description"),
            field("prompt"),
            field("schedule"),
            self.tz,
            now,
        ) {
            Ok(asked) => asked,
            Err(e) => return Ok(ToolOutput::err(e)),
        };
        // A name already a job cannot be accepted, and said now the model
        // can pick another. Checked again at the accept, which is the one
        // that counts: a job may be made between the two.
        if self.triggers.join(format!("{}.toml", asked.name)).exists() {
            return Ok(ToolOutput::err(format!(
                "A job named `{}` already exists. Propose this one under another name, or tell \
                 the user that job can be edited in Autopilot → Schedules.",
                asked.name
            )));
        }
        // For a page, dispatch has settled earlier siblings and stamped
        // the live taint. Capture it before either sample. Other proposals
        // keep the ordinary pre-batch authorship stamp.
        let taint = ctx.recorded_taint.unwrap_or(Taint {
            private: true,
            untrusted: true,
        });
        if Self::checked(&input) {
            asked.check = match self.sample(&input, ctx).await {
                Ok(sample) => Some(sample),
                Err(e) => return Ok(ToolOutput::err(format!("Job not proposed. {e:#}"))),
            };
        }
        match self.store.propose(asked, self.tz, session, taint, now) {
            Ok(p) => {
                let runs: Vec<String> = p
                    .next_runs(now, RUNS_SAID)
                    .iter()
                    .map(|t| {
                        t.with_timezone(&self.tz)
                            .format("%a %b %-d %H:%M")
                            .to_string()
                    })
                    .collect();
                let hold = p.page_hold();
                let decision = match hold {
                    Some(hold) => hold.reason(),
                    None if p.watches_page() => {
                        "The user's auto setting may accept this watch when the run finishes."
                    }
                    None => "The user accepts or rejects it; nothing is scheduled until they do.",
                };
                let mut out = ToolOutput::ok(format!(
                    "Proposed job `{}` ({}): \"{}\". On `{}` it would next {} {} ({}). {decision}",
                    p.name,
                    job_proposal::short(&p.id),
                    p.description,
                    p.schedule,
                    if p.check.is_some() { "check" } else { "run" },
                    runs.join(", "),
                    p.timezone
                ));
                if let Some(sample) = p.check {
                    if let Some(reading) = sample.reading {
                        out.content.push_str(&format!("\nnow: {}", reading.text));
                        out.external = reading.taint.untrusted;
                    } else {
                        if hold != Some(job_proposal::PageHold::Untried) {
                            out.content.push('\n');
                            out.content
                                .push_str(job_proposal::PageHold::Untried.reason());
                        }
                        out.content.push_str("\nThe program was NOT tried on the page, so do not claim it works. If you can, open the address in this chat and test the program with `code` on the body you read.");
                    }
                }
                Ok(out)
            }
            // A store that cannot be written is said, never reported as
            // proposed: the user would wait for a job nobody recorded.
            Err(e) => Ok(ToolOutput::err(format!(
                "The job could not be proposed ({e:#}). {INSTEAD}"
            ))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clock::FixedClock;

    struct Scratch(std::path::PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn tool() -> (Scratch, Arc<JobProposalStore>, ProposeJob) {
        let dir = std::env::temp_dir().join(format!("propose-job-tool-{}", uuid::Uuid::new_v4()));
        let store = Arc::new(JobProposalStore::open(dir.join("job-proposals")).unwrap());
        std::fs::create_dir_all(dir.join("triggers")).unwrap();
        let clock = Arc::new(FixedClock("2026-12-07T12:00:00Z".parse().unwrap()));
        let t = ProposeJob::new(
            Arc::clone(&store),
            dir.join("triggers"),
            clock,
            Some("America/New_York".parse().unwrap()),
        );
        (Scratch(dir), store, t)
    }

    fn ctx(session: Option<&str>, taint: Option<Taint>) -> ToolCtx {
        ToolCtx {
            recorded_session: session.map(String::from),
            recorded_taint: taint,
            workspace: "/tmp/w".into(),
            ..ToolCtx::default()
        }
    }

    fn weekday_summary() -> Value {
        json!({
            "name": "weekday-summary",
            "description": "A weekday summary",
            "prompt": "Summarise what changed on the board since yesterday.",
            "schedule": "0 7 * * 1-5",
        })
    }

    #[tokio::test]
    async fn plain_schema_and_refusal_without_code() {
        let (_d, store, t) = tool();
        let old = json!({
            "type":"object","properties":{
            "name":{"type":"string","description":"A short lowercase handle, e.g. weekday-summary."},
            "description":{"type":"string","description":"What the job is, in one line."},
            "prompt":{"type":"string","description":"What each run is asked. It must stand alone."},
            "schedule":{"type":"string","description":"Five cron fields in the user's timezone, e.g. 0 7 * * 1-5."}
            },"required":["name","description","prompt","schedule"]
        });
        assert_eq!(
            serde_json::to_vec(&t.input_schema()).unwrap(),
            serde_json::to_vec(&old).unwrap()
        );
        assert!(!t.hosts_programs());
        for key in ["watching", "program"] {
            let mut input = weekday_summary();
            input[key] = json!("something");
            let out = t.call(input, &ctx(Some("s"), None)).await.unwrap();
            assert!(out.is_error && out.content.contains("code mode"));
        }
        assert!(store.items().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_chat_cannot_file_a_schedule_under_a_project() {
        let (_dir, store, tool) = tool();
        let mut input = weekday_summary();
        input["project"] = json!("proj-basket");
        let out = tool.call(input, &ctx(Some("s"), None)).await.unwrap();
        assert!(out.is_error && out.content.contains("project"));
        assert!(store.items().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_proposal_is_recorded_with_its_conversation_and_no_job_is_made() {
        let (d, store, t) = tool();
        let out = t
            .call(
                weekday_summary(),
                &ctx(Some("sess-a"), Some(Taint::default())),
            )
            .await
            .unwrap();
        assert!(!out.is_error, "{}", out.content);
        // Spelled as a literal in `name()` for the replay classifier's
        // source scan; the constant callers use must agree with it.
        assert_eq!(t.name(), NAME);
        let items = store.items().unwrap();
        assert_eq!(items.len(), 1);
        let p = &items[0];
        assert_eq!(p.session_id, "sess-a");
        assert_eq!(p.status, job_proposal::PROPOSED);
        assert_eq!(p.timezone, "America/New_York");
        assert!(p.job.is_none() && !p.armed());
        // The model is read back what it scheduled, in the owner's zone:
        // 07:00 in New York the next three weekdays.
        assert!(
            out.content
                .contains("Tue Dec 8 07:00, Wed Dec 9 07:00, Thu Dec 10 07:00 (America/New_York)"),
            "{}",
            out.content
        );
        assert!(out.content.contains("nothing is scheduled"));
        // Nothing was written beside the proposal: no trigger, no work
        // directory.
        assert_eq!(std::fs::read_dir(d.0.join("triggers")).unwrap().count(), 0);
    }

    #[tokio::test]
    async fn no_recorded_conversation_is_refused_and_nothing_is_stored() {
        let (_d, store, t) = tool();
        let out = t.call(weekday_summary(), &ctx(None, None)).await.unwrap();
        assert!(out.is_error);
        assert!(
            out.content.contains("Autopilot → Schedules"),
            "{}",
            out.content
        );
        assert!(store.items().unwrap().is_empty());
    }

    #[tokio::test]
    async fn an_unstamped_taint_is_recorded_as_full_taint_and_a_batchs_is_not_the_conversations() {
        let (_d, store, t) = tool();
        let out = t
            .call(weekday_summary(), &ctx(Some("s"), None))
            .await
            .unwrap();
        assert!(!out.is_error, "{}", out.content);
        let taint = store.items().unwrap()[0].taint.unwrap();
        assert!(taint.private && taint.untrusted);

        let mut other = weekday_summary();
        other["name"] = json!("another");
        let c = ToolCtx {
            taint: Some(Taint {
                private: true,
                untrusted: true,
            }),
            ..ctx(Some("s"), Some(Taint::default()))
        };
        let out = t.call(other, &c).await.unwrap();
        assert!(!out.is_error, "{}", out.content);
        let p = store
            .items()
            .unwrap()
            .into_iter()
            .find(|p| p.name == "another")
            .unwrap();
        assert_eq!(p.taint, Some(Taint::default()));
        assert!(!p.armed());
    }

    #[tokio::test]
    async fn what_cannot_be_a_job_is_refused_in_words_and_nothing_is_stored() {
        let (d, store, t) = tool();
        let c = ctx(Some("s"), Some(Taint::default()));
        let with = |key: &str, value: Value| {
            let mut v = weekday_summary();
            v[key] = value;
            v
        };
        for bad in [
            json!({}),
            with("name", json!("Weekday Summary")),
            with("name", json!("../../etc/cron")),
            with("description", json!("")),
            with("prompt", json!("  ")),
            with("prompt", json!(null)),
            with("schedule", json!("every weekday at seven")),
            with("schedule", json!("*/10 * * * *")),
        ] {
            let out = t.call(bad.clone(), &c).await.unwrap();
            assert!(out.is_error, "{bad} was accepted");
        }
        assert!(store.items().unwrap().is_empty());

        // A name that is already a job is said, so the model can pick another.
        std::fs::write(d.0.join("triggers").join("weekday-summary.toml"), "").unwrap();
        let out = t.call(weekday_summary(), &c).await.unwrap();
        assert!(out.is_error);
        assert!(out.content.contains("already exists"), "{}", out.content);
        assert!(store.items().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_zone_nobody_set_is_utc_as_the_jobs_form_has_it() {
        let dir = std::env::temp_dir().join(format!("propose-job-tool-{}", uuid::Uuid::new_v4()));
        let _d = Scratch(dir.clone());
        let store = Arc::new(JobProposalStore::open(dir.join("job-proposals")).unwrap());
        let clock = Arc::new(FixedClock("2026-12-07T12:00:00Z".parse().unwrap()));
        let t = ProposeJob::new(Arc::clone(&store), dir.join("triggers"), clock, None);
        let out = t
            .call(weekday_summary(), &ctx(Some("s"), Some(Taint::default())))
            .await
            .unwrap();
        assert!(!out.is_error, "{}", out.content);
        assert_eq!(store.items().unwrap()[0].timezone, "UTC");
    }
}
