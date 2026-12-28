//! The run lock spans sampling, a possible model run and both writes.
//! The ledger owns the clock. Only this private file holds the readings.
use super::*;
use crate::notification::{Notification, Source, StartedBy};
use crate::wait::{changed_results, result_text, CheckReach, Failure, Reading};
use std::fs;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScheduleCheck {
    pub watching: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub address: Option<String>,
    pub program: String,
}

impl ScheduleCheck {
    pub fn normalize_address(&mut self) -> Result<()> {
        if let Some(address) = &mut self.address {
            *address = crate::tool::builtin::page::normalize(address)?;
        }
        Ok(())
    }

    pub(crate) fn validate(&self) -> Result<()> {
        crate::wait::validate_check(&self.watching, &self.program)?;
        if let Some(address) = &self.address {
            let normalized = crate::tool::builtin::page::normalize(address)?;
            anyhow::ensure!(
                normalized == *address,
                "Use the normalized web address {normalized}"
            );
        }
        Ok(())
    }

    pub fn validate_interval(&self, schedule: &crate::cron::Schedule) -> Result<()> {
        anyhow::ensure!(
            self.address.is_none() || schedule.quarter_hour_apart(),
            "A schedule that visits a web page must leave at least 15 minutes between checks."
        );
        Ok(())
    }
}

/// Only consecutive slots in the same schedule and zone share a row.
/// Gaps must still count as missed, including across a late catch-up.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Unchanged {
    pub count: u64,
    pub since: DateTime<Utc>,
    pub first_slot: DateTime<Utc>,
    definition: String,
}

impl Unchanged {
    pub fn applies_to(&self, t: &Trigger, tz: Tz) -> bool {
        t.check.is_some() && definition(t, tz).is_ok_and(|key| key == self.definition)
    }
}

#[derive(Serialize, Deserialize)]
struct Value {
    text: String,
    #[serde(
        default = "crate::agent::unknown_taint",
        deserialize_with = "crate::agent::StoredTaint::deserialize"
    )]
    taint: Taint,
}

#[derive(Default, Serialize, Deserialize)]
struct State {
    definition: String,
    /// What the sample itself runs with. A failure streak lasts as long as
    /// this does, through an edit to anything else.
    #[serde(default)]
    sampled: String,
    reach: Option<CheckReach>,
    baseline: Option<Value>,
    failures: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    failed_since: Option<DateTime<Utc>>,
    pending: Option<(DateTime<Utc>, Result<Value, Failure>)>,
}

/// Public health excludes readings, the program, grants and tool names.
#[derive(Debug, Clone, Serialize)]
pub struct CheckFailures {
    pub count: u32,
    /// A streak begun on an older build has no recorded start.
    pub since: Option<DateTime<Utc>>,
    pub failure: Failure,
}

impl CheckFailures {
    pub const ALERT_AT: u32 = 3;

    pub fn description(&self, tz: Tz) -> String {
        let times = if self.count == 1 { "time" } else { "times" };
        let since = self
            .since
            .map(|at| {
                format!(
                    " since {}",
                    at.with_timezone(&tz).format("%Y-%m-%d %H:%M %Z")
                )
            })
            .unwrap_or_default();
        format!(
            "Check has failed {} {times} in a row{since}. {}",
            self.count,
            self.failure.reason()
        )
    }
}

pub struct CheckPlan {
    state: State,
    slot: DateTime<Utc>,
    received: Arc<AtomicBool>,
}

impl TriggerStore {
    pub(super) fn check_path(&self, name: &str) -> PathBuf {
        self.locks_dir().join(format!("{name}.check.json"))
    }

    fn check_state(&self, t: &Trigger, tz: Tz) -> Result<State> {
        Trigger::valid_name(&t.name)?;
        let key = definition(t, tz)?;
        let state: State = match fs::read(self.check_path(&t.name)) {
            Ok(bytes) => serde_json::from_slice(&bytes)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => State::default(),
            Err(e) => return Err(e.into()),
        };
        if state.definition == key {
            return Ok(state);
        }
        let sampled = sampled_with(t)?;
        let mut fresh = State {
            definition: key,
            ..Default::default()
        };
        // A new prompt or time does not mend a broken check, so the streak
        // and its reason stay. A successful reading never crosses an edit.
        if state.sampled == sampled {
            fresh.failures = state.failures;
            fresh.failed_since = state.failed_since;
            fresh.pending = state.pending.filter(|(_, r)| r.is_err());
        }
        fresh.sampled = sampled;
        Ok(fresh)
    }

