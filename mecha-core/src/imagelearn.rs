//! What the owner made of the pictures: a verdict per act, kept to learn
//! from (`docs/IMAGE-LEARNING-DESIGN.md`).
//!
//! **Step 1 records and nothing reads it back into a render.** A 👍, a 👎
//! with its reason, a Redraw, a version built on, a download, a save to the
//! library, a version picked over the ones shown beside it: each is one line
//! of `~/.mecha/imagelearn/events.jsonl`, keyed by the picture's sha256, and
//! every picture a line verdicts is pinned by its bytes under `blobs/`. What
//! learns from them comes in later steps, all reading this file. The one
//! reader today is the card itself, which shows the tap standing on its
//! picture ([`Read::taps`]).
//!
//! The rules the file keeps, each the design's (§5):
//!
//! - **A line holds pointers and closed names, never words.** No scene, no
//!   prompt, no persona line: those are joined by the picture's sha when
//!   read. The kind and the reason are closed enums, and an unknown one
//!   loads as [`Kind::Unknown`] or [`Reason::Unknown`] rather than failing
//!   the file — a closed enum on an append-only store is a wire format.
//! - **Only a kept chat records** ([`Kept`]). An incognito chat has a room
//!   and no [`Session`], so it cannot build one, and nothing it shows the
//!   owner reaches this store, whose home outlives the room.
//! - **Only a picture inside the chat's workspace is recorded**
//!   ([`Picture`]). Its bytes are read through the workspace's own jail, and
//!   there is no other way to build one, so a path a page names never
//!   reaches this store unresolved.
//! - **A tap can be taken back, and the last one stands** ([`Kind::Clear`],
//!   [`Read::taps`]). The file is append-only, so a 👍 pressed by mistake is
//!   answered by a later line, never by editing the first.
//! - **The pins are this store's own copies**, never `imagelib/blobs/`, whose
//!   collector deletes any blob no library entry names. A pin is bounded by
//!   the owner's byte budget ([`Settings::pin_budget_mb`]); at the budget a
//!   new pin is refused and the refusal is written on the event's own line,
//!   never an oldest-first eviction of what the owner liked.
//! - **A forgotten chat takes its lines, its pins and what the judges said
//!   of its pictures** ([`Store::forget`], [`calibrate`]),
//!   leaving any picture another chat's line still names.
//! - **Development runs are hidden by default** ([`Event::owner_use`]): the
//!   line carries its chat's [`SessionKind`] from the moment it is written,
//!   because a mark added later cannot label lines already on file. Their
//!   lines pin nothing ([`Event::pins`]): a smoke test against the real
//!   store must not spend the owner's budget, which nothing evicts.

pub mod calibrate;

use crate::session::{Session, SessionKind};
use crate::workspace_files::WorkspaceFiles;
use anyhow::{bail, Context, Result};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sha2::Digest;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// The store's directory under a mecha home.
pub const DIR: &str = "imagelearn";
/// The append-only record.
pub const EVENTS: &str = "events.jsonl";
/// The pinned pictures, by content address.
pub const BLOBS: &str = "blobs";
/// The largest picture pinned. A render is a few megabytes; anything near
/// this is not one of the server's pictures.
pub const MAX_PICTURE_BYTES: u64 = 64 * 1024 * 1024;

/// Where a mecha home keeps the store.
pub fn dir_in(home: &Path) -> PathBuf {
    home.join(DIR)
}

// ── settings ────────────────────────────────────────────────────────────

/// `[image_learning]`: the owner's settings for what learns from verdicts
/// (§10). Global-file only: `merge_file` strips the table from a project
/// layer, so a cloned repository can never switch [`Promote::Auto`] on.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    /// IL6: whether a bank candidate waits for the owner (`ask`) or is
    /// accepted when it passes its gates (`auto`). Compile changes and LoRA
    /// swaps wait for the owner in either mode.
    pub promote: Promote,
    /// IL7: the agreement with the owner's picks the taste model must reach
    /// on the uniform holdout before it may rank anything.
    pub taste_agreement: f64,
    /// IL7: how many holdout pairs that agreement is read over, at least.
    pub taste_pairs: u32,
    /// IL8: how many pairs a morning's contact sheet shows.
    pub sheet_pairs: u32,
    /// IL8: how many of those are drawn uniformly, for the holdout. Never
    /// more than [`Settings::sheet_pairs`].
    pub sheet_uniform: u32,
    /// IL13: the bytes the pinned pictures may hold, in mebibytes. At the
    /// budget a new pin is refused and said, never an old one evicted.
    pub pin_budget_mb: u64,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            promote: Promote::Ask,
            taste_agreement: 0.70,
            taste_pairs: 50,
            sheet_pairs: 8,
            sheet_uniform: 2,
            // About 1,100 pictures at the 1.7 MB a recent render averages
            // (648 renders since 2026-09-01 held 1.1 GB, measured 2026-12-10).
            pin_budget_mb: 2048,
        }
    }
}

impl Settings {
    /// What is wrong with these settings, in words with the fix, or `None`.
    pub fn problem(&self) -> Option<String> {
        if !(self.taste_agreement > 0.5 && self.taste_agreement <= 1.0) {
            return Some(format!(
                "[image_learning] taste_agreement = {} is not above chance (0.5) and at most 1.0",
                self.taste_agreement
            ));
        }
        if self.taste_pairs == 0 {
            return Some(
                "[image_learning] taste_pairs = 0 would judge the model on nothing".into(),
            );
        }
        if self.sheet_pairs == 0 {
            return Some(
                "[image_learning] sheet_pairs = 0 would show an empty contact sheet".into(),
            );
        }
        if self.pin_budget_mb == 0 {
            return Some(
                "[image_learning] pin_budget_mb = 0 would keep no picture, so no verdict could \
                 be scored"
                    .into(),
            );
        }
        if self.sheet_uniform > self.sheet_pairs {
            return Some(format!(
                "[image_learning] sheet_uniform = {} is more than sheet_pairs = {}",
                self.sheet_uniform, self.sheet_pairs
            ));
        }
        None
    }

    /// The pin budget in bytes.
    pub fn pin_budget_bytes(&self) -> u64 {
        self.pin_budget_mb.saturating_mul(1024 * 1024)
    }
}

/// IL6's switch, the shape other owner-set modes take.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Promote {
    #[default]
    Ask,
    Auto,
}

// ── the record ──────────────────────────────────────────────────────────

/// Which surface showed the picture. The split is for modelling only;
/// technical faults pool across surfaces (§5).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Surface {
    /// A persona chat.
    Persona,
    /// The assistant's own chat.
    Chat,
    /// A surface this build does not know, from a newer one's line.
    #[serde(other)]
    Unknown,
}

/// What the owner did (§4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// 👍 on the picture.
    Up,
    /// 👎 on the picture, with a fault reason or none.
    Down,
    /// Redraw on the version showing: it lost to the next, unless the
    /// reason is [`Reason::Another`].
    Redraw,
    /// Continue built on this version.
    Continue,
    /// An edit built on this version.
    Edit,
    /// Downloaded.
    Download,
    /// Saved to the library.
    Save,
    /// Picked over the versions shown beside it ([`Event::losers`]).
    Pick,
    /// The owner took their 👍 or 👎 back. Not a verdict, and it pins
    /// nothing: the line exists so the tap before it stops standing
    /// ([`Read::taps`]).
    Clear,
    /// A kind this build does not know: kept on file, never counted.
    #[serde(other)]
    Unknown,
}

/// The reason chip, one tap from a closed set (§4.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    /// Not what I asked.
    NotAsked,
    /// Doesn't look like them.
    NotThem,
    /// Someone doubled or extra.
    ExtraPerson,
    /// Anatomy, hands, artifacts.
    Body,
    /// Wrong clothes.
    Clothes,
    /// Light, style, framing.
    Look,
    /// Nothing wrong, show me another: offered on Redraw only, and not a
    /// verdict.
    Another,
    #[serde(other)]
    Unknown,
}

impl Reason {
    /// The chips a 👎 offers: the faults, never `another`.
    pub const FAULTS: [Reason; 6] = [
        Reason::NotAsked,
        Reason::NotThem,
        Reason::ExtraPerson,
        Reason::Body,
        Reason::Clothes,
        Reason::Look,
    ];

    /// The chips a Redraw offers: the faults, then `another`.
    pub const ALL: [Reason; 7] = [
        Reason::NotAsked,
        Reason::NotThem,
        Reason::ExtraPerson,
        Reason::Body,
        Reason::Clothes,
        Reason::Look,
        Reason::Another,
    ];
}

