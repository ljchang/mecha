//! A retry belongs to an already consumed slot. Only a failed fire that
//! provably did no work can authorize the next attempt.
use super::*;
use crate::agent::{Conversation, RunContext};
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

const RETRY_MINUTES: [i64; 3] = [5, 15, 30];
const ARMED: &str = "armed:";
const SPENT: &str = "spent:";

pub(super) fn optional<'de, D: serde::Deserializer<'de>, T: serde::de::DeserializeOwned>(
    d: D,
) -> Result<Option<T>, D::Error> {
    Ok(serde_json::from_value(serde_json::Value::deserialize(d)?).ok())
}

/// An atomic save replaces the inode. A hand edit, even one restoring
/// the old contents or mtime, changes ctime.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Revision {
    inode: u64,
    seconds: i64,
    nanos: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Pending {
    first_failed_at: DateTime<Utc>,
    revision: Revision,
    next_slot: DateTime<Utc>,
}

impl RunRecord {
    fn next_retry(&self) -> Option<DateTime<Utc>> {
        let p = self.retry.as_ref()?;
        let n = self.attempt.unwrap_or(1);
        let minutes = RETRY_MINUTES.get(usize::from(n.checked_sub(1)?))?;
        let at = p
            .first_failed_at
            .checked_add_signed(chrono::Duration::minutes(*minutes))?;
        (self.status == RunStatus::Error
            && !self.manual
            && self.slot.is_some()
            && self.finished_at? >= p.first_failed_at
            && at < p.next_slot
            && self.stop_cause.is_none()
            && self.question_id.is_none()
            && self.turns == 0
            && self.tool_calls == 0
            && self.staged == 0
            && self.blocked_sends == 0)
            .then_some(at)
    }

    pub(crate) fn awaiting_retry(&self) -> bool {
        self.next_retry().is_some()
    }
}

/// Observation for a single fire. The signal survives an error return and
/// every context clone, and can only move towards refusing a retry.
#[derive(Default)]
pub struct FireProgress(Arc<AtomicBool>);

impl FireProgress {
    pub fn disqualify(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    pub fn disqualified(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }

    pub fn observe(&self, cx: &mut RunContext) {
        cx.response_possible = Some(self.0.clone());
    }

    pub fn ended(&self, cx: &RunContext, convo: &Conversation) {
        if cx.cancelled() || convo.calls.iter().next().is_some() {
            self.disqualify();
        }
    }
}

/// The clock and definition observed under the run lock.
pub struct Attempt {
    pub record: RunRecord,
    pub progress: FireProgress,
    first_failed_at: Option<DateTime<Utc>>,
    revision: Option<Revision>,
    /// When retries for this slot end: the next regular slot, or sooner
    /// when the trigger's `catch_up` says the slot has gone stale.
    next_slot: Option<DateTime<Utc>>,
    _claim: RunLock,
}

impl Attempt {
    pub fn manual(name: &str, claim: RunLock) -> Self {
        Self {
            record: RunRecord::started(name, None, true),
            progress: FireProgress::default(),
            first_failed_at: None,
            revision: None,
            next_slot: None,
            _claim: claim,
        }
    }

    /// The router hold and setup may outlast the remaining slot.
    pub fn check_retry(&self, store: &TriggerStore, now: DateTime<Utc>) -> Result<()> {
        if self.record.attempt.is_some() {
            anyhow::ensure!(
                self.next_slot.is_some_and(|slot| now < slot)
                    && self.revision.is_some()
                    && self.revision == store.revision(&self.record.trigger)
                    && !store.cancel_requested(&self.record.trigger),
                "the retry stopped because the slot expired, the schedule changed or a stop was requested"
            );
        }
        Ok(())
    }

    /// Called after settlement and before clearing the cancel sentinel.
    pub fn finish(&mut self, store: &TriggerStore, now: DateTime<Utc>) {
        let r = &mut self.record;
        r.finished_at = Some(now);
        let (Some(revision), Some(next_slot)) = (self.revision, self.next_slot) else {
            return;
        };
        if r.status != RunStatus::Error
            || self.progress.0.load(Ordering::Relaxed)
            || store.cancel_requested(&r.trigger)
            || now >= next_slot
            || store.revision(&r.trigger) != Some(revision)
        {
            return;
        }
        r.retry = Some(Pending {
            first_failed_at: self.first_failed_at.unwrap_or(now),
            revision,
            next_slot,
        });
        if !r.awaiting_retry() {
            r.retry = None;
        } else if let Err(e) = store.arm(r) {
            tracing::warn!("could not schedule retry for {}: {e:#}", r.trigger);
            r.retry = None;
        }
    }
}

impl TriggerStore {
    fn revision(&self, name: &str) -> Option<Revision> {
        Trigger::valid_name(name).ok()?;
        let m = fs::metadata(self.path_of(name)).ok()?;
        Some(Revision {
            inode: m.ino(),
            seconds: m.ctime(),
            nanos: m.ctime_nsec(),
        })
    }