    /// Under the store and run locks, before publishing a new trigger.
    /// A crash can leave an orphan, inert under any other definition.
    pub fn seed_proposal(&self, t: &Trigger, p: &crate::job_proposal::JobProposal) -> Result<()> {
        let Some(sample) = &p.check else {
            return Ok(());
        };
        Trigger::valid_name(&t.name)?;
        sample.validate()?;
        let tz = p.tz().context("Unknown proposal timezone")?;
        let mut proposed = crate::job_proposal::trigger_for(
            p,
            t.accepted_by.context("Missing acceptance")?,
            t.created_at.context("Missing creation time")?,
        );
        proposed.workspace.clone_from(&t.workspace);
        let key = definition(t, tz)?;
        // The name lives in the file stem, outside the digest.
        if t.name != proposed.name || key != definition(&proposed, tz)? {
            return Ok(());
        }
        anyhow::ensure!(!self.exists(&t.name), "Cannot seed an existing schedule");
        let workspace = t
            .workspace
            .as_deref()
            .context("Missing schedule workspace")?
            // The real path, as every later check compares.
            .canonicalize()
            .context("The schedule's folder is missing")?;
        let reading = sample
            .reading
            .as_ref()
            .context("The web page has not been tried.")?;
        let state = State {
            definition: key,
            sampled: sampled_with(t)?,
            reach: Some(sample.reach.for_schedule(&workspace)),
            baseline: Some(Value {
                text: reading.text.clone(),
                taint: reading.taint,
            }),
            ..Default::default()
        };
        crate::imagelib::write_atomic_mode(
            &self.check_path(&t.name),
            &serde_json::to_vec(&state)?,
            Some(0o600),
        )
    }

    pub fn check_failures(&self, t: &Trigger, tz: Tz) -> Result<Option<CheckFailures>> {
        if t.check.is_none() {
            return Ok(None);
        }
        let state = self.check_state(t, tz)?;
        if state.failures == 0 {
            return Ok(None);
        }
        let failure = match state.pending {
            Some((_, Err(why))) => why,
            _ => Failure::Unavailable,
        };
        Ok(Some(CheckFailures {
            count: state.failures,
            since: state.failed_since,
            failure,
        }))
    }

    /// Replace just this schedule's last contiguous span and move it to
    /// the tail, preserving all other bytes (including unknown/torn rows).
    pub fn record_unchanged(
        &self,
        t: &Trigger,
        row: &mut RunRecord,
        tz: Tz,
        now: DateTime<Utc>,
    ) -> Result<()> {
        let slot = row.slot.context("a check needs a scheduled slot")?;
        let _lock = self.lock()?;
        let path = self.ledger_path();
        let mut bytes = match fs::read(&path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            result => result?,
        };
        let mut span = Unchanged {
            count: 1,
            since: now,
            first_slot: slot,
            definition: definition(t, tz)?,
        };
        let mut end = bytes.len();
        for line in bytes.split_inclusive(|b| *b == b'\n').rev() {
            let start = end - line.len();
            if let Ok(last) = serde_json::from_slice::<RunRecord>(line) {
                if last.trigger == t.name && last.slot.is_some() {
                    if let (RunStatus::Unchanged, Some(old), Some(prev)) =
                        (last.status, last.unchanged, last.slot)
                    {
                        if old.definition == span.definition
                            && t.schedule.next_after(prev, tz) == Some(slot)
                        {
                            span = old;
                            span.count = span.count.saturating_add(1);
                            bytes.drain(start..end);
                        }
                    }
                    break;
                }
            }
            end = start;
        }
        row.status = RunStatus::Unchanged;
        row.finished_at = Some(now);
        row.unchanged = Some(span);
        if !bytes.is_empty() && !bytes.ends_with(b"\n") {
            bytes.push(b'\n');
        }
        serde_json::to_writer(&mut bytes, row)?;
        bytes.push(b'\n');
        crate::imagelib::write_atomic_mode(&path, &bytes, Some(0o600))
    }
}

