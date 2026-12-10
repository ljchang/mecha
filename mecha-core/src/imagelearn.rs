//! What the owner made of the pictures: a verdict per act, kept to learn
//! from (`docs/IMAGE-LEARNING-DESIGN.md`).
//!
//! **Step 1 records and nothing reads it back into a render.** A 👍, a 👎
//! with its reason, a Redraw, a version built on, a download, a save to the
//! library, a version picked over the ones shown beside it: each is one line
//! of `~/.mecha/imagelearn/events.jsonl`, keyed by the picture's sha256, and
//! every picture a line verdicts is pinned by its bytes under `blobs/`. What
//! learns from them comes in later steps, all reading this file.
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
//! - **The pins are this store's own copies**, never `imagelib/blobs/`, whose
//!   collector deletes any blob no library entry names. A pin is bounded by
//!   the owner's byte budget ([`Settings::pin_budget_mb`]); at the budget a
//!   new pin is refused and the refusal is written on the event's own line,
//!   never an oldest-first eviction of what the owner liked.
//! - **A forgotten chat takes its lines and its pins** ([`Store::forget`]),
//!   leaving any picture another chat's line still names.
//! - **Development runs are hidden by default** ([`Event::owner_use`]): the
//!   line carries its chat's [`SessionKind`] from the moment it is written,
//!   because a mark added later cannot label lines already on file. Their
//!   lines pin nothing ([`Event::pins`]): a smoke test against the real
//!   store must not spend the owner's budget, which nothing evicts.

use crate::session::{Session, SessionKind};
use anyhow::{bail, Context, Result};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sha2::Digest;
use std::collections::BTreeSet;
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
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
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
            Kind::Unknown => false,
            Kind::Redraw => self.reason != Some(Reason::Another),
            _ => true,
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

/// What the owner did, on which pictures, as a surface hands it over. Each
/// path is one the surface already resolved inside the chat's workspace;
/// this module only reads the bytes.
#[derive(Debug, Clone)]
pub struct Act<'a> {
    pub kind: Kind,
    pub reason: Option<Reason>,
    /// The picture verdicted; for a pick, the winner.
    pub picture: &'a Path,
    /// For a pick: the versions shown beside it.
    pub losers: &'a [PathBuf],
    pub share: Option<Share>,
}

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
    /// written. The pictures are read whole first, so an act on a picture
    /// that cannot be read records nothing. Takes the settings, never a
    /// number, so the owner's budget is the only one a surface can pass.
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
        let winner = read_picture(act.picture)?;
        let losers = act
            .losers
            .iter()
            .map(|p| read_picture(p))
            .collect::<Result<Vec<_>>>()?;
        let mut event = Event {
            sha: sha_of(&winner.1),
            surface: kept.surface,
            persona: kept.persona.clone(),
            chat: kept.chat.clone(),
            session_kind: kept.session_kind,
            kind: act.kind,
            reason: act.reason,
            losers: losers.iter().map(|(_, b)| sha_of(b)).collect(),
            share: act.share,
            refused: Vec::new(),
            at: now,
        };
        if let Some(why) = event.problem() {
            bail!("not recorded: {why}");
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
                for (ext, bytes) in std::iter::once(&winner).chain(losers.iter()) {
                    let sha = sha_of(bytes);
                    if pinned(&blobs, &sha)?.is_some() {
                        continue;
                    }
                    let size = bytes.len() as u64;
                    if used.saturating_add(size) > budget {
                        if !event.refused.contains(&sha) {
                            event.refused.push(sha);
                        }
                        continue;
                    }
                    write_replacing(&blobs.join(format!("{sha}.{ext}")), bytes)?;
                    used += size;
                }
            }
            self.append(&event)
        })?;
        Ok(event)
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

    /// How the store stands: what is on file, and what of it cannot be
    /// scored. A picture refused at write time and one gone since are both
    /// unscorable, counted apart; neither is ever a neutral.
    pub fn standing(&self) -> Result<Standing> {
        let read = self.load()?;
        let blobs = self.blobs();
        let mut refused = BTreeSet::new();
        let mut verdicted = BTreeSet::new();
        for e in read.events.iter().filter(|e| e.pins()) {
            for sha in e.pictures() {
                if e.refused.iter().any(|r| r == sha) {
                    refused.insert(sha.to_string());
                } else {
                    verdicted.insert(sha.to_string());
                }
            }
        }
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
            let mut named = BTreeSet::new();
            let mut lines = 0;
            for line in text.lines().filter(|l| !l.trim().is_empty()) {
                let parsed = serde_json::from_str::<Event>(line).ok();
                let about = match &parsed {
                    Some(e) => is_about(e, chat),
                    None => line.contains(id),
                };
                if about {
                    lines += 1;
                    continue;
                }
                // What a kept line still needs pinned: its verdicted pictures,
                // less any its budget refused (those were never its bytes). A
                // known kind that pinned nothing (a Redraw for `another`, a
                // development run's line) keeps nothing. A line this build
                // cannot read, or a kind it does not know, keeps every sha it
                // mentions: a newer build's line may have pinned them.
                match &parsed {
                    Some(e) if e.kind == Kind::Unknown => named.extend(shas_in(line)),
                    Some(e) if !e.pins() => {}
                    Some(e) => named.extend(
                        e.pictures()
                            .filter(|sha| !e.refused.iter().any(|r| r == sha))
                            .map(str::to_string),
                    ),
                    None => named.extend(shas_in(line)),
                }
                kept.push_str(line);
                kept.push('\n');
            }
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

/// A picture's extension and bytes, capped at the door.
fn read_picture(path: &Path) -> Result<(String, Vec<u8>)> {
    let size = std::fs::metadata(path)
        .with_context(|| format!("reading {}", path.display()))?
        .len();
    if size > MAX_PICTURE_BYTES {
        bail!(
            "{} is {size} bytes, past the {MAX_PICTURE_BYTES} a picture may be",
            path.display()
        );
    }
    let bytes = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .filter(|e| matches!(e.as_str(), "png" | "jpg" | "jpeg" | "webp"))
        .unwrap_or_else(|| "bin".into());
    Ok((ext, bytes))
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

    fn picture(dir: &Path, name: &str, bytes: &[u8]) -> PathBuf {
        let p = dir.join(name);
        std::fs::write(&p, bytes).unwrap();
        p
    }

    fn act<'a>(kind: Kind, reason: Option<Reason>, picture: &'a Path) -> Act<'a> {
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

        let f = store.forget(Chat::Assistant("c1")).unwrap();
        assert_eq!(f, Forgot { lines: 3, pins: 1 });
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

    /// Only a kept chat records (§5, IL1), and the compiler's half of that
    /// is [`Kept`]: an incognito chat has no `Session` to build one from.
    /// The other half is here, because nothing at run time says which front
    /// end built one: the files that construct a `Kept` are named, so a new
    /// site is a decision a reviewer sees. Step 1b adds the web chat's and
    /// the persona chat's.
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
            ["mecha-core/src/imagelearn.rs"],
            "this module's own tests; 1b adds the two chats"
        );
    }
}