/// Which share of picks a pair came from (§6.1). IL7's bar is read off the
/// uniform share alone, which is never fitted on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "from", rename_all = "snake_case")]
pub enum Share {
    /// Drawn uniformly for the holdout, with the draw's seed.
    Uniform { seed: u64 },
    /// Chosen by the harness as informative.
    Selected,
    /// The owner's own pick, on a ‹k/n› card or a Redraw.
    Owner,
    #[serde(other)]
    Unknown,
}

/// One line of the record.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Event {
    /// The picture verdicted: for a pick, the winner.
    pub sha: String,
    pub surface: Surface,
    /// The persona, for a persona chat: its chat ids are its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub persona: Option<String>,
    /// The chat: a session id.
    pub chat: String,
    /// The chat's kind, as its session recorded it. Unknown is `None`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::session::de_lenient_kind"
    )]
    pub session_kind: Option<SessionKind>,
    pub kind: Kind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<Reason>,
    /// For a pick: the versions shown beside the winner. One never shown is
    /// never a loser.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub losers: Vec<String>,
    /// For a pick: which share it came from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub share: Option<Share>,
    /// Pictures this line verdicts whose pin the budget refused. Their
    /// verdicts are unscorable: no bytes, no judge, no embedding.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub refused: Vec<String>,
    pub at: DateTime<Utc>,
}

impl Event {
    /// Whether this line is a verdict on its pictures. A Redraw for
    /// `another` is not: nothing was wrong with the version showing.
    pub fn carries_verdict(&self) -> bool {
        match self.kind {
            Kind::Unknown | Kind::Clear => false,
            Kind::Redraw => self.reason != Some(Reason::Another),
            Kind::Up
            | Kind::Down
            | Kind::Continue
            | Kind::Edit
            | Kind::Download
            | Kind::Save
            | Kind::Pick => true,
        }
    }

    /// Whether the line pinned its pictures when written: a verdict, in the
    /// owner's own use. A development run's verdicts are kept as lines and
    /// never as bytes, so a smoke test against the real store
    /// (`MECHA_SESSION_KIND=test`) cannot spend the owner's pin budget.
    pub fn pins(&self) -> bool {
        self.carries_verdict() && self.owner_use()
    }

    /// Every picture the line names: the verdicted one, then the losers.
    pub fn pictures(&self) -> impl Iterator<Item = &str> {
        std::iter::once(self.sha.as_str()).chain(self.losers.iter().map(String::as_str))
    }

    /// Whether this is the owner's use, as every reader counts by default:
    /// never a test, an experiment or a driven run (`runlog::Scan`'s rule).
    /// An unknown kind is admitted, as the run corpus admits one.
    pub fn owner_use(&self) -> bool {
        !matches!(
            self.session_kind,
            Some(SessionKind::Test | SessionKind::Experiment | SessionKind::Driven)
        )
    }

    /// Whether the line is one this build may write: the closed rules a
    /// surface could get wrong, said rather than recorded.
    pub fn problem(&self) -> Option<String> {
        if !is_sha(&self.sha) {
            return Some(format!("{:?} is not a picture's sha256", self.sha));
        }
        // What `Store::forget` takes, so every line written can be forgotten.
        if !crate::scene::is_chat_id(&self.chat) {
            return Some(format!("{:?} is not a chat id", self.chat));
        }
        if let Some(bad) = self.losers.iter().find(|l| !is_sha(l)) {
            return Some(format!("{bad:?} is not a picture's sha256"));
        }
        if self.losers.contains(&self.sha) {
            return Some("a pick cannot lose to itself".into());
        }
        if self.losers.iter().collect::<BTreeSet<_>>().len() != self.losers.len() {
            return Some("a version shown once is one loser, not two".into());
        }
        if self.kind == Kind::Unknown || self.surface == Surface::Unknown {
            return Some("this build does not write an unknown kind or surface".into());
        }
        if (self.surface == Surface::Persona) != self.persona.is_some() {
            return Some("a persona chat's line names its persona, and only one does".into());
        }
        match (self.kind, self.reason) {
            (_, Some(Reason::Unknown)) => return Some("unknown reason".into()),
            (Kind::Down, Some(Reason::Another)) => {
                return Some(
                    "`another` is offered on Redraw only: a 👎 is already a verdict".into(),
                )
            }
            (Kind::Down | Kind::Redraw, _) | (_, None) => {}
            (kind, Some(_)) => return Some(format!("{kind:?} takes no reason")),
        }
        match (self.kind, self.losers.is_empty(), self.share) {
            (Kind::Pick, false, Some(s)) if s != Share::Unknown => None,
            (Kind::Pick, _, _) => {
                Some("a pick names the versions shown beside it and its share".into())
            }
            (_, true, None) => None,
            _ => Some("only a pick has losers and a share".into()),
        }
    }
}

fn is_sha(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

/// A picture's bytes named the way this store names them.
pub fn sha_of(bytes: &[u8]) -> String {
    sha2::Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

// ── the witness ─────────────────────────────────────────────────────────

/// Proof that a chat is kept: built only from its recorded [`Session`],
/// which an incognito chat never has (`INCOGNITO-DESIGN.md` §4.3). Every
/// write takes one, so the compiler finds each site; a test that reads the
/// source pins which files build one, because nothing at run time says
/// which front end did.
#[derive(Debug, Clone)]
pub struct Kept {
    surface: Surface,
    persona: Option<String>,
    chat: String,
    session_kind: Option<SessionKind>,
}

impl Kept {
    /// The assistant's chat, by its recorded session.
    pub fn assistant(session: &Session) -> Kept {
        Kept {
            surface: Surface::Chat,
            persona: None,
            chat: session.meta.id.clone(),
            session_kind: session.meta.kind,
        }
    }

    /// A persona's chat, by its recorded session.
    pub fn persona(persona: &str, session: &Session) -> Result<Kept> {
        crate::persona::validate_persona_name(persona)?;
        Ok(Kept {
            surface: Surface::Persona,
            persona: Some(persona.to_string()),
            chat: session.meta.id.clone(),
            session_kind: session.meta.kind,
        })
    }
}

/// A picture out of a chat's workspace, by its bytes. Built only by
/// [`Picture::open`], which reads through [`WorkspaceFiles::read`]: the path
/// is resolved inside the workspace and opened component by component from a
/// held descriptor, so one that points out, or a link swapped in under it,
/// is refused before a byte is read. The fields are private and there is no
/// other constructor, so what a page names cannot reach the store as a path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picture {
    ext: &'static str,
    bytes: Vec<u8>,
    /// Of `bytes`, taken once where they were read.
    sha: String,
}

impl Picture {
    /// The picture at `path` in the workspace `files` holds, capped at
    /// [`MAX_PICTURE_BYTES`]. Refuses a file that is not a picture by its
    /// name: the pins are pictures, and a page's mistake must not spend the
    /// owner's budget on a file that is something else.
    pub fn open(files: &WorkspaceFiles, path: &str) -> Result<Picture> {
        let (file, ext, _) = Self::admit(files, path)?;
        let bytes = Self::read(file, path)?;
        let sha = sha_of(&bytes);
        Ok(Picture { ext, bytes, sha })
    }

    /// The sha of the picture at `path`, without keeping its bytes: what a
    /// page showing a chat's pictures is answered from
    /// ([`Store::taps_shown`]). A file already read by this process is not
    /// read again while it is the same file (its device, inode, size and
    /// modification time): a render is written once, and a long chat's
    /// pictures are otherwise hashed whole each time its page asks. Only
    /// this reading is remembered. A verdict is always recorded from the
    /// bytes ([`Picture::open`]), so a stale entry could mark the wrong
    /// card and never write a wrong line.
    pub fn sha_at(files: &WorkspaceFiles, path: &str) -> Result<String> {
        use std::os::unix::fs::MetadataExt;
        let (file, _, meta) = Self::admit(files, path)?;
        let key = (
            meta.dev(),
            meta.ino(),
            meta.size(),
            meta.mtime(),
            meta.mtime_nsec(),
        );
        if let Some(sha) = SHAS.lock().unwrap_or_else(|e| e.into_inner()).get(&key) {
            return Ok(sha.clone());
        }
        let sha = sha_of(&Self::read(file, path)?);
        let mut shas = SHAS.lock().unwrap_or_else(|e| e.into_inner());
        // Bounded by starting over: the entries are cheap to make again.
        if shas.len() >= SHAS_KEPT {
            shas.clear();
        }
        shas.insert(key, sha.clone());
        Ok(sha)
    }

    /// The file at `path`, opened inside the workspace and found to be a
    /// picture of a size this store takes.
    fn admit(
        files: &WorkspaceFiles,
        path: &str,
    ) -> Result<(std::fs::File, &'static str, std::fs::Metadata)> {
        let (file, target) = files
            .read(path)
            .with_context(|| format!("opening {path:?} in the chat's workspace"))?;
        let ext = match target
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase)
            .as_deref()
        {
            Some("png") => "png",
            Some("jpg") => "jpg",
            Some("jpeg") => "jpeg",
            Some("webp") => "webp",
            _ => bail!("{path:?} is not a picture (png, jpg or webp)"),
        };
        let meta = file
            .metadata()
            .with_context(|| format!("reading {path:?}"))?;
        if meta.len() > MAX_PICTURE_BYTES {
            bail!(
                "{path:?} is {} bytes, past the {MAX_PICTURE_BYTES} a picture may be",
                meta.len()
            );
        }
        Ok((file, ext, meta))
    }

    fn read(file: std::fs::File, path: &str) -> Result<Vec<u8>> {
        use std::io::Read as _;
        // Bounded by the cap, not by the size read before: the file can
        // grow between the two.
        let mut bytes = Vec::new();
        file.take(MAX_PICTURE_BYTES + 1)
            .read_to_end(&mut bytes)
            .with_context(|| format!("reading {path:?}"))?;
        if bytes.len() as u64 > MAX_PICTURE_BYTES {
            bail!("{path:?} is past the {MAX_PICTURE_BYTES} bytes a picture may be");
        }
        if bytes.is_empty() {
            bail!("{path:?} is empty, so it is no picture");
        }
        Ok(bytes)
    }

    /// The name this store keeps it under.
    pub fn sha(&self) -> String {
        self.sha.clone()
    }
}