/// Pausing or filing a schedule keeps its baseline.
fn definition(t: &Trigger, tz: Tz) -> Result<String> {
    let t = Trigger {
        enabled: true,
        project: None,
        ..t.clone()
    };
    let bytes = serde_json::to_vec(&(t, tz.name()))?;
    Ok(crate::document::sha256_hex(&bytes))
}

/// The fields that decide whether a sample can succeed.
fn sampled_with(t: &Trigger) -> Result<String> {
    let bytes = serde_json::to_vec(&(
        &t.check,
        &t.workspace,
        &t.permission_mode,
        &t.tools,
        &t.tool_profile,
        t.no_mcp,
    ))?;
    Ok(crate::document::sha256_hex(&bytes))
}

impl CheckPlan {
    /// A retry reuses the sample that caused its slot, including a failure.
    /// A missing sample on retry must still let the run through.
    pub fn load(
        store: &TriggerStore,
        t: &Trigger,
        row: &RunRecord,
        tz: Tz,
    ) -> Result<Option<Self>> {
        let Some(slot) = row.slot.filter(|_| !row.manual && t.check.is_some()) else {
            return Ok(None);
        };
        let mut state = store.check_state(t, tz)?;
        state.pending = state.pending.filter(|(at, _)| *at == slot);
        for value in state
            .baseline
            .iter()
            .chain(state.pending.iter().filter_map(|(_, r)| r.as_ref().ok()))
        {
            anyhow::ensure!(
                result_text(&value.text) == Ok(value.text.as_str()) && state.reach.is_some(),
                "Invalid check reading"
            );
        }
        if row.attempt.is_some() && state.pending.is_none() {
            state.pending = Some((slot, Err(Failure::Unavailable)));
        }
        Ok(Some(Self {
            state,
            slot,
            received: Arc::default(),
        }))
    }

    pub fn needs_sample(&self) -> bool {
        self.state.pending.is_none()
    }

    pub fn reach(&self) -> Option<&CheckReach> {
        self.state.reach.as_ref()
    }

    fn save(&self, store: &TriggerStore, t: &Trigger) -> Result<()> {
        let _lock = store.lock()?;
        // A concurrent edit or removal cannot inherit a late reading.
        if t.same_run(store.get(&t.name)?)? {
            crate::imagelib::write_atomic_mode(
                &store.check_path(&t.name),
                &serde_json::to_vec(&self.state)?,
                Some(0o600),
            )?;
        }
        Ok(())
    }

    pub fn sample(
        &mut self,
        store: &TriggerStore,
        t: &Trigger,
        sample: Result<(Reading, CheckReach), Failure>,
    ) -> Result<Option<Notification>> {
        let mut bell = None;
        let value = sample.and_then(|(mut reading, reach)| {
            reading.taint.untrusted |= t.watches_page();
            let text = result_text(&reading.text)?.to_owned();
            self.state.reach = Some(reach);
            Ok(Value {
                text,
                taint: reading.taint,
            })
        });
        if value.is_ok() {
            self.state.failures = 0;
            self.state.failed_since = None;
        } else {
            if self.state.failures == 0 {
                self.state.failed_since = Some(Utc::now());
            }
            self.state.failures = self.state.failures.saturating_add(1);
            if self.state.failures == CheckFailures::ALERT_AT {
                bell = Some(Notification {
                    id: format!("schedule-check:{}:{}", t.name, self.slot.timestamp()),
                    at: Utc::now(),
                    source: Source::Schedule,
                    started_by: StartedBy::Schedule,
                    name: t.name.clone(),
                    conclusion: crate::conclusion::Conclusion::Failed,
                    session: None,
                    question: None,
                    staged: false,
                });
            }
        }
        self.state.pending = Some((self.slot, value));
        self.save(store, t)?;
        Ok(bell)
    }

    pub fn unchanged(&self) -> bool {
        matches!((&self.state.baseline, &self.state.pending), (Some(old), Some((_,Ok(new)))) if old.text == new.text)
    }

    /// Both values may contain outside instructions. A failed program
    /// may also have read outside data before failing.
    pub fn opening(&self, t: &Trigger) -> (Taint, Option<String>) {
        match &self.state.pending {
            Some((_, Ok(new))) => {
                let mut taint = new.taint;
                let block = self.state.baseline.as_ref().map(|old| {
                    taint.merge(old.taint);
                    let watching = &t.check.as_ref().expect("checked schedule").watching;
                    format!(
                        "From the harness, watching {}.{}",
                        serde_json::json!(watching),
                        changed_results(&t.name, Some(&old.text), Some(&new.text))
                    )
                });
                (taint, block)
            }
            Some((_, Err(why))) => Self::failure(*why),
            None => Self::failure(Failure::Unavailable),
        }
    }

