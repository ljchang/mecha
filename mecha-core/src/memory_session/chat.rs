//! Host-owned multi-turn attachment. Recovery admits sealed observations only.
use super::{surface::ChatGraphSurface, *};
use crate::{
    goal_context::{OwnerInput, OwnerSource},
    memory::{chat_observation::*, RevisionRef},
    memory_experience_bridge::open_nofollow,
    session::{ChatMemoryMarker, Record, SessionKind},
};
use std::{
    io::Read,
    os::{fd::AsRawFd, unix::fs::MetadataExt},
};
#[path = "chat_recording.rs"]
mod capture;
mod steps;
pub use steps::{WebStepTurn, WebSteps};
pub(super) mod task_audit;
pub(crate) mod task_host;
pub(crate) mod task_plan;
mod task_start;
pub use task_host::TaskChatTurn;
pub const CHAT_TASK_MEMORY_PROTOCOL: &str = "ordinary-chat-memory-v4";
const CHAT_TASK_START_PROTOCOL: &str = "ordinary-chat-task-start-v1";
#[path = "chat_recall.rs"]
mod tracking;
pub const CHAT_MEMORY_PROTOCOL: &str = "ordinary-chat-memory-v1";
pub const CHAT_GRAPH_MEMORY_PROTOCOL: &str = "ordinary-chat-memory-v2";
pub const CHAT_WEB_MEMORY_PROTOCOL: &str = "ordinary-chat-memory-v3";
/// An ordinary web chat with memory: the web host's authenticated owner
/// ingress, recorded by the open recorder. Distinct from v3, which is the
/// closed profile its own host mode pins.
pub const CHAT_OPEN_WEB_MEMORY_PROTOCOL: &str = "ordinary-chat-memory-v5";
/// Error-report tag only. Never accepted as attachment or native marker authority.
pub const CHAT_MEMORY_UNAVAILABLE_PROTOCOL: &str = "ordinary-chat-memory-unavailable";
const MAX_TURNS: u64 = 256;
#[derive(Clone, Copy)]
pub enum ChatAttachMode {
    Create,
    Resume,
}
#[derive(Debug, Serialize)]
pub struct ChatMemoryReport {
    pub protocol: &'static str,
    pub conversation_id: String,
    pub turn_ordinal: u64,
    pub run_id: String,
    pub status: SessionMemoryStatus,
    pub semantic_assessment: SemanticAssessment,
    pub receipt: Option<CaptureReceipt>,
    pub reason: Option<SessionMemoryReason>,
}
impl ChatMemoryReport {
    fn new(
        memory: &SessionMemory,
        id: &str,
        f: Option<&Turn>,
        status: SessionMemoryStatus,
        reason: Option<SessionMemoryReason>,
        receipt: Option<CaptureReceipt>,
    ) -> Self {
        Self {
            protocol: frozen_metadata(&memory.authority, id)
                .map(|(_, a)| a.report_protocol())
                .unwrap_or(CHAT_MEMORY_UNAVAILABLE_PROTOCOL),
            conversation_id: f.map(|f| f.session_id.clone()).unwrap_or_default(),
            turn_ordinal: f.map_or(0, |f| f.ordinal),
            run_id: id.into(),
            status,
            semantic_assessment: SemanticAssessment::NotEvaluated,
            reason,
            receipt,
        }
    }
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum WebSessionKind {
    Web,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum WebOwnerSource {
    AuthenticatedWeb,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct WebIngress {
    session_kind: WebSessionKind,
    owner_source: WebOwnerSource,
}
impl WebIngress {
    fn authenticated() -> Self {
        Self {
            session_kind: WebSessionKind::Web,
            owner_source: WebOwnerSource::AuthenticatedWeb,
        }
    }
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Attachment {
    #[serde(skip)]
    task: Option<task_start::TaskAttachment>,
    // This is the original V1 wire shape. V2 is dispatched explicitly below;
    // its required graph field is validated before normalizing this value.
    #[serde(skip)]
    graph_surface: Option<ChatGraphSurface>,
    #[serde(skip)]
    web_ingress: Option<WebIngress>,
    protocol: String,
    request: SessionMemoryRequest,
    authority: String,
    session_id: String,
    source: PathBuf,
    workspace: PathBuf,
    device: u64,
    inode: u64,
    initial_length: u64,
    initial_digest: String,
    nonce: String,
}
impl Attachment {
    fn report_protocol(&self) -> &'static str {
        match self.protocol.as_str() {
            CHAT_MEMORY_PROTOCOL => CHAT_MEMORY_PROTOCOL,
            CHAT_GRAPH_MEMORY_PROTOCOL => CHAT_GRAPH_MEMORY_PROTOCOL,
            CHAT_WEB_MEMORY_PROTOCOL => CHAT_WEB_MEMORY_PROTOCOL,
            CHAT_OPEN_WEB_MEMORY_PROTOCOL => CHAT_OPEN_WEB_MEMORY_PROTOCOL,
            CHAT_TASK_MEMORY_PROTOCOL => CHAT_TASK_MEMORY_PROTOCOL,
            _ => unreachable!("attachment protocol authenticated before normalization"),
        }
    }
    fn validate_tools(&self, names: &[String]) -> Result<()> {
        if let Some(task) = &self.task {
            return task.validate_tools(names);
        }
        match &self.graph_surface {
            Some(graph) => graph.validate_tools(names),
            None if self.open() => recording::surface(names),
            None => recording::closed_surface(names),
        }
    }
    /// An ordinary chat, local or web: whichever tools its configuration
    /// gives it, recorded however a turn went. The graph, task and v3 web
    /// attachments are closed profiles with a recorder that refuses what
    /// it does not expect; the v3 web one has a host built on those
    /// refusals (a stopped turn blocks the conversation until an explicit
    /// resume).
    fn open(&self) -> bool {
        self.task.is_none()
            && self.graph_surface.is_none()
            && (self.web_ingress.is_none() || self.open_web())
    }
    fn open_web(&self) -> bool {
        self.protocol == CHAT_OPEN_WEB_MEMORY_PROTOCOL
    }
    fn turn_limit(&self) -> u64 {
        if self.open() {
            OPEN_MAX_TURNS
        } else {
            MAX_TURNS
        }
    }
    /// The workspace a configuration record names, against this chat's.
    /// The web server records its producer root, under which each chat has
    /// its own directory; a local chat records its own.
    fn configured_in(&self, recorded: &Path) -> Result<bool> {
        let recorded = recorded.canonicalize()?;
        if recorded == self.workspace {
            return Ok(true);
        }
        if self.open_web() && self.workspace.starts_with(&recorded) {
            // Held to what the chat's own workspace is held to: it may
            // contain neither the store nor the transcript being recorded,
            // and never the mecha home. The transcript is data, and a
            // configuration record that names a jail over either is not
            // one this chat ran in.
            authority::exclude_workspace(&self.request, &recorded)?;
            authority::exclude_path(&self.source, &recorded)?;
            crate::work::ensure_outside_mecha_home(&recorded)?;
            return Ok(true);
        }
        Ok(false)
    }
    fn owner_source(&self) -> OwnerSource {
        if self.web_ingress.is_some() {
            OwnerSource::AuthenticatedWeb
        } else {
            OwnerSource::CliChat
        }
    }
    fn session_kind(&self) -> SessionKind {
        if self.web_ingress.is_some() {
            SessionKind::Web
        } else {
            SessionKind::Chat
        }
    }
    fn observation_protocol(&self) -> (&'static str, &'static str) {
        if self.task.is_some() {
            (CHAT_TASK_OBSERVATION_PROTOCOL, CHAT_TASK_RECORDER_VERSION)
        } else if self.open_web() {
            (
                CHAT_OPEN_WEB_OBSERVATION_PROTOCOL,
                CHAT_OPEN_WEB_RECORDER_VERSION,
            )
        } else if self.web_ingress.is_some() {
            (CHAT_WEB_OBSERVATION_PROTOCOL, CHAT_WEB_RECORDER_VERSION)
        } else if self.open() {
            (CHAT_OPEN_OBSERVATION_PROTOCOL, CHAT_OPEN_RECORDER_VERSION)
        } else {
            (CHAT_OBSERVATION_PROTOCOL, CHAT_RECORDER_VERSION)
        }
    }
    fn encoded(&self) -> Result<Vec<u8>> {
        match self.protocol.as_str() {
            CHAT_MEMORY_PROTOCOL => Ok(serde_json::to_vec(self)?), // Preserve original V1 bytes.
            CHAT_TASK_MEMORY_PROTOCOL => {
                let mut wire = serde_json::to_value(self)?;
                wire.as_object_mut().expect("attachment object").insert(
                    "task".into(),
                    serde_json::to_value(
                        self.task
                            .as_ref()
                            .ok_or_else(|| anyhow::anyhow!("task attachment missing"))?,
                    )?,
                );
                Ok(serde_json::to_vec(&wire)?)
            }
            CHAT_GRAPH_MEMORY_PROTOCOL => {
                let mut wire = serde_json::to_value(self)?;
                wire.as_object_mut().expect("attachment object").insert(
                    "graph_surface".into(),
                    serde_json::to_value(
                        self.graph_surface
                            .as_ref()
                            .ok_or_else(|| anyhow::anyhow!("chat graph surface missing"))?,
                    )?,
                );
                Ok(serde_json::to_vec(&wire)?)
            }
            CHAT_WEB_MEMORY_PROTOCOL | CHAT_OPEN_WEB_MEMORY_PROTOCOL => {
                ensure!(
                    self.graph_surface.is_none(),
                    "web graph authority unsupported"
                );
                let mut wire = serde_json::to_value(self)?;
                wire.as_object_mut().expect("attachment object").insert(
                    "ingress".into(),
                    serde_json::to_value(
                        self.web_ingress
                            .as_ref()
                            .ok_or_else(|| anyhow::anyhow!("web ingress missing"))?,
                    )?,
                );
                Ok(serde_json::to_vec(&wire)?)
            }
            _ => anyhow::bail!("unknown chat attachment protocol"),
        }
    }
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Turn {
    attachment: String,
    session_id: String,
    ordinal: u64,
    previous: Option<String>,
    prefix_start: u64,
    start_length: u64,
    start_digest: String,
    owner: OwnerInput,
    dependencies: Vec<RevisionRef>,
    nonce: String,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ChatSeal {
    turn: String,
    length: u64,
    digest: String,
    attempts: Vec<authority::Attempt>,
    payload: HostCapture,
}
#[derive(Debug, thiserror::Error)]
#[error("chat memory conversation already attached")]
pub(super) struct LeaseBusy;

pub(super) struct Lease {
    file: crate::flock::Held,
    path: PathBuf,
}
impl Lease {
    pub(super) fn acquire(a: &Authority, session: &str) -> Result<Self> {
        a.validate()?;
        let path = a.root.join(format!(
            "{}.chat-lock",
            authority::digest(session.as_bytes())
        ));
        if !path.try_exists()? {
            // A racing creator is fine only when the resulting private file validates.
            if let Err(error) = authority::write(&path, b"chat lease") {
                if !path.try_exists()? {
                    return Err(error);
                }
            }
        }
        authority::private(&path, false)?;
        let file = open_nofollow(&path, false)?;
        // SAFETY: owned descriptor; nonblocking so a second attachment refuses.
        ensure!(
            unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0,
            LeaseBusy
        );
        let result = Self {
            file: crate::flock::Held::new(file),
            path,
        };
        result.validate()?;
        Ok(result)
    }
    pub(super) fn validate(&self) -> Result<()> {
        authority::private(&self.path, false)?;
        let named = open_nofollow(&self.path, false)?.metadata()?;
        let held = self.file.metadata()?;
        ensure!(
            named.dev() == held.dev() && named.ino() == held.ino(),
            "chat lease replaced"
        );
        Ok(())
    }
}
// Retained turn ID, receipt, and sealed transcript byte endpoint.
type RetainedTurnCheckpoint = (String, CaptureReceipt, u64);
type ChatContinuation = (Vec<u8>, Option<RetainedTurnCheckpoint>);

pub struct ChatMemory {
    task_runtime: Option<task_host::TaskRuntime>,
    memory: Arc<SessionMemory>,
    attachment: Attachment,
    digest: String,
    lease: Arc<Lease>,
    /// How far this attachment has verified the conversation's chain of
    /// sealed turns. Each turn begins by authenticating that chain; done
    /// from the first turn every time, a conversation's cost grows with
    /// the square of its length (ninety short turns took 285 s). So an open
    /// chat reads only the turns since, on two separate grounds. The
    /// transcript is compared: it must still begin with the bytes that
    /// were verified. The turn files, seals, receipts and the store's
    /// record of each earlier turn are NOT read again: that rests on the
    /// lease alone, which makes this process the only cooperating writer,
    /// and a change made to them underneath a live attachment by anything
    /// else is found by the next attachment, which starts from the first
    /// turn, and not by this one. A closed profile is short and never
    /// takes the shortcut.
    verified: Mutex<Option<Verified>>,
}
/// The last sealed turn the chain was verified through.
#[derive(Clone)]
struct Verified {
    ordinal: u64,
    turn: RetainedTurnCheckpoint,
    /// Of the transcript up to that turn's end.
    prefix_digest: String,
}
/// The most turns an ordinary chat may hold. A closed profile keeps
/// [`MAX_TURNS`].
const OPEN_MAX_TURNS: u64 = 1 << 20;
pub struct ChatMemoryTurn {
    id: String,
    authority: String,
    attachment: String,
    session_id: String,
    state: Arc<Mutex<RunState>>,
}
impl Drop for ChatMemoryTurn {
    fn drop(&mut self) {
        if let Some(live) = self
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .task_live
            .as_ref()
            .and_then(std::sync::Weak::upgrade)
        {
            let _ = live.finish();
        }
    }
}
impl ChatMemoryTurn {
    pub fn run_id(&self) -> &str {
        &self.id
    }
}
/// A recall tool's metadata with nothing behind it.
pub(super) fn schema_of(tool: &dyn Tool) -> impl Tool {
    tracking::ContextSchema::of(tool)
}
fn attachment_path(a: &Authority, session: &str) -> PathBuf {
    a.root
        .join(format!("{}.chat", authority::digest(session.as_bytes())))
}
fn ordinal_path(a: &Authority, session: &str, ordinal: u64) -> PathBuf {
    a.root.join(format!(
        "{}.chat-turn-{ordinal}",
        authority::digest(session.as_bytes())
    ))
}
/// Whether any turn of `session` numbered above `ordinal` was begun, by
/// the names in the authority's directory.
fn begun_after(a: &Authority, session: &str, ordinal: u64) -> Result<bool> {
    let prefix = format!("{}.chat-turn-", authority::digest(session.as_bytes()));
    for entry in std::fs::read_dir(&a.root)? {
        let name = entry?.file_name();
        let later = name
            .to_str()
            .and_then(|name| name.strip_prefix(&prefix))
            .and_then(|n| n.parse::<u64>().ok())
            .is_some_and(|n| n > ordinal);
        if later {
            return Ok(true);
        }
    }
    Ok(false)
}
fn read_private<T: serde::de::DeserializeOwned>(path: &Path, max: usize) -> Result<T> {
    authority::private(path, false)?;
    let value: crate::memory::UniqueValue = serde_json::from_slice(&authority::read(path, max)?)?;
    Ok(serde_json::from_value(value.0)?)
}
fn attachment(a: &Authority, session: &str) -> Result<(Attachment, String)> {
    a.validate()?;
    let path = attachment_path(a, session);
    authority::private(&path, false)?;
    let bytes = authority::read(&path, 65536)?;
    // Parse and hash the same read, including duplicate-key rejection. Do not
    // reserialize historical V1 bytes to derive their authority identity.
    let mut wire: crate::memory::UniqueValue = serde_json::from_slice(&bytes)?;
    let mut web_ingress = None;
    let mut task = None;
    let graph = match wire.0.get("protocol").and_then(|v| v.as_str()) {
        Some(CHAT_TASK_MEMORY_PROTOCOL) => {
            ensure!(
                wire.0.get("graph_surface").is_none() && wire.0.get("ingress").is_none(),
                "task mixed profile"
            );
            task = Some(serde_json::from_value::<task_start::TaskAttachment>(
                wire.0
                    .as_object_mut()
                    .expect("object")
                    .remove("task")
                    .ok_or_else(|| anyhow::anyhow!("task attachment missing"))?,
            )?);
            None
        }
        Some(CHAT_MEMORY_PROTOCOL) => {
            ensure!(
                wire.0.get("graph_surface").is_none() && wire.0.get("ingress").is_none(),
                "V1 attachment cannot contain graph or web authority"
            );
            None
        }
        Some(CHAT_GRAPH_MEMORY_PROTOCOL) => {
            ensure!(
                wire.0.get("ingress").is_none(),
                "V2 attachment cannot contain web authority"
            );
            let graph = wire
                .0
                .as_object_mut()
                .expect("protocol-bearing object")
                .remove("graph_surface")
                .ok_or_else(|| anyhow::anyhow!("chat graph surface missing"))?;
            Some(serde_json::from_value::<ChatGraphSurface>(graph)?)
        }
        Some(CHAT_WEB_MEMORY_PROTOCOL | CHAT_OPEN_WEB_MEMORY_PROTOCOL) => {
            ensure!(
                wire.0.get("graph_surface").is_none(),
                "web graph authority unsupported"
            );
            let ingress = wire
                .0
                .as_object_mut()
                .expect("protocol-bearing object")
                .remove("ingress")
                .ok_or_else(|| anyhow::anyhow!("web ingress missing"))?;
            web_ingress = Some(serde_json::from_value::<WebIngress>(ingress)?);
            None
        }
        _ => anyhow::bail!("unknown chat attachment protocol"),
    };
    let mut value: Attachment = serde_json::from_value(wire.0)?;
    if let Some(graph) = &graph {
        graph.validate(&value.workspace)?;
    }
    value.graph_surface = graph;
    value.web_ingress = web_ingress;
    value.task = task;
    if let Some(task) = &value.task {
        task.validate_tools(&task.tools)?;
    }
    ensure!(
        value.session_id == session && value.authority == a.identity && value.request == a.request,
        "chat attachment authority changed"
    );
    Ok((value, authority::digest(&bytes)))
}
fn source_prefix(a: &Attachment, length: u64) -> Result<Vec<u8>> {
    ensure!(
        length <= authority::SOURCE_MAX as u64,
        "chat prefix exceeds 4 MiB profile"
    );
    let file = open_nofollow(&a.source, false)?;
    let meta = file.metadata()?;
    ensure!(
        meta.nlink() == 1
            && meta.dev() == a.device
            && meta.ino() == a.inode
            && meta.len() >= length,
        "chat source replaced, aliased or truncated"
    );
    let mut bytes = Vec::with_capacity(length as usize);
    file.take(length).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 == length, "chat source truncated");
    Ok(bytes)
}
fn frozen_metadata(a: &Authority, id: &str) -> Result<(Turn, Attachment)> {
    ensure!(
        !authority::claim_exists(&a.file(id, "begin")?)?,
        "ambiguous memory protocol"
    );
    let path = a.file(id, "chat-begin")?;
    let f: Turn = read_private(&path, 65536)?;
    ensure!(
        authority::digest(&authority::read(&path, 65536)?) == id,
        "chat begin changed"
    );
    let (attachment, digest) = attachment(a, &f.session_id)?;
    ensure!(
        f.attachment == digest
            && (1..=attachment.turn_limit()).contains(&f.ordinal)
            && f.owner.source() == attachment.owner_source(),
        "chat turn attachment changed"
    );
    let op = ordinal_path(a, &f.session_id, f.ordinal);
    authority::private(&op, false)?;
    ensure!(
        authority::read(&op, 128)? == id.as_bytes(),
        "chat turn order changed"
    );
    Ok((f, attachment))
}
// Validate the immutable native header without requiring its historical workspace
// to exist. The initial digest binds the original workspace spelling as admitted.
fn validate_source_ingress(a: &Attachment, bytes: &[u8], attachment_digest: &str) -> Result<()> {
    let initial = usize::try_from(a.initial_length)?;
    ensure!(
        initial <= bytes.len() && authority::digest(&bytes[..initial]) == a.initial_digest,
        "chat initial source changed"
    );
    let header = recording::records(&bytes[..initial])?;
    ensure!(
        header.len() == if a.task.is_some() { 2 } else { 1 }
            && matches!(&header[0], Record::Meta(m)
        if m.id == a.session_id && m.kind == Some(a.session_kind())),
        "chat native ingress changed"
    );
    if a.task.is_some() {
        task_start::validate_reservation(a, &header)?;
    }
    let marker_end = bytes[initial..]
        .iter()
        .position(|b| *b == b'\n')
        .ok_or_else(|| anyhow::anyhow!("chat marker unavailable"))?
        + initial
        + 1;
    let marker = recording::records(&bytes[initial..marker_end])?;
    ensure!(
        matches!(marker.as_slice(), [Record::ChatMemory { marker }]
        if marker.protocol == a.protocol && marker.conversation_id == a.session_id
        && marker.authority == a.authority && marker.attachment == attachment_digest),
        "chat attachment marker missing or changed"
    );
    Ok(())
}
fn frozen(a: &Authority, id: &str) -> Result<(Turn, Attachment)> {
    let (f, attachment) = frozen_metadata(a, id)?;
    let prefix = source_prefix(&attachment, f.start_length)?;
    validate_source_ingress(&attachment, &prefix, &f.attachment)?;
    ensure!(
        authority::digest(&prefix) == f.start_digest,
        "chat starting prefix changed"
    );
    Ok((f, attachment))
}
fn seal(a: &Authority, id: &str) -> Result<(ChatSeal, String, Turn)> {
    let (f, attachment) = frozen(a, id)?;
    ensure!(
        !a.file(id, "withdrawn")?.try_exists()?,
        "chat source withdrawn"
    );
    let path = a.file(id, "chat-seal")?;
    let s: ChatSeal = read_private(&path, authority::SOURCE_MAX)?;
    let revision = authority::digest(&authority::read(&path, authority::SOURCE_MAX)?);
    let hash = a.file(id, "chat-seal-hash")?;
    authority::private(&hash, false)?;
    ensure!(
        authority::read(&hash, 128)? == revision.as_bytes(),
        "chat seal changed"
    );
    ensure!(
        s.turn == id
            && s.length > f.start_length
            && s.digest == authority::digest(&source_prefix(&attachment, s.length)?)
            && a.attempts(id)? == s.attempts,
        "chat sealed source changed"
    );
    let (observation, recorder) = attachment.observation_protocol();
    let c = s
        .payload
        .chat_context
        .as_ref()
        .ok_or_else(|| anyhow::anyhow!("chat context missing"))?;
    ensure!(
        s.payload.identity.check_id == id
            && s.payload.identity.session_id == f.session_id
            && ((s.payload.identity.check_version == observation
                && s.payload.identity.evaluator_version == recorder)
                // A local chat begun before the open recorder has earlier
                // turns sealed under the strict one; they stay what they
                // are, and say so in their version.
                || (attachment.open()
                    && s.payload.identity.check_version == CHAT_OBSERVATION_PROTOCOL
                    && s.payload.identity.evaluator_version == CHAT_RECORDER_VERSION))
            && s.payload.binding.authority == a.identity
            && s.payload.binding.locator == id
            && s.payload.scopes == a.request.scopes
            && c.turn_ordinal == f.ordinal
            && c.previous_turn == f.previous
            && c.prefix_start == f.prefix_start
            && c.prefix_length == s.length
            && c.prefix_digest == s.digest
            && s.payload.consulted.starts_with(&f.dependencies),
        "chat seal identity changed"
    );
    OrdinaryObservationCapture::try_from_host(s.payload.clone())?;
    Ok((s, revision, f))
}
pub(super) fn check_binding(a: &Authority, b: &ExternalBinding) -> Result<()> {
    let (_, revision, _) = seal(a, &b.locator)?;
    ensure!(
        b.authority == a.identity && revision == b.revision,
        "chat binding changed"
    );
    Ok(())
}
impl SessionMemory {
    /// Graph-only attachment door. Resume authenticates existing authority
    /// without accepting a replacement live surface; compare it explicitly
    /// with `validate_graph_surface` before provider setup.
    pub fn attach_chat_with_graph(
        self,
        session: &Session,
        mode: ChatAttachMode,
        graph: Option<ChatGraphSurface>,
    ) -> Result<ChatMemory> {
        match mode {
            ChatAttachMode::Create => {
                let surface = graph
                    .as_ref()
                    .ok_or_else(|| anyhow::anyhow!("graph creation requires admitted surface"))?;
                surface.validate(self.execution_workspace()?)?;
            }
            ChatAttachMode::Resume => ensure!(
                graph.is_none(),
                "graph resume must authenticate stored surface first"
            ),
        }
        self.attach_chat_protocol(session, mode, graph, CHAT_GRAPH_MEMORY_PROTOCOL)
    }

    pub fn attach_chat(self, session: &Session, mode: ChatAttachMode) -> Result<ChatMemory> {
        self.attach_chat_protocol(session, mode, None, CHAT_MEMORY_PROTOCOL)
    }
    /// Host-only door: the caller must authenticate the browser's owner intent.
    /// A recorded AuthenticatedWeb label is not HTTP authentication.
    pub fn attach_authenticated_web_chat(
        self,
        session: &Session,
        mode: ChatAttachMode,
    ) -> Result<ChatMemory> {
        self.attach_chat_protocol(session, mode, None, CHAT_WEB_MEMORY_PROTOCOL)
    }
    /// Host-only door for an ordinary web chat: the same authenticated
    /// ingress, recorded by the open recorder.
    pub fn attach_open_web_chat(
        self,
        session: &Session,
        mode: ChatAttachMode,
    ) -> Result<ChatMemory> {
        self.attach_chat_protocol(session, mode, None, CHAT_OPEN_WEB_MEMORY_PROTOCOL)
    }
    fn attach_chat_protocol(
        self,
        session: &Session,
        mode: ChatAttachMode,
        graph: Option<ChatGraphSurface>,
        protocol: &str,
    ) -> Result<ChatMemory> {
        let workspace = self.execution_workspace()?.to_path_buf();
        let web = matches!(
            protocol,
            CHAT_WEB_MEMORY_PROTOCOL | CHAT_OPEN_WEB_MEMORY_PROTOCOL
        );
        let kind = if web {
            SessionKind::Web
        } else {
            SessionKind::Chat
        };
        ensure!(
            session.meta.kind == Some(kind),
            "chat native ingress does not match selected profile"
        );
        self.authority.validate()?;
        authority::exclude_path(&session.path, &workspace)?;
        let lease = Lease::acquire(&self.authority, &session.meta.id)?;
        if matches!(mode, ChatAttachMode::Create) {
            ensure!(
                !attachment_path(&self.authority, &session.meta.id).try_exists()?,
                "chat already attached"
            );
            ensure!(
                !self
                    .authority
                    .root
                    .join(format!(
                        "{}.session",
                        authority::digest(session.meta.id.as_bytes())
                    ))
                    .try_exists()?,
                "session already has one-shot authority"
            );
            let bytes = authority::read(&session.path, authority::SOURCE_MAX)?;
            let rs = recording::records(&bytes)?;
            ensure!(
                rs.len() == 1
                    && matches!(&rs[0],Record::Meta(m) if m.id==session.meta.id && m.kind==Some(kind) && m.workspace.canonicalize().is_ok_and(|w|w==workspace)),
                "chat attachment requires fresh recorded chat"
            );
            let meta = open_nofollow(&session.path, false)?.metadata()?;
            ensure!(meta.nlink() == 1, "chat source aliased");
            let a = Attachment {
                task: None,
                graph_surface: graph,
                web_ingress: web.then(WebIngress::authenticated),
                protocol: protocol.into(),
                request: self.request.clone(),
                authority: self.authority.identity.clone(),
                session_id: session.meta.id.clone(),
                source: session.path.clone(),
                workspace: workspace.clone(),
                device: meta.dev(),
                inode: meta.ino(),
                initial_length: bytes.len() as u64,
                initial_digest: authority::digest(&bytes),
                nonce: uuid::Uuid::new_v4().to_string(),
            };
            let data = a.encoded()?;
            authority::write(&attachment_path(&self.authority, &session.meta.id), &data)?;
            session.append(&Record::ChatMemory {
                marker: ChatMemoryMarker {
                    protocol: protocol.into(),
                    conversation_id: session.meta.id.clone(),
                    authority: self.authority.identity.clone(),
                    attachment: authority::digest(&data),
                },
            })?;
        }
        let (attachment, digest) = attachment(&self.authority, &session.meta.id)?;
        ensure!(
            attachment.protocol == protocol,
            "chat memory protocol does not match selected profile"
        );
        ensure!(
            attachment.workspace == workspace && attachment.source == session.path,
            "chat workspace/source changed"
        );
        let chat = ChatMemory {
            task_runtime: None,
            memory: Arc::new(self),
            attachment,
            digest,
            lease: Arc::new(lease),
            verified: Mutex::new(None),
        };
        chat.continuation()?;
        Ok(chat)
    }
    /// Protocol discrimination never falls back after a malformed or dual claim.
    pub fn is_chat_capture(&self, id: &str) -> Result<bool> {
        self.authority.validate()?;
        let chat = authority::claim_exists(&self.authority.file(id, "chat-begin")?)?;
        let ordinary = authority::claim_exists(&self.authority.file(id, "begin")?)?;
        ensure!(chat != ordinary, "memory capture missing or ambiguous");
        if chat {
            frozen_metadata(&self.authority, id)?;
        } else {
            self.authority.frozen(id)?;
        }
        Ok(chat)
    }
    pub fn retry_chat(&self, id: &str) -> ChatMemoryReport {
        let prepared = (|| -> Result<_> {
            let (f, _) = frozen_metadata(&self.authority, id)?;
            let lease = Lease::acquire(&self.authority, &f.session_id)?;
            Ok((f, lease))
        })();
        match prepared {
            Ok((f, _lease)) => {
                if let Ok((_, a)) = frozen_metadata(&self.authority, id) {
                    if a.task.is_some() && task_audit::recover(self, id).is_err() {
                        return ChatMemoryReport::new(
                            self,
                            id,
                            Some(&f),
                            SessionMemoryStatus::Pending,
                            Some(SessionMemoryReason::RecordingUnavailable),
                            None,
                        );
                    }
                }
                retry(self, id, Some(&f))
            }
            Err(_) => ChatMemoryReport::new(
                self,
                id,
                None,
                SessionMemoryStatus::Unavailable,
                Some(SessionMemoryReason::SourceUnavailable),
                None,
            ),
        }
    }
    pub fn forget_chat(&self, id: &str) -> Result<ForgetReport> {
        let (f, _) = frozen_metadata(&self.authority, id)?;
        let _lease = Lease::acquire(&self.authority, &f.session_id)?;
        // Forget remains possible when a source vanished or was edited.
        let path = self.authority.file(id, "chat-seal")?;
        let s: ChatSeal = read_private(&path, authority::SOURCE_MAX)?;
        ensure!(
            s.turn == id && s.payload.identity.session_id == f.session_id,
            "chat seal identity changed"
        );
        let hash = self.authority.file(id, "chat-seal-hash")?;
        ensure!(
            authority::read(&hash, 128)?
                == authority::digest(&authority::read(&path, authority::SOURCE_MAX)?).as_bytes(),
            "chat seal changed"
        );
        let source = s
            .payload
            .originals
            .first()
            .ok_or_else(|| anyhow::anyhow!("chat originals missing"))?
            .source
            .clone();
        if !self.authority.file(id, "withdrawn")?.try_exists()? {
            authority::write(&self.authority.file(id, "withdrawn")?, b"withdrawn")?;
        }
        self.memory()?.forget(&source)
    }
}
/// What forgetting a session removed from memory.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SessionForgotten {
    /// Records purged from the store, derived ones included.
    pub records: usize,
    /// The authority's own files for the session: its attachment, its
    /// turn order, and each run's or turn's begin, seal and results.
    pub files: usize,
}

impl SessionMemory {
    /// Forget a whole session: every record it left in the store, and every
    /// file the authority keeps for it. A seal holds the passages it
    /// sealed, so the files are content and not only bookkeeping.
    ///
    /// The session's own files are named by the digest of its id; the files
    /// of its runs and turns are named by ids those hold. The store is
    /// purged first and the pointers are removed last, so a failure at any
    /// step leaves a second forget every id to follow.
    pub fn forget_session(&self, session: &str) -> Result<SessionForgotten> {
        self.forget_session_then(session, || ())
    }

    /// [`Self::forget_session`], with something run once the store's purge
    /// has returned: the seam a test writes through.
    #[doc(hidden)]
    pub fn forget_session_then(
        &self,
        session: &str,
        after_purge: impl FnOnce(),
    ) -> Result<SessionForgotten> {
        self.authority.validate()?;
        let own = authority::digest(session.as_bytes());
        let lock = self.authority.root.join(format!("{own}.chat-lock"));
        // Held throughout, and the lock file unlinked while it is still
        // held, so no other writer of this session can come in between.
        // Acquiring makes the file where the session never attached; it
        // goes at the end like any other.
        let attached = lock.try_exists()?;
        let lease = Lease::acquire(&self.authority, session)?;
        let swept = (|| -> Result<(usize, usize)> {
            // The appraisals this session may yet be given: found or not,
            // their fixed sources are suppressed, and before the purge. The
            // purge ends in a rewrite of the file that a concurrent writer
            // waits out and then commits after, so suppressing second would
            // leave it a gap to land in.
            self.suppress_appraisals(session)?;
            self.suppress_notes(session)?;
            let records = self.memory()?.forget_session(session)?.objects;
            after_purge();
            let mut names = Vec::new();
            let mut ids = std::collections::BTreeSet::new();
            for entry in std::fs::read_dir(&self.authority.root)? {
                let name = entry?.file_name();
                let Some(name) = name.to_str().map(str::to_owned) else {
                    continue;
                };
                let Some(suffix) = name.strip_prefix(&own).and_then(|s| s.strip_prefix('.')) else {
                    continue;
                };
                if suffix == "session"
                    || suffix.starts_with("chat-turn-")
                    || suffix.starts_with("task-range-")
                {
                    // The pointer is the only way back to the run's own files,
                    // and those hold sealed passages: one that does not name a
                    // run stops the forget, since deleting it would leave them
                    // where nothing could find them again.
                    let bytes = authority::read(&self.authority.root.join(&name), 128)?;
                    let id = String::from_utf8(bytes)
                        .map_err(|_| anyhow::anyhow!("{name} does not name a run"))?;
                    self.authority
                        .file(&id, "begin")
                        .map_err(|_| anyhow::anyhow!("{name} does not name a run"))?;
                    ids.insert(id);
                }
                names.push(name);
            }
            for entry in std::fs::read_dir(&self.authority.root)? {
                let name = entry?.file_name();
                let Some(name) = name.to_str() else { continue };
                if name.split_once('.').is_some_and(|(id, _)| ids.contains(id)) {
                    names.push(name.to_owned());
                }
            }
            // The runs' files first and the session's pointers after them: a
            // pointer is the only index into the files it names, so a failure
            // part-way leaves one for the next forget to follow. The lock is
            // last of all.
            let own_prefix = format!("{own}.");
            let lock_name = format!("{own}.chat-lock");
            names.retain(|n| *n != lock_name);
            names.sort_by_key(|n| (n.starts_with(&own_prefix), n.clone()));
            names.dedup();
            let mut files = 0;
            for name in &names {
                std::fs::remove_file(self.authority.root.join(name))?;
                files += 1;
            }
            Ok((records, files))
        })();
        // The lock goes with the rest, and also where the forget failed for
        // a session that never attached: acquiring made it, and a refused
        // forget should leave nothing it did not find.
        if swept.is_ok() || !attached {
            std::fs::remove_file(&lock)?;
        }
        drop(lease);
        let (records, files) = swept?;
        let files = files + usize::from(attached);
        Ok(SessionForgotten { records, files })
    }
}
fn retry(memory: &SessionMemory, id: &str, known: Option<&Turn>) -> ChatMemoryReport {
    let prepared = (|| -> Result<_> {
        let (mut s, revision, f) = seal(&memory.authority, id)?;
        s.payload.binding.revision = revision;
        Ok((s.payload, f))
    })();
    let (payload, f) = match prepared {
        Ok(p) => p,
        Err(_) => {
            return ChatMemoryReport::new(
                memory,
                id,
                known,
                SessionMemoryStatus::Unavailable,
                Some(SessionMemoryReason::SourceUnavailable),
                None,
            )
        }
    };
    let mut db = match memory.memory() {
        Ok(m) => m,
        Err(_) => {
            return ChatMemoryReport::new(
                memory,
                id,
                Some(&f),
                SessionMemoryStatus::Pending,
                Some(SessionMemoryReason::AdmissionUnavailable),
                None,
            )
        }
    };
    if db
        .validate_dependency_roots(&payload.consulted, &memory.access())
        .is_err()
    {
        return ChatMemoryReport::new(
            memory,
            id,
            Some(&f),
            SessionMemoryStatus::Unavailable,
            Some(SessionMemoryReason::SourceUnavailable),
            None,
        );
    }
    let admitted = (|| -> Result<_> {
        let receipt = db.admit_ordinary_observation(
            OrdinaryObservationCapture::try_from_host(payload)?,
            &memory.access(),
        )?;
        let path = memory.authority.file(id, "chat-retained")?;
        if path.try_exists()? {
            let previous: CaptureReceipt = read_private(&path, 65536)?;
            ensure!(previous == receipt, "chat receipt changed");
        } else {
            authority::write(&path, &serde_json::to_vec(&receipt)?)?;
        }
        Ok(receipt)
    })();
    match admitted {
        Ok(r) => ChatMemoryReport::new(
            memory,
            id,
            Some(&f),
            SessionMemoryStatus::Retained,
            None,
            Some(r),
        ),
        Err(_) => ChatMemoryReport::new(
            memory,
            id,
            Some(&f),
            SessionMemoryStatus::Pending,
            Some(SessionMemoryReason::AdmissionUnavailable),
            None,
        ),
    }
}
impl ChatMemory {
    pub fn conversation_id(&self) -> &str {
        &self.attachment.session_id
    }
    pub fn validate_surface(
        &self,
        names: &[String],
        workspace: &Path,
        grants: &[crate::grant::Grant],
    ) -> Result<()> {
        self.lease.validate()?;
        if let Some(task) = &self.attachment.task {
            self.memory
                .validate_task_surface(names, workspace, grants)?;
            task.validate_tools(names)?;
            return Ok(());
        }
        let graph = self.graph_surface()?;
        if let Some(graph) = graph {
            ensure!(grants.is_empty(), "ordinary memory does not support grants");
            ensure!(
                workspace.canonicalize()? == self.memory.execution_workspace()?,
                "ordinary memory workspace changed"
            );
            graph.validate(self.memory.execution_workspace()?)?;
            graph.validate_tools(names)?;
            authority::exclude_workspace(&self.memory.request, workspace)?;
            Ok(())
        } else if !self.attachment.open() {
            // A closed profile in the library as well as in its host: no
            // grant at all, and the closed tool list.
            ensure!(grants.is_empty(), "ordinary memory does not support grants");
            recording::closed_surface(names)?;
            self.memory.validate_surface(names, workspace, grants)
        } else {
            // A grant that reaches the store or this conversation's
            // transcript is refused; any other is the owner's exception.
            authority::exclude_grants(&self.memory.request, Some(&self.attachment.source), grants)?;
            self.memory.validate_surface(names, workspace, grants)
        }
    }
    /// The grants a conversation holds now, against the store and this
    /// transcript. A host asks before each turn: `/grant` may add one
    /// between turns, and `grant::admit` does not know where a manifest
    /// placed a store.
    pub fn validate_grants(&self, grants: &[crate::grant::Grant]) -> Result<()> {
        authority::exclude_grants(&self.memory.request, Some(&self.attachment.source), grants)
    }
    /// Whether this is an ordinary chat rather than a closed profile: its
    /// host goes on without remembering a turn the recorder cannot capture.
    pub fn is_open(&self) -> bool {
        self.attachment.open()
    }
    /// Authenticates immutable private attachment bytes, without runtime I/O.
    pub fn graph_surface(&self) -> Result<Option<ChatGraphSurface>> {
        self.lease.validate()?;
        let (a, digest) = attachment(&self.memory.authority, &self.attachment.session_id)?;
        ensure!(digest == self.digest, "chat attachment replaced");
        Ok(a.graph_surface)
    }
    pub fn validate_graph_surface(&self, actual: &ChatGraphSurface) -> Result<()> {
        actual.validate(&self.attachment.workspace)?;
        ensure!(
            self.graph_surface()?.as_ref() == Some(actual),
            "chat graph surface changed"
        );
        Ok(())
    }
    /// Stable schema before Config. Dispatch refuses until begin_turn binds a
    /// tracked reader; this placeholder retains metadata only, never storage.
    pub fn context_tool(&self) -> Result<Arc<dyn Tool>> {
        self.lease.validate()?;
        let reader = crate::tool::goal_memory::GoalMemory::open_chat_with_storage_and_source_guard(
            &self.memory.request.db,
            self.memory.storage.clone(),
            self.memory.access(),
            self.memory.request.account.clone(),
            self.memory.authority.clone(),
        )?;
        Ok(Arc::new(tracking::ContextSchema::of(&reader)))
    }
    fn continuation(&self) -> Result<ChatContinuation> {
        self.lease.validate()?;
        self.memory.authority.validate()?;
        let (a, d) = attachment(&self.memory.authority, &self.attachment.session_id)?;
        ensure!(d == self.digest, "chat attachment replaced");
        authority::exclude_workspace(&self.memory.request, &a.workspace)?;
        authority::exclude_path(&a.source, &a.workspace)?;
        let bytes = authority::read(&a.source, authority::SOURCE_MAX)?;
        ensure!(
            a.initial_length <= bytes.len() as u64,
            "chat initial source truncated"
        );
        ensure!(
            source_prefix(&a, bytes.len() as u64)? == bytes
                && authority::digest(&bytes[..a.initial_length as usize]) == a.initial_digest,
            "chat source changed"
        );
        validate_source_ingress(&a, &bytes, &d)?;
        let records = recording::records(&bytes)?;
        let transcript = Session::parse(&a.source, std::str::from_utf8(&bytes)?)?;
        // Every grant the transcript records, before a turn begins.
        if a.open() {
            authority::exclude_grants(
                &self.memory.request,
                Some(&a.source),
                &transcript.convo.grants,
            )?;
        }
        ensure!(
            transcript.chat_memory
                == Some(ChatMemoryMarker {
                    protocol: a.protocol.clone(),
                    conversation_id: a.session_id.clone(),
                    authority: self.memory.authority.identity.clone(),
                    attachment: d
                }),
            "chat attachment marker missing or changed"
        );
        let mut last: Option<RetainedTurnCheckpoint> = None;
        let mut endpoint = 0;
        let mut gap = false;
        let mut sealed = 0;
        let mut first = 1;
        // Picked up where this attachment left off, when the transcript
        // still begins with the bytes that were verified. An open chat
        // only: a closed profile is short, and walks its whole chain at
        // every turn as it always did.
        let known = self
            .verified
            .lock()
            .map_err(|_| anyhow::anyhow!("chat verification unavailable"))?
            .clone()
            .filter(|_| a.open());
        if let Some(known) = known {
            let end = usize::try_from(known.turn.2)?;
            if bytes.len() >= end && authority::digest(&bytes[..end]) == known.prefix_digest {
                endpoint = known.turn.2;
                sealed = known.ordinal;
                first = known.ordinal + 1;
                last = Some(known.turn);
            }
        }
        let db = self.memory.memory()?;
        for ordinal in first..=a.turn_limit() {
            let path = ordinal_path(&self.memory.authority, &a.session_id, ordinal);
            if !path.try_exists()? {
                // An ordinary chat's turns are numbered without a gap by
                // construction (`ordinal_after`), and may be many: the
                // first ordinal not begun ends the walk, once no later one
                // is seen to have begun. One listing answers that for a
                // gap of any width, where a probe of the next ordinal
                // answers it for a gap of one.
                if a.open() {
                    ensure!(
                        !begun_after(&self.memory.authority, &a.session_id, ordinal)?,
                        "chat turn order has a gap"
                    );
                    break;
                }
                gap = true;
                continue;
            }
            ensure!(!gap, "chat turn order has a gap");
            authority::private(&path, false)?;
            let id = String::from_utf8(authority::read(&path, 128)?)?;
            // An ordinary chat passes over a turn that began and was never
            // sealed: the recorder could not capture it, or the process
            // died in it. Its records stay in the transcript as part of
            // what the next turn continues from, and its taint with them.
            // A seal that exists and does not verify is still a refusal.
            // A turn that was retained and has since lost its seal is not
            // one of these: its record is in the store, and the chain is
            // verified through it or not continued.
            if a.open()
                && !self.memory.authority.file(&id, "chat-seal")?.try_exists()?
                && !self
                    .memory
                    .authority
                    .file(&id, "chat-retained")?
                    .try_exists()?
            {
                frozen_metadata(&self.memory.authority, &id)?;
                continue;
            }
            let (mut s,revision,f)=seal(&self.memory.authority,&id).map_err(|e|anyhow::anyhow!("chat has an unfinished or unavailable turn; retry a sealed capture or start a fresh chat: {e:#}"))?;
            ensure!(
                f.ordinal == ordinal
                    && f.previous == last.as_ref().map(|(id, _, _)| id.clone())
                    && f.prefix_start == endpoint
                    && f.start_length >= endpoint,
                "chat turn chain changed"
            );
            s.payload.binding.revision = revision;
            let receipt = db.retained_ordinary_capture(&s.payload, &self.memory.access())?;
            let recorded: CaptureReceipt =
                read_private(&self.memory.authority.file(&id, "chat-retained")?, 65536)?;
            ensure!(recorded == receipt, "chat retained receipt changed");
            endpoint = s.length;
            sealed = ordinal;
            last = Some((id, receipt, endpoint));
        }
        if let Some(turn) = &last {
            *self
                .verified
                .lock()
                .map_err(|_| anyhow::anyhow!("chat verification unavailable"))? = Some(Verified {
                ordinal: sealed,
                turn: turn.clone(),
                prefix_digest: authority::digest(&bytes[..usize::try_from(endpoint)?]),
            });
        }
        // Only startup Config records may follow the last retained turn.
        let mut offset = 0usize;
        for record in records {
            let end = offset + bytes[offset..].iter().position(|b| *b == b'\n').unwrap() + 1;
            if offset >= endpoint as usize {
                match record {
                    Record::Meta(_) | Record::ChatMemory { .. } if last.is_none() => {}
                    Record::Config(c) => {
                        ensure!(
                            a.configured_in(&c.workspace)?,
                            "chat configuration workspace changed"
                        );
                        a.validate_tools(&c.tools)?;
                    }
                    // Between an ordinary chat's turns: a late result, a
                    // title, a turn passed over. The next turn starts from
                    // all of it. Never a second header or marker.
                    Record::Meta(_) | Record::ChatMemory { .. } => {
                        anyhow::bail!("chat has an unsealed tail; start a fresh chat")
                    }
                    _ if a.open() => {}
                    _ => anyhow::bail!("chat has an unsealed tail; start a fresh chat"),
                }
            }
            offset = end;
        }
        Ok((bytes, last))
    }
    pub fn next_turn_ordinal(&self) -> Result<u64> {
        let (_, last) = self.continuation()?;
        self.ordinal_after(last.as_ref())
    }
    fn ordinal_after(&self, last: Option<&RetainedTurnCheckpoint>) -> Result<u64> {
        let ordinal = if self.attachment.open() {
            // After every turn begun, sealed or passed over.
            // From the last turn verified, not from the first.
            let mut next = self
                .verified
                .lock()
                .ok()
                .and_then(|v| v.as_ref().map(|v| v.ordinal + 1))
                .unwrap_or(1);
            while next <= OPEN_MAX_TURNS
                && ordinal_path(&self.memory.authority, &self.attachment.session_id, next)
                    .try_exists()?
            {
                next += 1;
            }
            next
        } else {
            match last {
                Some((id, _, _)) => frozen(&self.memory.authority, id)?.0.ordinal + 1,
                None => 1,
            }
        };
        ensure!(
            ordinal <= self.attachment.turn_limit(),
            "chat turn limit reached; start a fresh chat"
        );
        Ok(ordinal)
    }
    /// Authenticated web hosts reserve this ordinal before preparing any provider.
    pub fn begin_authenticated_web_turn(
        &mut self,
        session: &Session,
        owner: &OwnerInput,
        expected_ordinal: u64,
    ) -> Result<ChatMemoryTurn> {
        ensure!(
            self.attachment.protocol == CHAT_WEB_MEMORY_PROTOCOL,
            "web turn requires web attachment"
        );
        self.begin_turn_for(session, owner, Some(expected_ordinal))
    }
    /// An ordinary web chat's turn. Its host queues and steers as any web
    /// chat does, so there is no ordinal for a browser to have reserved.
    pub fn begin_open_web_turn(
        &mut self,
        session: &Session,
        owner: &OwnerInput,
    ) -> Result<ChatMemoryTurn> {
        ensure!(
            self.attachment.open_web(),
            "open web turn requires an open web attachment"
        );
        self.begin_turn_for(session, owner, None)
    }
    pub fn begin_turn(&mut self, session: &Session, owner: &OwnerInput) -> Result<ChatMemoryTurn> {
        ensure!(
            self.attachment.web_ingress.is_none(),
            "CLI turn requires CLI attachment"
        );
        self.begin_turn_for(session, owner, None)
    }
    fn begin_turn_for(
        &mut self,
        session: &Session,
        owner: &OwnerInput,
        expected_ordinal: Option<u64>,
    ) -> Result<ChatMemoryTurn> {
        // An ordinary chat takes a line of any length an owner input may
        // be; its passage holds the head. A closed profile keeps its bound.
        ensure!(
            session.path == self.attachment.source
                && session.meta.id == self.attachment.session_id
                && session.meta.kind == Some(self.attachment.session_kind())
                && owner.source() == self.attachment.owner_source()
                && (self.attachment.open() || owner.text().len() <= 2048),
            "chat owner input unavailable (a closed profile takes at most 2048 bytes)"
        );
        let (bytes, last) = self.continuation()?;
        let ordinal = self.ordinal_after(last.as_ref())?;
        ensure!(
            expected_ordinal.is_none_or(|expected| expected == ordinal),
            "chat turn ordinal changed"
        );
        let transcript = Session::parse(&session.path, std::str::from_utf8(&bytes)?)?;
        ensure!(
            !transcript.configs.is_empty(),
            "chat memory requires recorded tool configuration"
        );
        if let Some(version) = transcript.convo.goal_context.current() {
            // A closed profile's sidecar repeats every owner line, and is
            // bounded; an ordinary chat's names only the turn's own.
            ensure!(
                (self.attachment.open() || version.owner_inputs().len() < 64)
                    && version
                        .owner_inputs()
                        .iter()
                        .all(|input| input.source() == self.attachment.owner_source()),
                "chat context owner limit reached; start a fresh chat"
            );
        }
        ensure!(
            bytes.len() + owner.text().len() + 4096 < authority::SOURCE_MAX,
            "chat transcript approaches its size limit; start a fresh chat"
        );
        let f = Turn {
            attachment: self.digest.clone(),
            session_id: session.meta.id.clone(),
            ordinal,
            previous: last.as_ref().map(|(id, _, _)| id.clone()),
            prefix_start: last.as_ref().map_or(0, |(_, _, n)| *n),
            start_length: bytes.len() as u64,
            start_digest: authority::digest(&bytes),
            owner: owner.clone(),
            dependencies: last.map(|(_, r, _)| vec![r.projection]).unwrap_or_default(),
            nonce: uuid::Uuid::new_v4().to_string(),
        };
        let data = serde_json::to_vec(&f)?;
        let id = authority::digest(&data);
        authority::write(&self.memory.authority.file(&id, "chat-begin")?, &data)?;
        authority::write(
            &ordinal_path(&self.memory.authority, &f.session_id, f.ordinal),
            id.as_bytes(),
        )?;
        Ok(ChatMemoryTurn {
            id,
            authority: self.memory.authority.identity.clone(),
            attachment: self.digest.clone(),
            session_id: self.attachment.session_id.clone(),
            state: Arc::new(Mutex::new(RunState::default())),
        })
    }
    pub fn goal_memory(&self, turn: &ChatMemoryTurn) -> Result<Arc<dyn Tool>> {
        self.lease.validate()?;
        ensure!(
            turn.authority == self.memory.authority.identity
                && turn.attachment == self.digest
                && turn.session_id == self.attachment.session_id,
            "chat turn authority changed"
        );
        let mut state = turn
            .state
            .lock()
            .map_err(|_| anyhow::anyhow!("chat tracking unavailable"))?;
        ensure!(
            !state.tool_created && !state.sealed,
            "chat tool already bound"
        );
        let (f, _) = frozen(&self.memory.authority, &turn.id)?;
        self.memory
            .memory()?
            .validate_dependency_roots(&f.dependencies, &self.memory.access())?;
        let inner = crate::tool::goal_memory::GoalMemory::open_chat_with_storage_and_source_guard(
            &self.memory.request.db,
            self.memory.storage.clone(),
            self.memory.access(),
            self.memory.request.account.clone(),
            self.memory.authority.clone(),
        )?;
        state.tool_created = true;
        Ok(Arc::new(tracking::TrackedChat {
            inner,
            authority: self.memory.authority.clone(),
            id: turn.id.clone(),
            state: turn.state.clone(),
            storage: self.memory.storage.clone(),
            lease: self.lease.clone(),
        }))
    }
    pub fn finish_turn(&mut self, turn: &ChatMemoryTurn) -> ChatMemoryReport {
        if let Some(live) = turn
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .task_live
            .as_ref()
            .and_then(std::sync::Weak::upgrade)
        {
            let _ = live.finish();
        }
        let prepared = (|| -> Result<Turn> {
            self.lease.validate()?;
            ensure!(
                turn.authority == self.memory.authority.identity
                    && turn.attachment == self.digest
                    && turn.session_id == self.attachment.session_id,
                "chat authority changed"
            );
            if self.attachment.task.is_some() {
                task_audit::recover(&self.memory, &turn.id)?;
            }
            let mut state = turn
                .state
                .lock()
                .map_err(|_| anyhow::anyhow!("chat tracking unavailable"))?;
            let (f, a) = frozen(&self.memory.authority, &turn.id)?;
            if !self
                .memory
                .authority
                .file(&turn.id, "chat-seal")?
                .try_exists()?
            {
                // A turn that was passed over stays passed over: sealing
                // it now would take in the turns begun since.
                ensure!(
                    f.ordinal == a.turn_limit()
                        || !ordinal_path(&self.memory.authority, &f.session_id, f.ordinal + 1)
                            .try_exists()?,
                    "chat turn was passed over"
                );
                let bytes = authority::read(&a.source, authority::SOURCE_MAX)?;
                source_prefix(&a, bytes.len() as u64)?;
                let attempts = self.memory.authority.attempts(&turn.id)?;
                let payload = capture::capture(&self.memory, &f, &a, &bytes, &attempts, &turn.id)?;
                let s = ChatSeal {
                    turn: turn.id.clone(),
                    length: bytes.len() as u64,
                    digest: authority::digest(&bytes),
                    attempts,
                    payload,
                };
                let data = serde_json::to_vec(&s)?;
                authority::write(&self.memory.authority.file(&turn.id, "chat-seal")?, &data)?;
                authority::write(
                    &self.memory.authority.file(&turn.id, "chat-seal-hash")?,
                    authority::digest(&data).as_bytes(),
                )?;
            }
            state.sealed = true;
            Ok(f)
        })();
        match prepared {
            Ok(f) => retry(&self.memory, &turn.id, Some(&f)),
            Err(e) => {
                tracing::warn!(error=%e,"chat retention unavailable");
                let known = frozen_metadata(&self.memory.authority, &turn.id)
                    .ok()
                    .map(|(f, _)| f);
                ChatMemoryReport::new(
                    &self.memory,
                    &turn.id,
                    known.as_ref(),
                    SessionMemoryStatus::Unavailable,
                    Some(SessionMemoryReason::RecordingUnavailable),
                    None,
                )
            }
        }
    }
}

#[cfg(test)]
mod task_tests;
