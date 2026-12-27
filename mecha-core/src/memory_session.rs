//! Explicit encrypted episodic retention for ordinary runs and board task ranges.
//! This host API never executes an action or a provider; retry only admits a seal.
mod appraisal;
mod authority;
pub mod chat;
mod inline_notes;
pub mod learning;
mod library;
mod notes;
pub use appraisal::{store_for_appraisals, KeptAppraisals, IN_RUN_MARKER};
pub use notes::current_notes;
pub(crate) mod native_writer;
mod recall;
pub use recall::{
    delivery_input, delivery_text, error_input, SearchTool, DELIVERY_STEM, ERROR_STEM, INVITATION,
    SEARCH_NAME,
};
mod recording;
mod task;
pub(crate) mod task_steps;
pub use task::TaskOpening;
pub use task_steps::{
    read_task_steps, StepFailure, StepReadError, StepReport, StepRestart, StoredSteps, TaskSteps,
};
pub mod router;
pub mod surface;
use crate::{
    goal::GoalRef,
    memory::{
        host_capture::*, ordinary_observation::OrdinaryObservationCapture, Access, ForgetReport,
        Memory, SemanticAssessment, StorageAccess,
    },
    session::Session,
    tool::Tool,
};
use anyhow::{ensure, Result};
/// The source kind of an episode kept in the store (`tool::episodes`).
const EPISODE_CONNECTOR: &str = "host-episode-v1";
/// The source kind of a pattern kept in the store (`tool::concepts`).
const PATTERN_CONNECTOR: &str = "host-pattern-v1";
/// The source kind of an offer kept in the store (`tool::concepts`).
const OFFER_CONNECTOR: &str = "host-offer-v1";
/// The most records one read of the store returns (`Memory::search`'s own
/// ceiling). Reaching it refuses the read.
const EPISODE_READ_LIMIT: usize = 1000;
use authority::{Authority, Frozen, Seal};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
pub const SESSION_MEMORY_PROTOCOL: &str = "ordinary-session-memory-v1";
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SessionMemoryRequest {
    pub protocol: String,
    pub db: PathBuf,
    pub key_file: PathBuf,
    pub authority: PathBuf,
    pub domain: String,
    pub account: String,
    pub scopes: BTreeSet<String>,
}
impl SessionMemoryRequest {
    fn access(&self) -> Access {
        Access {
            domain: self.domain.clone(),
            scopes: self.scopes.clone(),
        }
    }
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SessionMemoryStatus {
    Retained,
    Unavailable,
    Pending,
    Forgotten,
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SessionMemoryReason {
    SourceUnavailable,
    RecordingUnavailable,
    AdmissionUnavailable,
    Withdrawn,
}
#[derive(Clone, Debug, Serialize)]
pub struct SessionMemoryReport {
    pub protocol: &'static str,
    pub run_id: String,
    pub status: SessionMemoryStatus,
    pub semantic_assessment: SemanticAssessment,
    pub receipt: Option<CaptureReceipt>,
    pub reason: Option<SessionMemoryReason>,
}
impl SessionMemoryReport {
    fn new(
        id: &str,
        status: SessionMemoryStatus,
        reason: Option<SessionMemoryReason>,
        receipt: Option<CaptureReceipt>,
    ) -> Self {
        Self {
            protocol: SESSION_MEMORY_PROTOCOL,
            run_id: id.into(),
            status,
            semantic_assessment: SemanticAssessment::NotEvaluated,
            reason,
            receipt,
        }
    }
}
#[derive(Default)]
struct RunState {
    next: usize,
    // A model-bound reader and a host delivery are independent. A board
    // goal_context call must never have to match a host receipt.
    tool_created: bool,
    delivery: Option<task::Delivery>,
    sealed: bool,
    task_started: bool,
    task_live: Option<std::sync::Weak<chat::task_plan::LivePlanTurn>>,
}
pub struct SessionMemoryRun {
    id: String,
    authority: String,
    state: Arc<Mutex<RunState>>,
}
impl SessionMemoryRun {
    pub fn run_id(&self) -> &str {
        &self.id
    }
}
#[derive(Clone)]
pub struct SessionMemory {
    request: SessionMemoryRequest,
    workspace: Option<PathBuf>,
    storage: StorageAccess,
    authority: Arc<Authority>,
}
impl SessionMemory {
    /// Rejects a task-writable or aliased manifest before an ordinary run.
    pub fn validate_request_path(path: &Path, workspace: &Path) -> Result<()> {
        authority::request_path(path, workspace)
    }
    pub fn load_request(path: &Path) -> Result<SessionMemoryRequest> {
        let b = authority::read(path, 65536)?;
        let v: crate::memory::UniqueValue = serde_json::from_slice(&b)?;
        let r: SessionMemoryRequest = serde_json::from_value(v.0)?;
        authority::validate_request(&r)?;
        Ok(r)
    }
    /// Initializes three new owner-selected paths, including a freshly generated key.
    pub fn initialize(request: &SessionMemoryRequest) -> Result<()> {
        authority::initialize(request)
    }
    pub fn open(request: &SessionMemoryRequest, workspace: &Path) -> Result<Self> {
        let (authority, storage) = authority::open(request, Some(workspace))?;
        Ok(Self {
            request: request.clone(),
            workspace: Some(workspace.canonicalize()?),
            storage,
            authority: Arc::new(authority),
        })
    }
    /// Opens existing storage for sealed-input retry and explicit forgetting only.
    /// A recovery handle cannot start a run, finalize a new capture, or expose tools.
    pub fn open_for_recovery(request: &SessionMemoryRequest) -> Result<Self> {
        let (authority, storage) = authority::open(request, None)?;
        Ok(Self {
            request: request.clone(),
            workspace: None,
            storage,
            authority: Arc::new(authority),
        })
    }
    fn execution_workspace(&self) -> Result<&Path> {
        self.workspace
            .as_deref()
            .ok_or_else(|| anyhow::anyhow!("ordinary recovery cannot dispatch"))
    }
    pub fn validate_surface(
        &self,
        names: &[String],
        workspace: &Path,
        grants: &[crate::grant::Grant],
    ) -> Result<()> {
        // A grant is the owner's exception to the jail; what a tool reads
        // under one is recorded with the result like any other. One that
        // reaches the store itself is refused.
        authority::exclude_grants(&self.request, None, grants)?;
        recording::surface(names)?;
        ensure!(
            workspace.canonicalize()? == self.execution_workspace()?,
            "ordinary memory workspace changed"
        );
        self.authority.validate()?;
        authority::exclude_workspace(&self.request, workspace)?;
        Ok(())
    }
    /// The grants a run starts with, against the transcript it is about to
    /// record: one that reaches the session file would let a tool rewrite
    /// what is sealed. `validate_surface` runs before the session exists
    /// and can only check the store; this is the other half, so a grant
    /// that would cost the run its memory at the first recall is refused
    /// before the run starts. `grant::admit` covers a session directory
    /// under the mecha home, and `MECHA_SESSION_DIR` may place one
    /// elsewhere.
    pub fn validate_session_grants(
        &self,
        session: &Session,
        grants: &[crate::grant::Grant],
    ) -> Result<()> {
        authority::exclude_grants(&self.request, Some(&session.path), grants)
    }
    /// The recall tool's metadata, for a registry built before any chat is
    /// attached. Never reads: dispatch refuses.
    pub fn recall_schema(&self) -> Result<Arc<dyn Tool>> {
        let reader = crate::tool::goal_memory::GoalMemory::open_chat_with_storage_and_source_guard(
            &self.request.db,
            self.storage.clone(),
            self.access(),
            self.request.account.clone(),
            self.authority.clone(),
        )?;
        Ok(Arc::new(chat::schema_of(&reader)))
    }
    fn access(&self) -> Access {
        self.request.access()
    }
    fn memory(&self) -> Result<Memory> {
        self.memory_with_wait(true)
    }
    fn memory_with_wait(&self, wait: bool) -> Result<Memory> {
        self.checked_memory(|path, storage| Memory::open_with_wait(path, storage, wait))
    }
    fn read_steps_now(&self) -> Result<Memory> {
        self.checked_memory(|path, storage| Memory::open_read_only_with_wait(path, storage, false))
    }
    fn checked_memory(
        &self,
        open: impl FnOnce(&Path, StorageAccess) -> Result<Memory>,
    ) -> Result<Memory> {
        self.authority.validate()?;
        let m =
            open(&self.request.db, self.storage.clone())?.with_source_guard(self.authority.clone());
        m.check_access(&self.access())?;
        ensure!(
            m.snapshot()?.instance == self.authority.instance,
            "ordinary database changed"
        );
        Ok(m)
    }
    /// Keep episodes in the store: one evidence record per episode, named
    /// by its session and call, in the store's own scopes. Kept again under
    /// the same name, a record gains a revision; that is how a verdict
    /// reaches an outcome ([`Self::appraise_episode`]).
    ///
    /// Whether an episode quotes outside content is in its own JSON
    /// (`Episode::external`), not in the store's provenance for the record.
    /// So only [`Self::episodes`] and [`Self::episodes_with_failures`] may
    /// read these: each hands them to `tool::episodes`, which labels what
    /// it delivers. A reader that served
    /// the record's text as evidence would serve it unlabelled.
    pub fn retain_episodes(&self, episodes: &[crate::tool::episodes::Episode]) -> Result<usize> {
        let mut memory = self.memory()?;
        for episode in episodes {
            memory.capture(crate::memory::Capture {
                source: crate::memory::SourceKey {
                    connector: EPISODE_CONNECTOR.into(),
                    account: self.request.account.clone(),
                    id: episode.source_id(),
                },
                text: serde_json::to_string(episode)?,
                occurred_at: None,
                scopes: self.request.scopes.clone(),
                transcript: None,
            })?;
        }
        Ok(episodes.len())
    }
    /// Every episode the store holds, oldest first, and how many records of
    /// the episode kind could not be read as one.
    fn episode_records(&self) -> Result<(Vec<crate::tool::episodes::Episode>, usize)> {
        let memory = self.memory()?;
        let (mut hits, stopped_at_limit) = memory.search_reporting(
            &crate::memory::Query {
                text: String::new(),
                known_at: memory.snapshot()?,
                valid_at: None,
                include_possible: true,
                limit: EPISODE_READ_LIMIT,
            },
            &self.access(),
        )?;
        // The search returns the newest records of every kind up to its
        // limit. At the limit, older episodes may be missing, and a store
        // read in part is not one to deliver from or to judge against.
        // Asked of the search itself: its second authority pass can drop a
        // hit, so a full read can come back one short (review of #875).
        ensure!(
            !stopped_at_limit,
            "the store holds too many records to read its episodes whole"
        );
        hits.sort_by_key(|hit| hit.sequence);
        let mut unreadable = 0;
        let mut episodes = Vec::new();
        for hit in hits {
            let crate::memory::Record::Evidence(capture) = hit.record else {
                continue;
            };
            if capture.source.connector != EPISODE_CONNECTOR {
                continue;
            }
            match serde_json::from_str(&capture.text) {
                Ok(episode) => episodes.push(episode),
                Err(_) => unreadable += 1,
            }
        }
        Ok((episodes, unreadable))
    }
    /// The store's episodes with the outcomes of failed tasks kept
    /// (`tool::episodes::fold_all`), for a reader that hands them over as
    /// failures.
    pub fn episodes_with_failures(&self) -> Result<(Vec<crate::tool::episodes::Episode>, usize)> {
        let (episodes, unreadable) = self.episode_records()?;
        Ok((crate::tool::episodes::fold_all(episodes), unreadable))
    }
    /// The store's episodes, one per finding (`tool::episodes::fold`).
    pub fn episodes(&self) -> Result<(Vec<crate::tool::episodes::Episode>, usize)> {
        let (episodes, unreadable) = self.episode_records()?;
        Ok((crate::tool::episodes::fold(episodes), unreadable))
    }
    /// Keep what a run showed (`tool::concepts::Pattern`): one record a
    /// session, of its own kind, beside the episodes and read like them.
    /// The same rule holds: only [`Self::concepts_kept`] may read these.
    pub fn retain_pattern(&self, pattern: &crate::tool::concepts::Pattern) -> Result<()> {
        self.memory()?.capture(crate::memory::Capture {
            source: crate::memory::SourceKey {
                connector: PATTERN_CONNECTOR.into(),
                account: self.request.account.clone(),
                id: pattern.source_id(),
            },
            text: serde_json::to_string(pattern)?,
            occurred_at: None,
            scopes: self.request.scopes.clone(),
            transcript: None,
        })?;
        Ok(())
    }
    /// Keep the record of a run that was handed concepts
    /// (`tool::concepts::Offer`).
    pub fn retain_offer(&self, offer: &crate::tool::concepts::Offer) -> Result<()> {
        self.memory()?.capture(crate::memory::Capture {
            source: crate::memory::SourceKey {
                connector: OFFER_CONNECTOR.into(),
                account: self.request.account.clone(),
                id: offer.source_id(),
            },
            text: serde_json::to_string(offer)?,
            occurred_at: None,
            scopes: self.request.scopes.clone(),
            transcript: None,
        })?;
        Ok(())
    }
    /// Every pattern and every offer the store holds, oldest first, and how
    /// many records of those kinds could not be read. Folded into concepts
    /// by the reader (`tool::concepts::fold`).
    pub fn concepts_kept(&self) -> Result<crate::tool::concepts::Kept> {
        let memory = self.memory()?;
        let (mut hits, stopped_at_limit) = memory.search_reporting(
            &crate::memory::Query {
                text: String::new(),
                known_at: memory.snapshot()?,
                valid_at: None,
                include_possible: true,
                limit: EPISODE_READ_LIMIT,
            },
            &self.access(),
        )?;
        ensure!(
            !stopped_at_limit,
            "the store holds too many records to read its concepts whole"
        );
        hits.sort_by_key(|hit| hit.sequence);
        let mut kept = crate::tool::concepts::Kept::default();
        for hit in hits {
            let crate::memory::Record::Evidence(capture) = hit.record else {
                continue;
            };
            if capture.source.connector == PATTERN_CONNECTOR {
                match serde_json::from_str(&capture.text) {
                    Ok(pattern) => kept.patterns.push(pattern),
                    Err(_) => kept.unreadable += 1,
                }
            } else if capture.source.connector == OFFER_CONNECTOR {
                match serde_json::from_str(&capture.text) {
                    Ok(offer) => kept.offers.push(offer),
                    Err(_) => kept.unreadable += 1,
                }
            }
        }
        Ok(kept)
    }
    /// Record how the task run in `session` was judged, as a revision of its
    /// outcome record and of the pattern and the offer it left. `false` when
    /// the session kept no outcome: its pattern and offer, which do not
    /// depend on one, have been graded all the same by then.
    ///
    /// A pattern of a kind this build does not know is left as it was
    /// written: read into this build's type and written back, it would lose
    /// its kind and any field a later build added (review of #877).
    pub fn appraise_episode(&self, session: &str, passed: bool) -> Result<bool> {
        let kept = self.concepts_kept()?;
        if let Some(mut pattern) = kept
            .patterns
            .into_iter()
            .rev()
            .find(|p| p.session == session)
            .filter(|p| p.kind != crate::tool::concepts::Kind::Unknown)
        {
            pattern.judged = Some(passed);
            self.retain_pattern(&pattern)?;
        }
        if let Some(mut offer) = kept.offers.into_iter().rev().find(|o| o.session == session) {
            offer.judged = Some(passed);
            self.retain_offer(&offer)?;
        }
        self.appraise_library_offer(session, passed)?;
        let Some(mut outcome) = self
            .episode_records()?
            .0
            .into_iter()
            .find(|e| e.outcome() && e.session == session)
        else {
            return Ok(false);
        };
        outcome.judged = Some(passed);
        self.retain_episodes(std::slice::from_ref(&outcome))?;
        Ok(true)
    }
    /// How the task run in `session` was judged, if its episode has been.
    /// An offer counted after the appraisal reads its verdict here: the
    /// appraisal found no offer to write it on.
    pub fn episode_judged(&self, session: &str) -> Result<Option<bool>> {
        Ok(self
            .episode_records()?
            .0
            .into_iter()
            .rev()
            .find(|e| e.outcome() && e.session == session)
            .and_then(|e| e.judged))
    }
    pub fn begin(
        &self,
        session: &Session,
        prompt: &str,
        goal: &GoalRef,
    ) -> Result<SessionMemoryRun> {
        if session.meta.kind == Some(crate::session::SessionKind::Task) {
            return self.begin_task(session, TaskOpening::seed(prompt, None), goal);
        }
        self.begin_recording(session, prompt, goal, None)
    }

    fn begin_recording(
        &self,
        session: &Session,
        prompt: &str,
        goal: &GoalRef,
        opening: Option<TaskOpening>,
    ) -> Result<SessionMemoryRun> {
        let workspace = self.execution_workspace()?;
        self.authority.validate()?;
        ensure!(
            !prompt.trim().is_empty() && prompt.len() <= 65_536,
            "ordinary memory prompt unavailable"
        );
        let bytes = authority::read(&session.path, authority::SOURCE_MAX)?;
        authority::exclude_path(&session.path, workspace)?;
        let range = opening
            .map(|o| self.task_range(session, &bytes, o))
            .transpose()?;
        recording::initial(&bytes, session, prompt, goal, workspace, range.as_ref())?;
        let frozen = Frozen {
            request: self.request.clone(),
            authority: self.authority.identity.clone(),
            session_id: session.meta.id.clone(),
            source: session.path.clone(),
            workspace: workspace.to_path_buf(),
            prompt: prompt.into(),
            goal: goal.to_string(),
            // A range pins its starting bytes by digest. Copying every
            // previous transcript into each begin would also copy thinking.
            prefix: if range.is_none() { bytes } else { vec![] },
            range,
            nonce: uuid::Uuid::new_v4().to_string(),
        };
        let bytes = serde_json::to_vec(&frozen)?;
        let id = authority::digest(&bytes);
        let claim = frozen.claim();
        ensure!(
            !authority::claim_exists(&claim)?,
            "ordinary session already begun"
        );
        authority::write(&claim, id.as_bytes())?;
        if let Err(error) = authority::write(&self.authority.file(&id, "begin")?, &bytes) {
            if frozen.range.is_some()
                && !authority::claim_exists(&self.authority.file(&id, "begin")?)?
            {
                std::fs::remove_file(claim)?;
            }
            return Err(error);
        }
        Ok(SessionMemoryRun {
            id,
            authority: self.authority.identity.clone(),
            state: Arc::new(Mutex::new(RunState::default())),
        })
    }
    pub fn goal_memory(&self, run: &SessionMemoryRun) -> Result<Arc<dyn Tool>> {
        self.reader(run, None)
    }

    fn reader(&self, run: &SessionMemoryRun, opening_query: Option<&str>) -> Result<Arc<dyn Tool>> {
        self.execution_workspace()?;
        ensure!(
            run.authority == self.authority.identity,
            "ordinary run authority changed"
        );
        let mut state = run
            .state
            .lock()
            .map_err(|_| anyhow::anyhow!("ordinary run unavailable"))?;
        ensure!(
            !state.sealed
                && if opening_query.is_some() {
                    state.next == 0 && state.delivery.is_none()
                } else {
                    !state.tool_created
                },
            "ordinary memory tool already bound"
        );
        let frozen = self.authority.frozen(&run.id)?;
        self.authority.check_prefix(&frozen)?;
        if opening_query.is_some() {
            ensure!(
                frozen
                    .range
                    .as_ref()
                    .is_some_and(|r| r.previous.is_none() && r.opening.delivery_seed.is_some()),
                "task opening unavailable"
            );
        }
        let mut tool = self.goal_reader(frozen, opening_query)?;
        if opening_query.is_some() {
            tool = tool.unasked()?;
        }
        if opening_query.is_none() {
            state.tool_created = true;
        }
        Ok(Arc::new(recall::TrackedTool {
            inner: tool,
            opening: opening_query.is_some(),
            authority: self.authority.clone(),
            id: run.id.clone(),
            state: run.state.clone(),
            storage: self.storage.clone(),
        }))
    }

    fn goal_reader(
        &self,
        frozen: Frozen,
        opening_query: Option<&str>,
    ) -> Result<crate::tool::goal_memory::GoalMemory> {
        let reader: Arc<dyn ExternalSourceGuard> = if frozen.range.is_some() {
            Arc::new(Authority {
                exclude_session: Some(frozen.session_id),
                ..(*self.authority).clone()
            })
        } else {
            self.authority.clone()
        };
        crate::tool::goal_memory::GoalMemory::open_with_storage_and_source_guard(
            &self.request.db,
            self.storage.clone(),
            self.access(),
            self.request.account.clone(),
            crate::memory::context::Situation {
                event: opening_query.map(str::to_owned).unwrap_or(frozen.prompt),
                goal: frozen.goal,
                needs: None,
            },
            reader,
        )
    }

    /// Release a live one-shot's unfinished recording. A seal, even a
    /// partial one, belongs to recovery. Only the begin handle can do this.
    pub fn abandon_unsealed(&self, run: &SessionMemoryRun) -> Result<()> {
        self.execution_workspace()?;
        ensure!(
            run.authority == self.authority.identity,
            "ordinary run authority changed"
        );
        let mut state = run
            .state
            .lock()
            .map_err(|_| anyhow::anyhow!("ordinary run unavailable"))?;
        let file = |suffix: &str| self.authority.file(&run.id, suffix);
        if state.sealed
            || authority::claim_exists(&file("seal")?)?
            || authority::claim_exists(&file("seal-hash")?)?
        {
            return Ok(());
        }
        // Validates the begin digest and the session pointer back to this run.
        let frozen = self.authority.frozen(&run.id)?;
        state.sealed = true;
        let remove = |suffix: &str| -> Result<()> {
            let path = file(suffix)?;
            if authority::claim_exists(&path)? {
                std::fs::remove_file(path)?;
            }
            Ok(())
        };
        for i in 0..state.next {
            remove(&format!("attempt-{i}"))?;
            remove(&format!("result-{i}"))?;
        }
        remove("overflow")?;
        remove("begin")?;
        std::fs::remove_file(frozen.claim())?;
        Ok(())
    }

    pub fn finish(&self, run: &SessionMemoryRun) -> SessionMemoryReport {
        self.finish_with_steers(run, vec![])
    }

    /// Supply only owner instructions the host delivered to this run.
    pub fn finish_with_steers(
        &self,
        run: &SessionMemoryRun,
        steers: Vec<String>,
    ) -> SessionMemoryReport {
        if self.workspace.is_none() || run.authority != self.authority.identity {
            return SessionMemoryReport::new(
                &run.id,
                SessionMemoryStatus::Unavailable,
                Some(SessionMemoryReason::SourceUnavailable),
                None,
            );
        }
        let Ok(mut state) = run.state.lock() else {
            return SessionMemoryReport::new(
                &run.id,
                SessionMemoryStatus::Unavailable,
                Some(SessionMemoryReason::RecordingUnavailable),
                None,
            );
        };
        let prepared = (|| -> Result<()> {
            self.authority.validate()?;
            if self.authority.file(&run.id, "seal")?.try_exists()? {
                return Ok(());
            }
            let frozen = self.authority.frozen(&run.id)?;
            self.authority.check_prefix(&frozen)?;
            let source = authority::read(&frozen.source, authority::SOURCE_MAX)?;
            let attempts = self.authority.attempts(&run.id)?;
            let payload =
                recording::capture(&frozen, &source, &attempts, self, &run.id, &state, steers)?;
            let seal = Seal {
                frozen_digest: run.id.clone(),
                source_digest: authority::digest(&source),
                length: frozen.range.as_ref().map(|_| source.len() as u64),
                attempts,
                payload,
            };
            let bytes = serde_json::to_vec(&seal)?;
            if let Some(range) = &frozen.range {
                // This must still be the entire file at publication. Only
                // after the seal may a later run append to the transcript.
                range.verify_current(&frozen.source, &source)?;
            }
            authority::write(&self.authority.file(&run.id, "seal")?, &bytes)?;
            authority::write(
                &self.authority.file(&run.id, "seal-hash")?,
                authority::digest(&bytes).as_bytes(),
            )?;
            Ok(())
        })();
        if prepared.is_err() {
            return SessionMemoryReport::new(
                &run.id,
                SessionMemoryStatus::Unavailable,
                Some(SessionMemoryReason::RecordingUnavailable),
                None,
            );
        }
        state.sealed = true;
        drop(state);
        self.retry(&run.id)
    }
    pub fn retry(&self, run_id: &str) -> SessionMemoryReport {
        let prepared = (|| -> Result<_> {
            let (seal, revision) = self.authority.seal(run_id)?;
            let frozen = self.authority.check_seal(run_id, &seal)?;
            let mut payload = seal.payload;
            payload.binding.revision = revision;
            let prior = frozen.range.and_then(|r| r.dependency);
            Ok((payload, prior))
        })();
        let (payload, prior) = match prepared {
            Ok(p) => p,
            Err(_) => {
                return SessionMemoryReport::new(
                    run_id,
                    SessionMemoryStatus::Unavailable,
                    Some(SessionMemoryReason::SourceUnavailable),
                    None,
                )
            }
        };
        let mut memory = match self.memory() {
            Ok(m) => m,
            Err(_) => {
                return SessionMemoryReport::new(
                    run_id,
                    SessionMemoryStatus::Pending,
                    Some(SessionMemoryReason::AdmissionUnavailable),
                    None,
                )
            }
        };
        // A preceding projection is a dependency root, never a delivery.
        // Reauthorize its entire closure, and still require every delivered
        // packet to contain its own complete closure.
        let roots = prior.as_slice();
        let delivered = payload.consulted.strip_prefix(roots);
        if (!roots.is_empty()
            && memory
                .validate_dependency_roots(roots, &self.access())
                .is_err())
            || delivered.is_none_or(|refs| {
                memory
                    .validate_delivered_context(refs, &[], &self.access())
                    .is_err()
            })
        {
            return SessionMemoryReport::new(
                run_id,
                SessionMemoryStatus::Unavailable,
                Some(SessionMemoryReason::SourceUnavailable),
                None,
            );
        }
        let result = (|| -> Result<CaptureReceipt> {
            memory.admit_ordinary_observation(
                OrdinaryObservationCapture::try_from_host(payload)?,
                &self.access(),
            )
        })();
        match result {
            Ok(receipt) => {
                SessionMemoryReport::new(run_id, SessionMemoryStatus::Retained, None, Some(receipt))
            }
            Err(_) => SessionMemoryReport::new(
                run_id,
                SessionMemoryStatus::Pending,
                Some(SessionMemoryReason::AdmissionUnavailable),
                None,
            ),
        }
    }
    pub fn forget(&self, run_id: &str) -> Result<ForgetReport> {
        self.authority.validate()?;
        let (seal, _) = self.authority.seal(run_id)?;
        let frozen = self.authority.frozen(run_id)?;
        ensure!(
            seal.frozen_digest == run_id && seal.payload.identity.session_id == frozen.session_id,
            "ordinary seal unavailable"
        );
        let source = seal
            .payload
            .originals
            .first()
            .ok_or_else(|| anyhow::anyhow!("ordinary seal unavailable"))?
            .source
            .clone();
        authority::write(&self.authority.file(run_id, "withdrawn")?, b"withdrawn")?;
        self.memory()?.forget(&source)
    }
}