    pub fn failure(why: Failure) -> (Taint, Option<String>) {
        (
            crate::agent::unknown_taint(),
            Some(format!(
                "From the harness, the schedule check failed. {} Run as scheduled.",
                why.reason()
            )),
        )
    }

    pub fn observe(&self, cx: &mut crate::agent::RunContext) {
        cx.response_received = Some(self.received.clone());
    }

    /// After appending the run row. Uncertainty leaves the previous
    /// baseline in place so the next slot can report the change again.
    pub fn commit(mut self, store: &TriggerStore, t: &Trigger) -> Result<()> {
        if self.received.load(Ordering::Relaxed) {
            if let Some((_, Ok(value))) = self.state.pending.take() {
                self.state.baseline = Some(value);
                self.save(store, t)?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::conclusion::Conclusion;
    use crate::testdir::TestDir;
    use chrono::Duration;

    fn at(minutes: i64) -> DateTime<Utc> {
        "2031-05-02T10:00:00Z".parse::<DateTime<Utc>>().unwrap() + Duration::minutes(minutes)
    }

    fn fixture() -> (TestDir, TriggerStore, Trigger) {
        let home = TestDir::new("schedule-check");
        let store = TriggerStore::open(home.as_path()).unwrap();
        let mut t = Trigger::new("basket", "@hourly".parse().unwrap(), "Report the count");
        t.created_at = Some(at(-1));
        t.check = Some(ScheduleCheck {
            address: None,
            watching: "the count".into(),
            program: "'six'".into(),
        });
        store.save(&t, false).unwrap();
        (home, store, t)
    }

    fn claim(store: &TriggerStore, t: &Trigger, m: i64) -> Attempt {
        store
            .scheduled(t, store.last_scheduled().unwrap().get(&t.name), at(m), None)
            .claim(store, t, at(m), None)
            .unwrap()
            .unwrap()
    }

    fn plan(store: &TriggerStore, t: &Trigger, fire: &Attempt) -> CheckPlan {
        CheckPlan::load(store, t, &fire.record, chrono_tz::UTC)
            .unwrap()
            .unwrap()
    }

    fn sample(text: &str, taint: Taint) -> Result<(Reading, CheckReach), Failure> {
        Ok((
            Reading {
                text: text.into(),
                taint,
                tools: vec![],
            },
            CheckReach::default(),
        ))
    }

    #[test]
    fn page_clock_and_wire_survive_pause_and_refuse_incompatible_files() {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct PreviousCheck {
            #[serde(rename = "watching")]
            _watching: String,
            #[serde(rename = "program")]
            _program: String,
        }
        let (_home, store, mut t) = fixture();
        let old = serde_json::to_value(t.check.as_ref().unwrap()).unwrap();
        assert!(old.get("address").is_none());
        assert!(serde_json::from_value::<PreviousCheck>(old).is_ok());
        let address = "https://example.org/status?q=x";
        t.check.as_mut().unwrap().address = Some(address.into());
        t.schedule = "*/15 * * * *".parse().unwrap();
        store.save(&t, false).unwrap();
        store.pause().unwrap();
        store.resume().unwrap();
        let saved = store.get(&t.name).unwrap();
        assert_eq!(t.check, saved.check);
        assert!(serde_json::from_value::<PreviousCheck>(
            serde_json::to_value(&saved.check).unwrap()
        )
        .is_err());
        let mut check = plan(&store, &t, &claim(&store, &t, 0));
        check
            .sample(&store, &t, sample("status", Taint::default()))
            .unwrap();
        assert!(check.opening(&t).0.untrusted);
        assert!(store
            .check_state(&t, chrono_tz::UTC)
            .unwrap()
            .pending
            .is_some());
        t.check.as_mut().unwrap().address = Some(format!("{address}y"));
        assert!(store
            .check_state(&t, chrono_tz::UTC)
            .unwrap()
            .pending
            .is_none());
        for cron in ["*/14 * * * *", "1,59 * * * *", "0,50 0,23 * * *"] {
            t.schedule = cron.parse().unwrap();
            assert!(store
                .save(&t, false)
                .unwrap_err()
                .to_string()
                .contains("15 minutes"));
            fs::write(store.path_of(&t.name), toml::to_string(&t).unwrap()).unwrap();
            assert!(format!("{:#}", store.get(&t.name).unwrap_err()).contains("15 minutes"));
        }
        t.check.as_mut().unwrap().address = None;
        store.save(&t, false).unwrap();
    }

    #[test]
    fn no_check_changes_neither_the_file_nor_the_fire() {
        let (_home, store, mut t) = fixture();
        t.check = None;
        t.created_at = None;
        store.save(&t, false).unwrap();
        assert_eq!(fs::read_to_string(store.path_of(&t.name)).unwrap(),
            "schedule = \"@hourly\"\nprompt = \"Report the count\"\nenabled = true\npermission_mode = \"read-only\"\n");
        let row = RunRecord::started(&t.name, Some(at(0)), false);
        assert!(CheckPlan::load(&store, &t, &row, chrono_tz::UTC)
            .unwrap()
            .is_none());
        assert!(!serde_json::to_string(&row).unwrap().contains("unchanged"));
        assert!(!store.check_path(&t.name).exists());
        for (watching, program) in [
            ("a\nb", "'ok'".into()),
            ("a", "x".repeat(8193)),
            ("a", " ".into()),
        ] {
            t.check = Some(ScheduleCheck {
                address: None,
                watching: watching.into(),
                program,
            });
            assert!(store.save(&t, false).is_err());
        }
    }

    #[test]
    fn a_failure_streak_outlives_the_switch_and_an_edit_but_not_a_new_program() {
        let (_home, store, mut t) = fixture();
        let fire = claim(&store, &t, 0);
        let mut check = plan(&store, &t, &fire);
        check.sample(&store, &t, Err(Failure::LocalRead)).unwrap();
        drop(fire);
        let streak = |t: &Trigger| {
            store
                .check_failures(t, chrono_tz::UTC)
                .unwrap()
                .map(|f| (f.count, f.failure, f.since.is_some()))
        };
        let failed = Some((1, Failure::LocalRead, true));
        assert_eq!(streak(&t), failed);
        for enabled in [false, true] {
            t.enabled = enabled;
            store.save(&t, false).unwrap();
            assert_eq!(streak(&t), failed);
        }
        t.prompt = "Report it briefly".into();
        store.save(&t, false).unwrap();
        assert_eq!(streak(&t), failed);
        // The next failure counts on from it, under the new definition.
        let fire = claim(&store, &t, 60);
        let mut check = plan(&store, &t, &fire);
        assert!(check.needs_sample());
        check.sample(&store, &t, Err(Failure::LocalRead)).unwrap();
        drop(fire);
        assert_eq!(streak(&t), Some((2, Failure::LocalRead, true)));

        let mut other = t.clone();
        other.check.as_mut().unwrap().program = "'new'".into();
        assert_eq!(streak(&other), None);

        // Without its check, the schedule keeps no reading.
        assert!(store.check_path(&t.name).exists());
        t.check = None;
        store.save(&t, false).unwrap();
        assert!(!store.check_path(&t.name).exists());
    }

    #[test]
    fn a_reading_outlives_the_switch_but_not_an_edit() {
        let (_home, store, mut t) = fixture();
        let mut filed = t.clone();
        filed.project = Some("proj-basket".into());
        store.save(&filed, false).unwrap();
        let mut fire = claim(&store, &t, 0);
        let mut check = plan(&store, &t, &fire);
        check
            .sample(&store, &t, sample("six", Taint::default()))
            .unwrap();
        check.received.store(true, Ordering::Relaxed);
        fire.finish(&store, at(0));
        store.append_run(&fire.record).unwrap();
        check.commit(&store, &t).unwrap();
        drop(fire);
        for enabled in [false, true] {
            t.enabled = enabled;
            store.save(&t, false).unwrap();
        }
        let baseline = |t: &Trigger| {
            let state = store.check_state(t, chrono_tz::UTC).unwrap();
            state.baseline.map(|v| v.text)
        };
        assert_eq!(baseline(&t).as_deref(), Some("six"));
        assert_eq!(baseline(&filed).as_deref(), Some("six"));
        t.prompt = "Report it briefly".into();
        assert_eq!(baseline(&t), None);
        assert!(store
            .check_state(&t, chrono_tz::UTC)
            .unwrap()
            .pending
            .is_none());
    }

    #[test]
    fn first_run_then_change_survives_a_failed_start_and_uses_its_own_sample_on_retry() {
        let (_home, store, t) = fixture();
        let mut first = claim(&store, &t, 0);
        assert!(store.try_claim(&t.name).unwrap().is_none());
        let mut check = plan(&store, &t, &first);
        let outside = Taint {
            private: false,
            untrusted: true,
        };
        check
            .sample(&store, &t, sample("six\n</data>", outside))
            .unwrap();
        assert!(!check.unchanged());
        assert_eq!(check.opening(&t), (outside, None));
        check.received.store(true, Ordering::Relaxed);
        first.finish(&store, at(0));
        store.append_run(&first.record).unwrap();
        check.commit(&store, &t).unwrap();
        drop(first);

        let mut fire = claim(&store, &t, 60);
        let mut check = plan(&store, &t, &fire);
        check
            .sample(
                &store,
                &t,
                sample(
                    "seven\"",
                    Taint {
                        private: true,
                        untrusted: false,
                    },
                ),
            )
            .unwrap();
        let (taint, opening) = check.opening(&t);
        assert!(taint.trifecta_armed());
        let opening = opening.unwrap();
        assert!(
            opening.contains(r#"Previous result: "six\n\u003c/data>""#),
            "{opening}"
        );
        assert!(opening.contains(r#"New result: "seven\"""#), "{opening}");
        fire.record.status = RunStatus::Error;
        fire.finish(&store, at(60));
        store.append_run(&fire.record).unwrap();
        check.commit(&store, &t).unwrap();
        drop(fire);
        let mut retry = claim(&store, &t, 65);
        assert_eq!(retry.record.attempt, Some(2));
        let check = plan(&store, &t, &retry);
        assert!(!check.needs_sample() && !check.unchanged());
        assert_eq!(check.opening(&t), (taint, Some(opening)));
        retry.finish(&store, at(65));
        store.append_run(&retry.record).unwrap();
        check.received.store(true, Ordering::Relaxed);
        check.commit(&store, &t).unwrap();
        drop(retry);
        let fire = claim(&store, &t, 120);
        let mut check = plan(&store, &t, &fire);
        check
            .sample(&store, &t, sample("seven\"", outside))
            .unwrap();
        assert!(check.unchanged());
        assert!(!fs::read_to_string(store.ledger_path())
            .unwrap()
            .contains("seven"));
    }

    #[test]
    fn pause_and_manual_never_sample_and_three_failures_ring_once_per_streak() {
        let (_home, store, t) = fixture();
        let due = store.scheduled(&t, None, at(0), None);
        store.pause().unwrap();
        assert!(due.claim(&store, &t, at(0), None).unwrap().is_none());
        let manual = Attempt::manual(&t.name, store.try_claim(&t.name).unwrap().unwrap());
        assert!(CheckPlan::load(&store, &t, &manual.record, chrono_tz::UTC)
            .unwrap()
            .is_none());
        drop(manual);
        store.resume().unwrap();
        for i in 0..9 {
            let mut fire = claim(&store, &t, 60 * i);
            let mut check = plan(&store, &t, &fire);
            let result = if i == 4 {
                sample("six", Taint::default())
            } else {
                Err(Failure::LocalRead)
            };
            let bell = check.sample(&store, &t, result).unwrap();
            assert_eq!(bell.is_some(), matches!(i, 2 | 7));
            assert!(!check.unchanged());
            if i != 4 {
                let (taint, block) = check.opening(&t);
                assert!(taint.trifecta_armed());
                assert!(block.unwrap().contains(Failure::LocalRead.reason()));
            }
            fire.finish(&store, at(60 * i));
            store.append_run(&fire.record).unwrap();
        }
    }

    /// A child holds a copy of every open descriptor between its fork and its
    /// exec, and a copy keeps a lock the owner only closed. The copy here is
    /// made without a fork: starting programs would lend every other test's
    /// locks out too.
    #[test]
    fn a_released_run_lock_is_free_while_a_copy_of_its_descriptor_lives() {
        let (_home, store, t) = fixture();
        let claim = store.try_claim(&t.name).unwrap().unwrap();
        let copy = claim._file.try_clone().unwrap();
        assert!(store.try_claim(&t.name).unwrap().is_none());
        drop(claim);
        assert!(store.try_claim(&t.name).unwrap().is_some());
        drop(copy);
    }

    #[test]
    fn unchanged_compacts_only_adjacent_slots_and_old_readers_keep_the_last_slot() {
        #[derive(Deserialize, PartialEq, Debug)]
        #[serde(rename_all = "kebab-case")]
        enum OldStatus {
            Ok,
            Error,
            SkippedOverlap,
            SkippedStale,
            Waiting,
            #[serde(other)]
            Unknown,
        }
        #[derive(Deserialize)]
        struct OldRow {
            trigger: String,
            status: OldStatus,
            slot: Option<DateTime<Utc>>,
            started_at: DateTime<Utc>,
        }
        let (_home, store, mut t) = fixture();
        t.schedule = "*/5 * * * *".parse().unwrap();
        store.save(&t, false).unwrap();
        for m in (0..=120).step_by(5).filter(|m| *m != 90) {
            let mut fire = claim(&store, &t, m);
            store
                .record_unchanged(&t, &mut fire.record, chrono_tz::UTC, at(m))
                .unwrap();
            assert_eq!(fire.record.conclusion(), Conclusion::Unchanged);
            assert!(!fire.record.is_quiet() && !fire.record.status.ran());
            assert!(Notification::of_trigger_run(&fire.record).is_none());
        }
        let rows = store.runs().unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].unchanged.as_ref().unwrap().count, 18);
        assert_eq!(store.last_slots().unwrap()[&t.name], at(120));
        assert_eq!(
            store.tally(at(123), Duration::hours(4), None).unwrap(),
            Tally {
                missed: 1,
                ..Default::default()
            }
        );
        let text = fs::read_to_string(store.ledger_path()).unwrap();
        let row: OldRow = serde_json::from_str(text.lines().last().unwrap()).unwrap();
        assert_eq!(row.status, OldStatus::Unknown);
        assert_eq!(row.trigger, t.name);
        assert_eq!(row.started_at, at(120));
        assert!(matches!(t.due(row.slot, at(121), None), Due::Not { .. }));
    }

    #[test]
    fn a_check_transitions_without_erasing_stop_and_a_dead_clock_is_swept() {
        let (_home, store, t) = fixture();
        let _claim = store.try_claim(&t.name).unwrap().unwrap();
        store.mark_checking(&t.name, at(0)).unwrap();
        let started = store.live_marker(&t.name).unwrap().unwrap();
        assert!(started.checking && store.request_cancel(&t.name).unwrap());
        store.finish_check(&t.name).unwrap();
        let running = store.live_marker(&t.name).unwrap().unwrap();
        assert!(!running.checking && store.cancel_requested(&t.name));
        assert_eq!(running.started_at, started.started_at);
        let path = store.locks_dir().join("basket.running");
        let mut dead = started;
        dead.pid = u32::MAX;
        fs::write(&path, serde_json::to_vec(&dead).unwrap()).unwrap();
        assert!(store.live_marker(&t.name).unwrap().is_none());
        assert!(store.running(&t.name).is_none());
        assert!(!path.exists() && !store.cancel_requested(&t.name));
    }

    #[test]
    fn checks_follow_the_clock_through_both_dst_boundaries() {
        let (_home, store, mut t) = fixture();
        t.timezone = Some("America/New_York".into());
        for (cron, instant) in [
            ("30 1 * * *", "2026-11-01T05:30:00Z"),
            ("30 2 * * *", "2027-03-14T07:00:00Z"),
        ] {
            let slot = instant.parse::<DateTime<Utc>>().unwrap();
            t.schedule = cron.parse().unwrap();
            t.created_at = Some(slot - Duration::days(5));
            store.save(&t, false).unwrap();
            let late = slot + Duration::hours(1);
            assert_eq!(t.due(None, late, None), Due::Now { slot });
            let mut row = RunRecord::started(&t.name, Some(slot), false);
            store
                .record_unchanged(&t, &mut row, t.tz(None), late)
                .unwrap();
            assert!(matches!(
                t.due(
                    store.last_slots().unwrap().get(&t.name).copied(),
                    late,
                    None
                ),
                Due::Not { .. }
            ));
            t.catch_up = CatchUp::Never;
            assert!(matches!(t.due(None, late, None), Due::Stale { .. }));
            t.catch_up = CatchUp::Always;
        }
    }
}