/// What [`Picture::sha_at`] has read: a file's identity to its sha.
type FileIdentity = (u64, u64, u64, i64, i64);
static SHAS: std::sync::Mutex<BTreeMap<FileIdentity, String>> =
    std::sync::Mutex::new(BTreeMap::new());
const SHAS_KEPT: usize = 8192;

impl Kept {
    /// The chat this is the witness of, as [`Read::taps`] and
    /// [`Store::forget`] name one.
    pub fn chat(&self) -> Chat<'_> {
        match &self.persona {
            Some(persona) => Chat::Persona {
                persona,
                chat: &self.chat,
            },
            None => Chat::Assistant(&self.chat),
        }
    }
}

/// What the owner did, on which pictures, as a surface hands it over.
#[derive(Debug, Clone)]
pub struct Act<'a> {
    pub kind: Kind,
    pub reason: Option<Reason>,
    /// The picture verdicted; for a pick, the winner.
    pub picture: &'a Picture,
    /// For a pick: the versions shown beside it.
    pub losers: &'a [Picture],
    pub share: Option<Share>,
}

/// An act the closed rules refuse ([`Event::problem`]): the surface asked
/// for something this store does not write, as against a store that could
/// not be written. A surface tells the two apart by downcasting to this.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotRecorded(pub String);

impl std::fmt::Display for NotRecorded {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "not recorded: {}", self.0)
    }
}

impl std::error::Error for NotRecorded {}

// ── the store ───────────────────────────────────────────────────────────

/// What a read of the record found.
#[derive(Debug, Clone, Default)]
pub struct Read {
    pub events: Vec<Event>,
    /// Lines that did not parse: kept on file, counted, never guessed at.
    pub unreadable: usize,
}

impl Read {
    /// The owner's own lines: [`Event::owner_use`].
    pub fn owner_use(&self) -> impl Iterator<Item = &Event> {
        self.events.iter().filter(|e| e.owner_use())
    }

    /// The tap standing on each picture of one chat, by sha: the last of its
    /// 👍, 👎 and take-backs in file order, which is the order they were
    /// made (every write holds the store's lock). A picture whose last tap
    /// was taken back has none. A 👎 and the reason given after it are two
    /// lines, and the later one, which carries the reason, is what stands.
    ///
    /// Every line of the chat is read, a development run's too: this is
    /// what the chat's own card shows, not what anything learns from.
    pub fn taps(&self, chat: Chat) -> BTreeMap<String, Thumb> {
        let mut out = BTreeMap::new();
        for e in self.events.iter().filter(|e| is_about(e, chat)) {
            match e.kind {
                Kind::Up => out.insert(e.sha.clone(), Thumb::Up),
                Kind::Down => out.insert(e.sha.clone(), Thumb::Down(e.reason)),
                Kind::Clear => out.remove(&e.sha),
                Kind::Redraw
                | Kind::Continue
                | Kind::Edit
                | Kind::Download
                | Kind::Save
                | Kind::Pick
                | Kind::Unknown => None,
            };
        }
        out
    }
}

/// The owner's standing tap on a picture ([`Read::taps`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Thumb {
    Up,
    /// With the fault the owner named, if they named one.
    Down(Option<Reason>),
}

/// How the store stands, for `mecha doctor` (§5): what cannot be scored.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Standing {
    pub lines: usize,
    pub unreadable: usize,
    /// Verdicted pictures whose pin the budget refused when written.
    pub refused: usize,
    /// Verdicted pictures that were pinned and whose bytes are gone now.
    pub missing: usize,
    /// What the pins hold.
    pub bytes: u64,
}

/// What a forget removed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Forgot {
    pub lines: usize,
    pub pins: usize,
}

/// Which chat a forget is for.
#[derive(Debug, Clone, Copy)]
pub enum Chat<'a> {
    Assistant(&'a str),
    Persona { persona: &'a str, chat: &'a str },
}

/// The store under one mecha home.
#[derive(Debug, Clone)]
pub struct Store {
    dir: PathBuf,
}

impl Store {
    pub fn in_home(home: &Path) -> Store {
        Store { dir: dir_in(home) }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn events_path(&self) -> PathBuf {
        self.dir.join(EVENTS)
    }

    fn blobs(&self) -> PathBuf {
        self.dir.join(BLOBS)
    }

    /// Record one act: pin its pictures within the owner's budget
    /// ([`Settings::pin_budget_mb`]), then append its line. Returns the line
    /// written. The pictures were read whole to build them ([`Picture`]), so
    /// an act on a picture that cannot be read records nothing. Takes the
    /// settings, never a number, so the owner's budget is the only one a
    /// surface can pass.
    pub fn record(
        &self,
        kept: &Kept,
        act: &Act,
        settings: &Settings,
        now: DateTime<Utc>,
    ) -> Result<Event> {
        self.record_within(kept, act, settings.pin_budget_bytes(), now)
    }

    fn record_within(
        &self,
        kept: &Kept,
        act: &Act,
        budget: u64,
        now: DateTime<Utc>,
    ) -> Result<Event> {
        let winner = act.picture;
        let losers = act.losers;
        let mut event = Event {
            sha: winner.sha(),
            surface: kept.surface,
            persona: kept.persona.clone(),
            chat: kept.chat.clone(),
            session_kind: kept.session_kind,
            kind: act.kind,
            reason: act.reason,
            losers: losers.iter().map(Picture::sha).collect(),
            share: act.share,
            refused: Vec::new(),
            at: now,
        };
        if let Some(why) = event.problem() {
            return Err(NotRecorded(why).into());
        }
        self.locked(|| {
            // A development run's verdict is recorded and pins nothing: its
            // bytes would spend the owner's budget, which nothing evicts, and
            // every reader hides its line by default anyway.
            if event.pins() {
                let blobs = self.blobs();
                create_private_dir(&self.dir)?;
                create_private_dir(&blobs)?;
                let mut used = tree_bytes(&blobs)?;
                for Picture { ext, bytes, sha } in std::iter::once(winner).chain(losers.iter()) {
                    if pinned(&blobs, sha)?.is_some() {
                        continue;
                    }
                    let size = bytes.len() as u64;
                    if used.saturating_add(size) > budget {
                        if !event.refused.contains(sha) {
                            event.refused.push(sha.clone());
                        }
                        continue;
                    }
                    write_replacing(&blobs.join(format!("{sha}.{ext}")), bytes)?;
                    used += size;
                }
            }
            self.append(&event)?;
            // A take-back gives the picture's bytes back with the verdict:
            // a thumb pressed by mistake must not spend, for good, a budget
            // nothing evicts from. Only when no line left needs them, so a
            // download, another chat's tap or a pick keeps the pin.
            // The line is on file by now, so a release that fails is said
            // in the log and never as "not recorded": the pin stays, spends
            // some budget, and goes when the chat is forgotten.
            if event.kind == Kind::Clear {
                if let Err(e) = self.release(&event.sha) {
                    tracing::warn!(
                        "a taken-back picture's pin or its judges' reading was not released: {e:#}"
                    );
                }
            }
            Ok(())
        })?;
        Ok(event)
    }

    /// Remove `sha`'s pin if no line on file still needs it. Called under
    /// the writer lock.
    fn release(&self, sha: &str) -> Result<()> {
        let path = self.events_path();
        let text = std::fs::read_to_string(&path)
            .with_context(|| format!("reading {}", path.display()))?;
        let named = still_pinned(text.lines());
        if named.contains(sha) {
            return Ok(());
        }
        if let Some(pin) = pinned(&self.blobs(), sha)? {
            std::fs::remove_file(&pin).with_context(|| format!("removing {}", pin.display()))?;
        }
        // What the judges said of it goes with it.
        self.forget_judged(&named)?;
        Ok(())
    }

    fn append(&self, event: &Event) -> Result<()> {
        use std::io::Write;
        create_private_dir(&self.dir)?;
        let mut options = std::fs::OpenOptions::new();
        options.create(true).append(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut line = serde_json::to_string(event)?;
        line.push('\n');
        let path = self.events_path();
        options
            .open(&path)
            .and_then(|mut f| f.write_all(line.as_bytes()))
            .with_context(|| format!("writing {}", path.display()))
    }

    /// Everything on file. No file is an empty store; one that cannot be
    /// read is an error, never an empty one.
    pub fn load(&self) -> Result<Read> {
        let text = match std::fs::read_to_string(self.events_path()) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Read::default()),
            Err(e) => {
                return Err(e).with_context(|| format!("reading {}", self.events_path().display()))
            }
        };
        let mut read = Read::default();
        for line in text.lines().filter(|l| !l.trim().is_empty()) {
            match serde_json::from_str::<Event>(line) {
                Ok(e) => read.events.push(e),
                Err(_) => read.unreadable += 1,
            }
        }
        Ok(read)
    }