    // Consume a single-use claim *before* running. Otherwise a daemon
    // killed after dispatch, or a failed ledger append, would leave the
    // previous failure looking safe to repeat after the flock is released.
    fn ticket(&self, name: &str) -> PathBuf {
        self.locks_dir().join(format!("{name}.retry"))
    }

    /// What a ticket names: this trigger's attempt at this slot, started
    /// then. Not the row's bytes: a later build that writes one more field
    /// would stop matching, and a ticket that cannot be matched holds the
    /// bell for good. `next_retry` checks everything else about the row.
    fn ticket_key(r: &RunRecord) -> Option<String> {
        Trigger::valid_name(&r.trigger).ok()?;
        Some(format!(
            "{} {} {}",
            r.slot?.to_rfc3339(),
            r.started_at.to_rfc3339(),
            r.attempt.unwrap_or(1)
        ))
    }

    fn ticket_is(&self, r: &RunRecord, prefix: &str) -> bool {
        let (Some(key), Ok(ticket)) = (
            Self::ticket_key(r),
            fs::read_to_string(self.ticket(&r.trigger)),
        ) else {
            return false;
        };
        ticket.strip_prefix(prefix) == Some(key.as_str())
    }

    fn arm(&self, r: &RunRecord) -> Result<()> {
        let key = Self::ticket_key(r).context("a retry needs a named trigger and a slot")?;
        fs::write(self.ticket(&r.trigger), format!("{ARMED}{key}"))?;
        Ok(())
    }

    /// Spend the ticket for `r` and leave a mark saying so. A retry that
    /// dies before its own row is appended leaves `r` the latest row with
    /// its bell still held; the mark is how `abandoned` finds and releases it.
    fn spend(&self, r: &RunRecord) -> Result<()> {
        let key = Self::ticket_key(r).context("a retry needs a named trigger and a slot")?;
        fs::write(self.ticket(&r.trigger), format!("{SPENT}{key}"))?;
        Ok(())
    }

    fn spent(&self, r: &RunRecord) -> bool {
        self.ticket_is(r, SPENT)
    }

    fn armed(&self, r: &RunRecord) -> bool {
        r.awaiting_retry() && self.ticket_is(r, ARMED)
    }

    /// Append an attempt's row, then retire the mark its claim left. The
    /// mark exists for a retry that dies before this append; once the row
    /// is down it would name a superseded failure, and `abandoned` would
    /// ring for it. After, not before: killed in between, the mark is
    /// still there to release the failure.
    pub fn append_attempt(&self, attempt: &Attempt) -> Result<()> {
        self.append_run(&attempt.record)?;
        let r = &attempt.record;
        if r.attempt.is_some() && r.retry.is_none() {
            let ticket = self.ticket(&r.trigger);
            if fs::read_to_string(&ticket).is_ok_and(|t| t.starts_with(SPENT)) {
                let _ = fs::remove_file(ticket);
            }
        }
        Ok(())
    }

    /// The same pending fact for the clock and the feed. A consumed
    /// ticket also hides the preceding attempt as soon as a retry starts.
    pub fn retry_at(&self, r: &RunRecord, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
        let p = r.retry.as_ref()?;
        if now >= p.next_slot || self.revision(&r.trigger)? != p.revision || !self.armed(r) {
            return None;
        }
        r.next_retry()
    }

    /// Feed readers use the same tail as the scheduler. Manual runs leave
    /// a pending slot alone. A newer scheduled row or torn line supersedes it.
    pub fn scan_with_retries(
        &self,
        now: DateTime<Utc>,
        mut visit: impl FnMut(RunRecord, Option<DateTime<Utc>>) -> bool,
    ) -> Result<usize> {
        let mut seen = std::collections::BTreeSet::new();
        self.scan_tail(false, |r, skipped| {
            let at = if skipped == 0 && r.slot.is_some() && seen.insert(r.trigger.clone()) {
                self.retry_at(&r, now)
            } else {
                None
            };
            visit(r, at)
        })
    }