    /// The tap standing on each of `paths`, the pictures a chat's page is
    /// showing, by path. A chat with no tap standing reads no picture at
    /// all; one with any reads each picture named to learn its sha, since a
    /// line holds no path. A path that is no picture of this workspace has
    /// no tap, never an error: the page asks about what it shows, and a
    /// picture gone since is simply not marked.
    pub fn taps_shown(
        &self,
        kept: &Kept,
        files: &WorkspaceFiles,
        paths: &[String],
    ) -> Result<BTreeMap<String, Thumb>> {
        let taps = self.load()?.taps(kept.chat());
        let mut out = BTreeMap::new();
        if taps.is_empty() {
            return Ok(out);
        }
        for path in paths {
            let Ok(sha) = Picture::sha_at(files, path) else {
                continue;
            };
            if let Some(thumb) = taps.get(&sha) {
                out.insert(path.clone(), *thumb);
            }
        }
        Ok(out)
    }

    /// How the store stands: what is on file, and what of it cannot be
    /// scored. A picture refused at write time and one gone since are both
    /// unscorable, counted apart; neither is ever a neutral.
    pub fn standing(&self) -> Result<Standing> {
        let read = self.load()?;
        let blobs = self.blobs();
        // A tap taken back needs nothing: its picture was released with
        // it, which is the owner's act and never a pin gone missing.
        let Needs {
            pinned: verdicted,
            refused,
        } = needs(read.events.iter());
        let held = pinned_shas(&blobs)?;
        let missing = verdicted.iter().filter(|sha| !held.contains(*sha)).count();
        Ok(Standing {
            lines: read.events.len() + read.unreadable,
            unreadable: read.unreadable,
            refused: refused.difference(&verdicted).count(),
            missing,
            bytes: tree_bytes(&blobs)?,
        })
    }

    /// Forget one chat: every line about it, then every pin no line left
    /// names. A line that cannot be read and names the chat's id goes too:
    /// unknown is never somebody else's. Under the writer lock, and the
    /// lines are filtered as text, so a newer binary's fields survive on
    /// every line kept.
    pub fn forget(&self, chat: Chat) -> Result<Forgot> {
        let id = match chat {
            Chat::Assistant(id) => id,
            Chat::Persona { chat, .. } => chat,
        };
        if !crate::scene::is_chat_id(id) {
            bail!("invalid chat id {id:?}");
        }
        if !self.dir.is_dir() {
            return Ok(Forgot::default());
        }
        self.locked(|| {
            let path = self.events_path();
            let text = match std::fs::read_to_string(&path) {
                Ok(t) => t,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
                Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
            };
            let mut kept = String::with_capacity(text.len());
            let mut lines = 0;
            for line in text.lines().filter(|l| !l.trim().is_empty()) {
                let about = match serde_json::from_str::<Event>(line) {
                    Ok(e) => is_about(&e, chat),
                    Err(_) => line.contains(id),
                };
                if about {
                    lines += 1;
                    continue;
                }
                kept.push_str(line);
                kept.push('\n');
            }
            let named = still_pinned(kept.lines());
            if lines > 0 {
                write_replacing(&path, kept.as_bytes())?;
            }
            let mut pins = 0;
            let blobs = self.blobs();
            match std::fs::read_dir(&blobs) {
                Ok(entries) => {
                    for e in entries {
                        let e = e.with_context(|| format!("listing {}", blobs.display()))?;
                        let name = e.file_name();
                        let Some(sha) = name.to_str().and_then(|n| n.split('.').next()) else {
                            continue;
                        };
                        if is_sha(sha) && !named.contains(sha) {
                            std::fs::remove_file(e.path())
                                .with_context(|| format!("removing {}", e.path().display()))?;
                            pins += 1;
                        }
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e).with_context(|| format!("listing {}", blobs.display())),
            }
            // What the judges said of a picture goes with the picture.
            self.forget_judged(&named)?;
            Ok(Forgot { lines, pins })
        })
    }

    /// Run `f` under the store's writer lock, which every write and every
    /// forget takes, so a forget never rewrites the file under an append.
    fn locked<T>(&self, f: impl FnOnce() -> Result<T>) -> Result<T> {
        use std::os::unix::io::AsRawFd;
        create_private_dir(&self.dir)?;
        let lock = self.dir.join(".lock");
        let file = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&lock)
            .with_context(|| format!("opening {}", lock.display()))?;
        // SAFETY: flock on an fd we own, held open until `file` drops below.
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) } != 0 {
            return Err(std::io::Error::last_os_error())
                .context("locking the image-learning store");
        }
        let out = f();
        drop(file);
        out
    }
}

fn is_about(e: &Event, chat: Chat) -> bool {
    match chat {
        Chat::Assistant(id) => {
            e.chat == id && matches!(e.surface, Surface::Chat | Surface::Unknown)
        }
        Chat::Persona { persona, chat } => {
            e.chat == chat
                && match e.surface {
                    Surface::Persona => e.persona.as_deref() == Some(persona),
                    // Unknown is never somebody else's.
                    Surface::Unknown => true,
                    Surface::Chat => false,
                }
        }
    }
}

impl Kind {
    /// A thumb, or the take-back of one: the kinds of which only the last
    /// on a picture in a chat stands. Spelled out, so a kind added later is
    /// asked the question.
    fn is_tap(self) -> bool {
        match self {
            Kind::Up | Kind::Down | Kind::Clear => true,
            Kind::Redraw
            | Kind::Continue
            | Kind::Edit
            | Kind::Download
            | Kind::Save
            | Kind::Pick
            | Kind::Unknown => false,
        }
    }
}

/// What a set of lines needs of the pins: the one reading of it, which
/// [`Store::standing`], [`Store::forget`] and a take-back all go by, so the
/// doctor cannot call a pin lost that a take-back released.
///
/// A line needs its verdicted pictures; one its budget refused was never
/// its bytes, and is counted apart. That holds across chats: when another
/// chat's line kept the picture later, the bytes are that line's, and they
/// go when it is forgotten or taken back, the refused verdict staying as
/// unscorable as it was written
/// (`a_refused_mention_keeps_no_pin_through_a_forget`). A known kind that pinned nothing (a
/// Redraw for `another`, a development run's line) needs nothing. A tap
/// needs its picture only while it stands: the last of 👍, 👎 and a
/// take-back on a picture in a chat is the one that counts, as in
/// [`Read::taps`]. A kind this build does not know needs nothing here;
/// [`still_pinned`] keeps its pictures by the line's text.
#[derive(Debug, Default)]
struct Needs {
    /// Pictures whose bytes a line still needs kept.
    pinned: BTreeSet<String>,
    /// Pictures a standing line was refused the bytes of.
    refused: BTreeSet<String>,
}

fn needs<'a>(events: impl Iterator<Item = &'a Event>) -> Needs {
    let mut out = Needs::default();
    // Per chat and picture, the last tap: `None` taken back, else whether
    // its bytes were kept. Keyed by the line's own surface, so an `Unknown`
    // line's take-back releases no known chat's tap.
    let mut taps: BTreeMap<(Surface, Option<String>, String, String), Option<bool>> =
        BTreeMap::new();
    for e in events {
        let tap = e.kind.is_tap();
        if tap {
            let stands = (e.kind != Kind::Clear && e.pins()).then(|| !e.refused.contains(&e.sha));
            taps.insert(
                (e.surface, e.persona.clone(), e.chat.clone(), e.sha.clone()),
                stands,
            );
        }
        if !e.pins() {
            continue;
        }
        // A tap's own picture is the fold's; anything else a line names is
        // needed while the line is on file.
        for sha in e.pictures().skip(usize::from(tap)) {
            if e.refused.iter().any(|r| r == sha) {
                out.refused.insert(sha.to_string());
            } else {
                out.pinned.insert(sha.to_string());
            }
        }
    }
    for ((.., sha), stands) in taps {
        match stands {
            Some(true) => out.pinned.insert(sha),
            Some(false) => out.refused.insert(sha),
            None => false,
        };
    }
    out
}