    /// A later edit, removal, missed retry window or newer slot makes a held
    /// failure final. Retire the same ticket under the same lock as a retry.
    ///
    /// The held row is found by its ticket, wherever it sits in the ledger:
    /// a run that held the lock across a slot boundary leaves a newer row
    /// on top of it, and a release that looked only at each trigger's
    /// newest row would then never ring.
    pub fn abandoned(
        &self,
        latest: &BTreeMap<String, RunRecord>,
        now: DateTime<Utc>,
    ) -> Result<Vec<RunRecord>> {
        let mut held = Vec::new();
        self.scan_tail(false, |r, _| {
            if r.awaiting_retry() && (self.armed(&r) || self.spent(&r)) {
                held.push(r);
            }
            true
        })?;
        let mut final_rows = Vec::new();
        for r in held {
            let pending = |r: &RunRecord| {
                latest
                    .get(&r.trigger)
                    .is_some_and(|l| Self::ticket_key(l) == Self::ticket_key(r))
                    && self.retry_at(r, now).is_some()
            };
            if pending(&r) {
                continue;
            }
            // The run lock is free only when no attempt is in flight, so a
            // spent ticket seen under it belongs to a retry that died
            // before it could append its row.
            let Some(_claim) = self.try_claim(&r.trigger)? else {
                continue;
            };
            if (self.spent(&r) || self.armed(&r)) && !pending(&r) {
                fs::remove_file(self.ticket(&r.trigger))?;
                let mut row = r;
                row.retry = None;
                final_rows.push(row);
            }
        }
        Ok(final_rows)
    }

    /// The last row of the greatest scheduled slot wins. A damaged newer
    /// line could be its outcome, so it bars retry but never erases a slot.
    pub fn last_scheduled(&self) -> Result<BTreeMap<String, RunRecord>> {
        let mut out = BTreeMap::<String, RunRecord>::new();
        self.scan_tail(true, |mut r, skipped| {
            if r.slot.is_some() && out.get(&r.trigger).is_none_or(|last| last.slot < r.slot) {
                if skipped != 0 {
                    r.retry = None;
                }
                out.insert(r.trigger.clone(), r);
            }
            true
        })?;
        Ok(out)
    }

    pub fn scheduled(
        &self,
        t: &Trigger,
        last: Option<&RunRecord>,
        now: DateTime<Utc>,
        tz: Option<Tz>,
    ) -> Scheduled {
        let due = t.due(last.and_then(|r| r.slot), now, tz);
        if let (Due::Not { next }, Some(r)) = (&due, last) {
            if let (Some(slot), Some(at)) = (r.slot, self.retry_at(r, now)) {
                if next.is_none_or(|n| at < n) {
                    return Scheduled {
                        due: if at <= now {
                            Due::Now { slot }
                        } else {
                            Due::Not { next: Some(at) }
                        },
                        attempt: r.attempt.unwrap_or(1) + 1,
                    };
                }
            }
        }
        Scheduled { due, attempt: 1 }
    }
}

/// A preview. A daemon can spend minutes on another trigger before claiming it.
#[derive(Debug, PartialEq)]
pub struct Scheduled {
    pub due: Due,
    pub attempt: u8,
}

impl Scheduled {
    pub fn claim(
        &self,
        store: &TriggerStore,
        t: &Trigger,
        now: DateTime<Utc>,
        tz: Option<Tz>,
    ) -> Result<Option<Attempt>> {
        let Due::Now { slot } = self.due else {
            return Ok(None);
        };
        let Some(claim) = store.try_claim(&t.name)? else {
            // A competing clock is not a skipped retry. In particular it
            // must not append a terminal row over the winner's result.
            if self.attempt == 1
                && store
                    .live_marker(&t.name)?
                    .is_some_and(|m| m.slot != Some(slot))
            {
                let mut r = RunRecord::started(&t.name, Some(slot), false);
                r.status = RunStatus::SkippedOverlap;
                r.finished_at = Some(now);
                r.error = Some("a previous run of this trigger is still going".into());
                store.append_run(&r)?;
            }
            return Ok(None);
        };
        if self.attempt > 1 && store.live_marker(&t.name)?.is_some() {
            return Ok(None);
        }
        let revision = store.revision(&t.name);
        let Ok(current) = store.get(&t.name) else {
            // Removed or no longer loadable since this tick listed it.
            return Ok(None);
        };
        if serde_json::to_vec(&current)? != serde_json::to_vec(t)? {
            return Ok(None);
        }
        // A second daemon can win the lock *after* the first has finished.
        let last = store.last_scheduled()?.remove(&t.name);
        if &store.scheduled(t, last.as_ref(), now, tz) != self {
            return Ok(None);
        }
        let mut record = RunRecord::started(&t.name, Some(slot), false);
        record.started_at = now;
        let mut first_failed_at = None;
        if self.attempt > 1 {
            let failed = last.context("missing retry evidence")?;
            let pending = failed.retry.clone().context("missing retry evidence")?;
            store.spend(&failed)?;
            record.attempt = Some(self.attempt);
            first_failed_at = Some(pending.first_failed_at);
        }
        Ok(Some(Attempt {
            record,
            progress: FireProgress::default(),
            first_failed_at,
            revision,
            next_slot: t
                .next_fire(slot, tz)
                .map(|next| t.stale_at(slot).map_or(next, |stale| next.min(stale))),
            _claim: claim,
        }))
    }
}