/// The pictures these lines of the file still need pinned, which is every
/// pin the store may hold: [`needs`], and every sha named by a line this
/// build cannot read or whose kind it does not know, since a newer build's
/// line may have pinned them.
fn still_pinned<'a>(lines: impl Iterator<Item = &'a str>) -> BTreeSet<String> {
    let mut named = BTreeSet::new();
    let mut events = Vec::new();
    for line in lines.filter(|l| !l.trim().is_empty()) {
        match serde_json::from_str::<Event>(line) {
            Ok(e) if e.kind != Kind::Unknown => events.push(e),
            _ => named.extend(shas_in(line)),
        }
    }
    named.extend(needs(events.iter()).pinned);
    named
}

/// Every sha a line names, read from its text: a line this build cannot
/// parse still keeps its pictures pinned.
fn shas_in(line: &str) -> impl Iterator<Item = String> + '_ {
    line.split(|c: char| !c.is_ascii_hexdigit())
        .filter(|w| is_sha(w))
        .map(str::to_string)
}

/// Every sha the pins hold, in one listing.
fn pinned_shas(blobs: &Path) -> Result<BTreeSet<String>> {
    let entries = match std::fs::read_dir(blobs) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(BTreeSet::new()),
        Err(e) => return Err(e).with_context(|| format!("listing {}", blobs.display())),
    };
    let mut out = BTreeSet::new();
    for e in entries {
        let e = e.with_context(|| format!("listing {}", blobs.display()))?;
        if let Some(sha) = e.file_name().to_str().and_then(|n| n.split('.').next()) {
            if is_sha(sha) {
                out.insert(sha.to_string());
            }
        }
    }
    Ok(out)
}

/// The pin for `sha`, if any, whatever its extension.
fn pinned(blobs: &Path, sha: &str) -> Result<Option<PathBuf>> {
    let entries = match std::fs::read_dir(blobs) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e).with_context(|| format!("listing {}", blobs.display())),
    };
    for e in entries.flatten() {
        let name = e.file_name();
        if name.to_str().and_then(|n| n.split('.').next()) == Some(sha) {
            return Ok(Some(e.path()));
        }
    }
    Ok(None)
}

fn tree_bytes(dir: &Path) -> Result<u64> {
    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(e) => return Err(e).with_context(|| format!("listing {}", dir.display())),
    };
    let mut total = 0;
    for e in entries {
        let e = e.with_context(|| format!("listing {}", dir.display()))?;
        // Pins only: a crash's leftover temp (a dotted name) is no pin, and
        // counted it would shrink a budget nothing evicts, for good.
        let name = e.file_name();
        if !name
            .to_str()
            .and_then(|n| n.split('.').next())
            .is_some_and(is_sha)
        {
            continue;
        }
        // Unknown is never zero: the budget is what this feeds.
        total += e
            .metadata()
            .with_context(|| format!("reading {}", e.path().display()))?
            .len();
    }
    Ok(total)
}

fn create_private_dir(dir: &Path) -> Result<()> {
    std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
            .with_context(|| format!("closing {}", dir.display()))?;
    }
    Ok(())
}

/// Temp sibling and rename, owner-only, so a reader never sees half a file.
/// The temp name starts with a dot, so a crash's leftover is never taken
/// for a pin: a pin's name starts with its sha.
fn write_replacing(path: &Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .context("a file name")?;
    let tmp = path.with_file_name(format!(".{name}.tmp{}", std::process::id()));
    let mut options = std::fs::OpenOptions::new();
    options.create(true).write(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options
        .open(&tmp)
        .and_then(|mut f| f.write_all(bytes).and_then(|()| f.sync_all()))
        .with_context(|| format!("writing {}", tmp.display()))?;
    std::fs::rename(&tmp, path).with_context(|| format!("replacing {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::SessionMeta;

    fn home() -> PathBuf {
        let d = std::env::temp_dir().join(format!(
            "mecha-imagelearn-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn session(id: &str, kind: Option<SessionKind>) -> Session {
        Session {
            meta: SessionMeta {
                id: id.into(),
                created_at: Utc::now(),
                provider: "p".into(),
                model: "m".into(),
                workspace: PathBuf::from("/nowhere"),
                title: None,
                kind,
            },
            path: PathBuf::from("/nowhere/s.jsonl"),
        }
    }

    /// A picture written into `dir` and opened the way a surface opens one:
    /// through the directory as the chat's workspace.
    fn picture(dir: &Path, name: &str, bytes: &[u8]) -> Picture {
        std::fs::write(dir.join(name), bytes).unwrap();
        Picture::open(&WorkspaceFiles::open(dir).unwrap(), name).unwrap()
    }

    fn act<'a>(kind: Kind, reason: Option<Reason>, picture: &'a Picture) -> Act<'a> {
        Act {
            kind,
            reason,
            picture,
            losers: &[],
            share: None,
        }
    }

    const BIG: u64 = u64::MAX;

    #[test]
    fn a_verdict_pins_the_picture_and_reads_back() {
        let h = home();
        let store = Store::in_home(&h);
        let kept = Kept::assistant(&session("c1", Some(SessionKind::Web)));
        let p = picture(&h, "a.png", b"one picture");
        let e = store
            .record_within(
                &kept,
                &act(Kind::Down, Some(Reason::NotThem), &p),
                BIG,
                Utc::now(),
            )
            .unwrap();
        assert_eq!(e.sha, sha_of(b"one picture"));
        let pin = store.blobs().join(format!("{}.png", e.sha));
        assert_eq!(std::fs::read(pin).unwrap(), b"one picture");
        let read = store.load().unwrap();
        assert_eq!(read.events, vec![e]);
        assert_eq!(store.standing().unwrap().missing, 0);
        std::fs::remove_dir_all(&h).ok();
    }

    #[test]
    fn a_redraw_for_another_is_not_a_verdict_and_pins_nothing() {
        let h = home();
        let store = Store::in_home(&h);
        let kept = Kept::assistant(&session("c1", Some(SessionKind::Web)));
        let p = picture(&h, "a.png", b"fine");
        let e = store
            .record_within(
                &kept,
                &act(Kind::Redraw, Some(Reason::Another), &p),
                BIG,
                Utc::now(),
            )
            .unwrap();
        assert!(!e.carries_verdict());
        assert!(pinned(&store.blobs(), &e.sha).unwrap().is_none());
        // A Redraw with its reason skipped is still the version losing.
        let e = store
            .record_within(&kept, &act(Kind::Redraw, None, &p), BIG, Utc::now())
            .unwrap();
        assert!(e.carries_verdict());
        assert!(pinned(&store.blobs(), &e.sha).unwrap().is_some());
        std::fs::remove_dir_all(&h).ok();
    }

    #[test]
    fn the_closed_rules_refuse_what_a_surface_could_get_wrong() {
        let h = home();
        let store = Store::in_home(&h);
        let kept = Kept::assistant(&session("c1", None));
        let p = picture(&h, "a.png", b"x");
        let q = picture(&h, "b.png", b"y");
        for (kind, reason) in [
            (Kind::Down, Some(Reason::Another)),
            (Kind::Up, Some(Reason::Look)),
            (Kind::Pick, None),
            (Kind::Unknown, None),
        ] {
            assert!(
                store
                    .record_within(&kept, &act(kind, reason, &p), BIG, Utc::now())
                    .is_err(),
                "{kind:?} {reason:?}"
            );
        }
        let losers = [p.clone()];
        let same = Act {
            kind: Kind::Pick,
            reason: None,
            picture: &p,
            losers: &losers,
            share: Some(Share::Owner),
        };
        assert!(
            store.record_within(&kept, &same, BIG, Utc::now()).is_err(),
            "a pick lost to itself"
        );
        let losers = [q.clone()];
        let unshared = Act {
            share: None,
            ..same.clone()
        };
        let unshared = Act {
            losers: &losers,
            ..unshared
        };
        assert!(
            store
                .record_within(&kept, &unshared, BIG, Utc::now())
                .is_err(),
            "no share"
        );
        assert!(
            store.load().unwrap().events.is_empty(),
            "nothing refused was written"
        );
        let pick = Act {
            kind: Kind::Pick,
            reason: None,
            picture: &p,
            losers: &losers,
            share: Some(Share::Uniform { seed: 7 }),
        };
        let e = store.record_within(&kept, &pick, BIG, Utc::now()).unwrap();
        assert_eq!(e.losers, vec![sha_of(b"y")]);
        assert!(
            pinned(&store.blobs(), &sha_of(b"y")).unwrap().is_some(),
            "a loser is pinned too"
        );
        std::fs::remove_dir_all(&h).ok();
    }

    #[test]
    fn at_the_budget_a_pin_is_refused_on_its_own_line_and_nothing_is_evicted() {
        let h = home();
        let store = Store::in_home(&h);
        let kept = Kept::assistant(&session("c1", None));
        let a = picture(&h, "a.png", &[1u8; 10]);
        let b = picture(&h, "b.png", &[2u8; 10]);
        store
            .record_within(&kept, &act(Kind::Up, None, &a), 15, Utc::now())
            .unwrap();
        let e = store
            .record_within(&kept, &act(Kind::Up, None, &b), 15, Utc::now())
            .unwrap();
        assert_eq!(e.refused, vec![sha_of(&[2u8; 10])]);
        assert!(
            pinned(&store.blobs(), &sha_of(&[1u8; 10]))
                .unwrap()
                .is_some(),
            "kept"
        );
        // The same picture again costs nothing new.
        let again = store
            .record_within(&kept, &act(Kind::Download, None, &a), 15, Utc::now())
            .unwrap();
        assert!(again.refused.is_empty());
        let s = store.standing().unwrap();
        assert_eq!((s.refused, s.missing, s.bytes), (1, 0, 10));
        std::fs::remove_dir_all(&h).ok();
    }

    /// A sha refused on one chat's line is not that line's picture: when
    /// another chat pinned it later and is forgotten, the bytes go.
    #[test]
    fn a_refused_mention_keeps_no_pin_through_a_forget() {
        let h = home();
        let store = Store::in_home(&h);
        let b = Kept::assistant(&session("cb", None));
        let a = Kept::assistant(&session("ca", None));
        let p = picture(&h, "a.png", &[3u8; 10]);
        let refused = store
            .record_within(&b, &act(Kind::Up, None, &p), 0, Utc::now())
            .unwrap();
        assert_eq!(refused.refused.len(), 1);
        store
            .record_within(&a, &act(Kind::Up, None, &p), BIG, Utc::now())
            .unwrap();
        assert_eq!(
            store.forget(Chat::Assistant("ca")).unwrap(),
            Forgot { lines: 1, pins: 1 }
        );
        std::fs::remove_dir_all(&h).ok();
    }

    /// A line that is no verdict pinned nothing, so it keeps nothing
    /// through another chat's forget; a kind this build does not know keeps
    /// what it names, since a newer build's line may have pinned it.
    #[test]
    fn only_a_verdict_or_an_unknown_kind_keeps_a_pin() {
        let h = home();
        let store = Store::in_home(&h);
        let a = Kept::assistant(&session("ca", None));
        let b = Kept::assistant(&session("cb", None));
        let p = picture(&h, "p.png", b"liked by a");
        let q = picture(&h, "q.png", b"liked by a too");
        store
            .record_within(&a, &act(Kind::Up, None, &p), BIG, Utc::now())
            .unwrap();
        store
            .record_within(&a, &act(Kind::Up, None, &q), BIG, Utc::now())
            .unwrap();
        store
            .record_within(
                &b,
                &act(Kind::Redraw, Some(Reason::Another), &p),
                BIG,
                Utc::now(),
            )
            .unwrap();
        let mut text = std::fs::read_to_string(store.events_path()).unwrap();
        text.push_str(&format!(
            "{{\"sha\":\"{}\",\"surface\":\"chat\",\"chat\":\"cc\",\"kind\":\"wink\",\
             \"at\":\"2026-12-10T00:00:00Z\"}}\n",
            sha_of(b"liked by a too")
        ));
        std::fs::write(store.events_path(), text).unwrap();
        assert_eq!(
            store.forget(Chat::Assistant("ca")).unwrap(),
            Forgot { lines: 2, pins: 1 }
        );
        assert!(pinned(&store.blobs(), &sha_of(b"liked by a"))
            .unwrap()
            .is_none());
        assert!(pinned(&store.blobs(), &sha_of(b"liked by a too"))
            .unwrap()
            .is_some());
        std::fs::remove_dir_all(&h).ok();
    }

    /// A smoke test against the real store records its line and pins
    /// nothing, so the owner's next verdict still fits the budget, and the
    /// doctor never counts a test's picture as the owner's trouble.
    #[test]
    fn a_development_run_spends_none_of_the_owners_budget() {
        let h = home();
        let store = Store::in_home(&h);
        let test = Kept::assistant(&session("ct", Some(SessionKind::Test)));
        let owner = Kept::assistant(&session("co", Some(SessionKind::Web)));
        let t = picture(&h, "t.png", &[4u8; 10]);
        let o = picture(&h, "o.png", &[5u8; 10]);
        let e = store
            .record_within(&test, &act(Kind::Down, None, &t), 15, Utc::now())
            .unwrap();
        assert!(e.refused.is_empty() && pinned(&store.blobs(), &e.sha).unwrap().is_none());
        let e = store
            .record_within(&owner, &act(Kind::Up, None, &o), 15, Utc::now())
            .unwrap();
        assert!(e.refused.is_empty(), "the test spent nothing");
        let s = store.standing().unwrap();
        assert_eq!((s.lines, s.refused, s.missing), (2, 0, 0));
        std::fs::remove_dir_all(&h).ok();
    }

    #[test]
    fn a_pin_gone_since_is_counted_missing() {
        let h = home();
        let store = Store::in_home(&h);
        let kept = Kept::assistant(&session("c1", None));
        let a = picture(&h, "a.png", b"liked");
        let e = store
            .record_within(&kept, &act(Kind::Up, None, &a), BIG, Utc::now())
            .unwrap();
        std::fs::remove_file(pinned(&store.blobs(), &e.sha).unwrap().unwrap()).unwrap();
        assert_eq!(store.standing().unwrap().missing, 1);
        std::fs::remove_dir_all(&h).ok();
    }

    #[test]
    fn forgetting_a_chat_takes_its_lines_and_only_the_pins_nobody_else_names() {
        let h = home();
        let store = Store::in_home(&h);
        let one = Kept::assistant(&session("c1", None));
        let two = Kept::assistant(&session("c2", None));
        // The same chat id under a persona is another chat.
        let mara = Kept::persona("mara", &session("c1", None)).unwrap();
        let shared = picture(&h, "s.png", b"shared");
        let own = picture(&h, "o.png", b"own");
        let hers = picture(&h, "h.png", b"hers");
        store
            .record_within(&one, &act(Kind::Up, None, &shared), BIG, Utc::now())
            .unwrap();
        store
            .record_within(&one, &act(Kind::Down, None, &own), BIG, Utc::now())
            .unwrap();
        store
            .record_within(&two, &act(Kind::Save, None, &shared), BIG, Utc::now())
            .unwrap();
        store
            .record_within(&mara, &act(Kind::Up, None, &hers), BIG, Utc::now())
            .unwrap();
        // A line this build cannot parse, about c1, and one about nobody here.
        let mut text = std::fs::read_to_string(store.events_path()).unwrap();
        text.push_str("{\"chat\":\"c1\",\"garbled\n");
        text.push_str("{\"chat\":\"c9\",\"garbled\n");
        std::fs::write(store.events_path(), text).unwrap();

        // What the judges said of each picture, kept beside the verdicts.
        let said = |bytes: &[u8]| calibrate::Reading {
            sha: sha_of(bytes),
            battery: calibrate::BATTERY.into(),
            judges: "judges".into(),
            model: None,
            at: Utc::now(),
            people: Some(1),
            asked: Some(1),
            faces: None,
            counted: None,
            cast: Vec::new(),
            clauses: Vec::new(),
            own: Vec::new(),
            bleeds: Vec::new(),
            unanswered: 0,
            errors: 0,
        };
        for bytes in [&b"shared"[..], b"own", b"hers"] {
            store.add_judged(&said(bytes)).unwrap();
        }

        let f = store.forget(Chat::Assistant("c1")).unwrap();
        assert_eq!(f, Forgot { lines: 3, pins: 1 });
        // The forgotten chat's own picture is no longer read by any judge's
        // line; the one another chat still names is.
        let judged = store.judged().unwrap().readings;
        assert!(!judged.contains_key(&sha_of(b"own")));
        assert!(judged.contains_key(&sha_of(b"shared")));
        assert!(judged.contains_key(&sha_of(b"hers")));
        let read = store.load().unwrap();
        assert_eq!(read.unreadable, 1, "the line naming nobody here is kept");
        let chats: Vec<_> = read
            .events
            .iter()
            .map(|e| (e.surface, e.chat.as_str()))
            .collect();
        assert_eq!(chats, [(Surface::Chat, "c2"), (Surface::Persona, "c1")]);
        assert!(pinned(&store.blobs(), &sha_of(b"shared"))
            .unwrap()
            .is_some());
        assert!(pinned(&store.blobs(), &sha_of(b"own")).unwrap().is_none());

        let f = store
            .forget(Chat::Persona {
                persona: "mara",
                chat: "c1",
            })
            .unwrap();
        assert_eq!(f, Forgot { lines: 1, pins: 1 });
        assert!(store.forget(Chat::Assistant("../x")).is_err());
        std::fs::remove_dir_all(&h).ok();
    }

    #[test]
    fn an_unknown_name_costs_the_field_never_the_file() {
        let sha = sha_of(b"p");
        let line = format!(
            "{{\"sha\":\"{sha}\",\"surface\":\"hologram\",\"chat\":\"c\",\
             \"session_kind\":\"warp\",\"kind\":\"wink\",\"reason\":\"vibes\",\
             \"share\":{{\"from\":\"oracle\"}},\"at\":\"2026-12-10T00:00:00Z\",\"new_field\":1}}"
        );
        let e: Event = serde_json::from_str(&line).unwrap();
        assert_eq!(
            (e.surface, e.session_kind, e.kind, e.reason, e.share),
            (
                Surface::Unknown,
                None,
                Kind::Unknown,
                Some(Reason::Unknown),
                Some(Share::Unknown)
            )
        );
        assert!(!e.carries_verdict(), "an unknown kind is never counted");
    }

    #[test]
    fn development_runs_are_hidden_by_default() {
        let h = home();
        let store = Store::in_home(&h);
        let p = picture(&h, "a.png", b"x");
        for kind in [
            Some(SessionKind::Web),
            Some(SessionKind::Test),
            Some(SessionKind::Experiment),
            Some(SessionKind::Driven),
            None,
        ] {
            let kept = Kept::assistant(&session("c1", kind));
            store
                .record_within(&kept, &act(Kind::Up, None, &p), BIG, Utc::now())
                .unwrap();
        }
        let read = store.load().unwrap();
        let kinds: Vec<_> = read.owner_use().map(|e| e.session_kind).collect();
        assert_eq!(kinds, [Some(SessionKind::Web), None]);
        assert_eq!(read.events.len(), 5, "hidden, never dropped");
        std::fs::remove_dir_all(&h).ok();
    }

    #[test]
    fn the_default_settings_hold_and_a_bad_one_names_its_fix() {
        assert_eq!(Settings::default().problem(), None);
        let bad = Settings {
            sheet_uniform: 9,
            ..Settings::default()
        };
        assert!(bad.problem().unwrap().contains("sheet_uniform"));
        let chance = Settings {
            taste_agreement: 0.5,
            ..Settings::default()
        };
        assert!(chance.problem().unwrap().contains("taste_agreement"));
        let parsed: Settings = toml::from_str("promote = \"auto\"\npin_budget_mb = 10\n").unwrap();
        assert_eq!(
            (parsed.promote, parsed.pin_budget_bytes()),
            (Promote::Auto, 10 << 20)
        );
        assert!(
            toml::from_str::<Settings>("promot = \"auto\"\n").is_err(),
            "a typo is refused"
        );
    }

    /// A picture is built only out of the chat's workspace: a path that
    /// points out of it, a link swapped in to point out, a file that is not
    /// a picture and an empty one are each refused before anything is
    /// recorded. Every review of #979 asked for this ahead of the routes.
    #[test]
    fn a_picture_comes_only_out_of_the_chats_workspace() {
        let h = home();
        let ws = h.join("ws");
        std::fs::create_dir_all(ws.join("images")).unwrap();
        std::fs::write(h.join("outside.png"), b"the home's, not the chat's").unwrap();
        std::fs::write(ws.join("images/a.PNG"), b"inside").unwrap();
        std::fs::write(ws.join("notes.txt"), b"words").unwrap();
        std::fs::write(ws.join("empty.png"), b"").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(h.join("outside.png"), ws.join("images/link.png")).unwrap();
        let files = WorkspaceFiles::open(&ws).unwrap();
        let inside = Picture::open(&files, "images/a.PNG").unwrap();
        assert_eq!((inside.ext, inside.sha()), ("png", sha_of(b"inside")));
        for bad in [
            "../outside.png",
            "images/../../outside.png",
            "images/link.png",
            "notes.txt",
            "empty.png",
            "images/missing.png",
            "images",
        ] {
            assert!(Picture::open(&files, bad).is_err(), "{bad}");
        }
        let outside = h.join("outside.png");
        assert!(Picture::open(&files, outside.to_str().unwrap()).is_err());
        // The sha alone goes through the same door, and is read again when
        // the file is another one: a picture written over is not answered
        // from the one before it.
        assert_eq!(
            Picture::sha_at(&files, "images/a.PNG").unwrap(),
            inside.sha()
        );
        assert_eq!(
            Picture::sha_at(&files, "images/a.PNG").unwrap(),
            inside.sha()
        );
        for bad in [
            "../outside.png",
            "images/link.png",
            "notes.txt",
            "empty.png",
        ] {
            assert!(Picture::sha_at(&files, bad).is_err(), "{bad}");
        }
        std::fs::write(ws.join("images/a.PNG"), b"drawn over, and longer").unwrap();
        assert_eq!(
            Picture::sha_at(&files, "images/a.PNG").unwrap(),
            sha_of(b"drawn over, and longer")
        );
        std::fs::remove_dir_all(&h).ok();
    }

    /// The tap that stands is the last one, per picture and per chat: a
    /// reason given after a 👎 replaces the bare 👎, a take-back leaves
    /// none, and another chat's tap on the same picture is its own. A
    /// take-back is no verdict and pins nothing.
    /// A take-back releases the pin only when nothing else needs it: a
    /// download in the same chat, a tap in another chat or by a persona, or
    /// a pick that named the picture as a loser each keep the bytes, and
    /// the take-back of the last of them lets them go.
    #[test]
    fn a_take_back_releases_the_pin_only_when_nothing_else_needs_it() {
        let h = home();
        let store = Store::in_home(&h);
        let c1 = Kept::assistant(&session("c1", Some(SessionKind::Web)));
        let c2 = Kept::assistant(&session("c2", Some(SessionKind::Web)));
        let her = Kept::persona("ada", &session("c1", Some(SessionKind::Web))).unwrap();
        let put = |kept: &Kept, kind, p: &Picture, losers: &[Picture]| {
            let act = Act {
                kind,
                reason: None,
                picture: p,
                losers,
                share: (kind == Kind::Pick).then_some(Share::Owner),
            };
            store.record_within(kept, &act, BIG, Utc::now()).unwrap()
        };
        let held = |p: &Picture| pinned(&store.blobs(), &p.sha()).unwrap().is_some();

        // Downloaded too: the download is its own verdict and keeps it.
        let a = picture(&h, "a.png", b"a");
        put(&c1, Kind::Up, &a, &[]);
        put(&c1, Kind::Download, &a, &[]);
        put(&c1, Kind::Clear, &a, &[]);
        assert!(held(&a));
        let lost = || store.standing().unwrap().missing;
        assert_eq!(lost(), 0);

        // Tapped in two chats and by a persona: each take-back is its own,
        // and the bytes go with the last.
        let b = picture(&h, "b.png", b"b");
        put(&c1, Kind::Up, &b, &[]);
        put(&c2, Kind::Down, &b, &[]);
        put(&her, Kind::Up, &b, &[]);
        // What the judges said of it stays exactly as long as its bytes do.
        store
            .add_judged(&calibrate::Reading::of(
                &b.sha(),
                &Default::default(),
                None,
                Utc::now(),
            ))
            .unwrap();
        let judged = || store.judged().unwrap().readings.contains_key(&b.sha());
        put(&c1, Kind::Clear, &b, &[]);
        assert!(held(&b));
        put(&c2, Kind::Clear, &b, &[]);
        assert!(held(&b), "the persona chat's tap still stands");
        assert!(judged());
        put(&her, Kind::Clear, &b, &[]);
        assert!(!held(&b));
        assert!(!judged(), "a reading outlived its picture's pin");
        // Released on the owner's word, which is never a pin gone missing:
        // the doctor reads the store by the same rule the release did.
        assert_eq!(lost(), 0);

        // A loser of a pick is kept by the pick, whatever its own taps do.
        let c = picture(&h, "c.png", b"c");
        let d = picture(&h, "d.png", b"d");
        put(&c1, Kind::Down, &d, &[]);
        put(&c1, Kind::Pick, &c, std::slice::from_ref(&d));
        put(&c1, Kind::Clear, &d, &[]);
        assert!(held(&d) && held(&c));

        // Tapped again after a take-back: pinned again, and it stands.
        put(&c1, Kind::Up, &b, &[]);
        assert!(held(&b));
        // And a take-back of a picture never tapped removes nothing.
        let e = picture(&h, "e.png", b"e");
        put(&c1, Kind::Clear, &e, &[]);
        assert!(held(&a) && held(&b) && held(&c) && held(&d));

        // Forget reads the same rule: the other chats gone, c1's standing
        // lines keep exactly what they need.
        store.forget(Chat::Assistant("c2")).unwrap();
        store
            .forget(Chat::Persona {
                persona: "ada",
                chat: "c1",
            })
            .unwrap();
        assert!(held(&a) && held(&b) && held(&c) && held(&d));
        assert_eq!(
            pinned_shas(&store.blobs()).unwrap(),
            BTreeSet::from([a.sha(), b.sha(), c.sha(), d.sha()])
        );
        assert_eq!(lost(), 0);
        // A pin gone under the store's feet is still what `missing` means.
        std::fs::remove_file(pinned(&store.blobs(), &a.sha()).unwrap().unwrap()).unwrap();
        assert_eq!(lost(), 1);

        // A tap the budget refused is unscorable while it stands, and
        // nothing at all once it is taken back.
        let h = home();
        let store = Store::in_home(&h);
        let big = picture(&h, "big.png", b"past the budget");
        let tap = |kind| {
            store
                .record_within(&c1, &act(kind, None, &big), 4, Utc::now())
                .unwrap()
        };
        assert_eq!(tap(Kind::Up).refused, [big.sha()]);
        assert_eq!(store.standing().unwrap().refused, 1);
        tap(Kind::Clear);
        let stands = store.standing().unwrap();
        assert_eq!((stands.refused, stands.missing), (0, 0));

        // A picture refused on one chat's line is not that line's picture,
        // for a take-back as for a forget: kept later by another chat's
        // tap, the bytes go with that tap, and the refused verdict is as
        // unscorable as it was written, never a pin gone missing.
        tap(Kind::Up);
        store
            .record_within(&c2, &act(Kind::Up, None, &big), BIG, Utc::now())
            .unwrap();
        assert!(pinned(&store.blobs(), &big.sha()).unwrap().is_some());
        let stands = store.standing().unwrap();
        assert_eq!(
            (stands.refused, stands.missing),
            (0, 0),
            "scorable while kept"
        );
        store
            .record_within(&c2, &act(Kind::Clear, None, &big), BIG, Utc::now())
            .unwrap();
        assert!(pinned(&store.blobs(), &big.sha()).unwrap().is_none());
        let stands = store.standing().unwrap();
        assert_eq!((stands.refused, stands.missing), (1, 0));
    }

    #[test]
    fn the_last_tap_stands_and_a_take_back_leaves_none() {
        let h = home();
        let store = Store::in_home(&h);
        let c1 = Kept::assistant(&session("c1", Some(SessionKind::Web)));
        let c2 = Kept::assistant(&session("c2", Some(SessionKind::Web)));
        let her = Kept::persona("ada", &session("c1", Some(SessionKind::Web))).unwrap();
        let a = picture(&h, "a.png", b"a");
        let b = picture(&h, "b.png", b"b");
        let c = picture(&h, "c.png", b"c");
        let put = |kept: &Kept, kind, reason, p: &Picture| {
            store
                .record_within(kept, &act(kind, reason, p), BIG, Utc::now())
                .unwrap()
        };
        put(&c1, Kind::Up, None, &a);
        put(&c1, Kind::Down, None, &a);
        put(&c1, Kind::Down, Some(Reason::Body), &a);
        put(&c1, Kind::Download, None, &a);
        put(&c1, Kind::Down, None, &b);
        put(&c1, Kind::Up, None, &b);
        put(&c2, Kind::Down, Some(Reason::Look), &b);
        put(&her, Kind::Up, None, &a);
        put(&c1, Kind::Up, None, &c);
        assert!(pinned(&store.blobs(), &c.sha()).unwrap().is_some());
        let cleared = put(&c1, Kind::Clear, None, &c);
        assert!(!cleared.carries_verdict() && !cleared.pins());
        // The take-back gives the picture's bytes back: nothing else needs
        // them, and a mis-tap must not spend the budget for good.
        assert!(pinned(&store.blobs(), &c.sha()).unwrap().is_none());
        let read = store.load().unwrap();
        assert_eq!(
            read.taps(Chat::Assistant("c1")),
            BTreeMap::from([
                (a.sha(), Thumb::Down(Some(Reason::Body))),
                (b.sha(), Thumb::Up),
            ])
        );
        assert_eq!(
            read.taps(Chat::Assistant("c2")),
            BTreeMap::from([(b.sha(), Thumb::Down(Some(Reason::Look)))])
        );
        // A persona's chat ids are its own: the assistant's `c1` is another chat.
        assert_eq!(
            read.taps(Chat::Persona {
                persona: "ada",
                chat: "c1"
            }),
            BTreeMap::from([(a.sha(), Thumb::Up)])
        );
        // What a page showing three pictures is told, by path; a path that
        // is no picture here is left out, never an error.
        let files = WorkspaceFiles::open(&h).unwrap();
        let asked = ["a.png", "b.png", "c.png", "missing.png", "../x.png"].map(String::from);
        assert_eq!(
            store.taps_shown(&c1, &files, &asked).unwrap(),
            BTreeMap::from([
                ("a.png".to_string(), Thumb::Down(Some(Reason::Body))),
                ("b.png".to_string(), Thumb::Up),
            ])
        );
        let untapped = Kept::assistant(&session("c9", None));
        assert!(store
            .taps_shown(&untapped, &files, &asked)
            .unwrap()
            .is_empty());
        // A take-back on a picture never tapped pinned nothing of its own.
        let d = picture(&h, "d.png", b"d");
        put(&c2, Kind::Clear, None, &d);
        assert!(pinned(&store.blobs(), &d.sha()).unwrap().is_none());
        // And it takes no reason, as only a 👎 or a Redraw does.
        assert!(store
            .record_within(
                &c1,
                &act(Kind::Clear, Some(Reason::Look), &a),
                BIG,
                Utc::now()
            )
            .is_err());
        std::fs::remove_dir_all(&h).ok();
    }

    /// Only a kept chat records (§5, IL1), and the compiler's half of that
    /// is [`Kept`]: an incognito chat has no `Session` to build one from.
    /// The other half is here, because nothing at run time says which front
    /// end built one: the files that construct a `Kept` are named, so a new
    /// site is a decision a reviewer sees: the web chat's and the persona
    /// chat's, each handing its witness to the routes in `serve/verdicts.rs`.
    #[test]
    fn only_the_named_files_build_a_kept_witness() {
        fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
            for e in std::fs::read_dir(dir).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    walk(&p, out);
                } else if p.extension().is_some_and(|x| x == "rs") {
                    out.push(p);
                }
            }
        }
        let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let mut files = Vec::new();
        walk(&workspace.join("mecha-core/src"), &mut files);
        walk(&workspace.join("mecha-cli/src"), &mut files);
        walk(&workspace.join("mecha-mail/src"), &mut files);
        assert!(files.len() > 50, "the walk found the sources");
        let mut builds = BTreeSet::new();
        for f in files {
            let rel = f.strip_prefix(workspace).unwrap_or(&f);
            // A test module in its own file (`mod tests;`) is test code by
            // its path; one inline is cut off at its marker below. Keyed by
            // the whole path, so no two files share a name in the answer.
            if rel.file_name().is_some_and(|n| n == "tests.rs")
                || rel.components().any(|c| c.as_os_str() == "tests")
            {
                continue;
            }
            // The whole file: a cut at the first `mod tests` would hide any
            // production code after it, as it did in eight files (review of
            // #979, pass 5). This module's own tests are named below instead.
            let code = std::fs::read_to_string(&f).unwrap();
            let name = rel.to_string_lossy().into_owned();
            for line in code.lines().map(str::trim) {
                if line.starts_with("//") {
                    continue;
                }
                if line.contains("Kept::assistant(") || line.contains("Kept::persona(") {
                    builds.insert(name.clone());
                }
            }
        }
        // The fields are private, so no struct literal outside this module
        // compiles; the two constructors are the only way in. A test module
        // in its own file is skipped by its path above.
        assert_eq!(
            builds.into_iter().collect::<Vec<_>>(),
            [
                "mecha-cli/src/commands/serve/chat.rs",
                "mecha-cli/src/commands/serve/persona_chat.rs",
                "mecha-core/src/imagelearn.rs",
            ],
            "the two chats, and this module's own tests"
        );
    }
}
