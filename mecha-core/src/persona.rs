//! Personas: characters the owner authors and talks to, kept apart from the
//! assistant.
//!
//! `docs/PERSONA-DESIGN.md` is the contract; the section numbers cited here
//! are its. This module is the **store** (§4, build step 1): the folder under
//! `~/.mecha/personas/`, what each file in it means, who may write it, and the
//! links by name between a persona and its relationship templates, groups,
//! library character and voice profile. Chats, memory and the web page are
//! later steps, and read the store through this module.
//!
//! Who writes what (§4.4):
//!
//! - **The owner writes** `persona.toml`, the Markdown, relationship
//!   templates, `groups.toml` and `about-me.md`. Code never rewrites those
//!   files — a template is copied in once, and a new group is appended — so
//!   the owner's comments survive, the charter's rule.
//! - **The harness writes** `state.toml` (status, provenance, the browse lock,
//!   the version) and `versions/`. Keeping machine state out of the owner's
//!   file is what lets `lock` and a version bump happen without re-serialising
//!   a file somebody annotated.
//!
//! Separation from the assistant is by **location** (§3.2): persona
//! transcripts will live under `<persona>/sessions/`, which no reader of
//! `~/.mecha/sessions/` scans — a session kind cannot carry that, because
//! `runlog::Scan::admits` admits every kind it does not know.

use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use sha2::Digest;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use crate::imagelib::{self, write_atomic_mode};
pub use crate::imagelib::{Origin, Status};

pub mod activity;
pub mod agent;
pub mod ask;
pub mod atus;
pub mod call;
pub mod cite;
pub mod drafter;
pub mod echo;
pub mod edit;
pub mod files;
pub mod initiative;
pub mod judge;
pub mod life;
pub mod life_drafter;
pub mod memory;
pub mod memory_tools;
pub mod network;
pub mod people_draft;
pub mod recall;
pub mod replay;
pub mod replay_judge;
pub mod routine;
pub mod safety;
pub mod sampler;
pub mod search;
pub mod story;
pub mod today;
pub mod turn;
pub mod variety;
pub mod weather;
pub mod world;
pub mod writer;

/// Her people as a version holds them: the section her prompt renders
/// from her network (`network::prompt_section`, PL32), present only while
/// `[life] people` is on and someone is in it.
pub const PEOPLE_FILE: &str = "people.md";

/// A name — persona, relationship, group or voice: `[a-z0-9][a-z0-9_-]*`.
pub const MAX_NAME: usize = 64;
/// A display name, as the page and the prompt show it.
pub const MAX_DISPLAY: usize = 80;
/// Any one Markdown file the store reads whole. Bounds a read, not a prompt:
/// the prompt's budget is the chat's business (§8.2).
pub const MAX_PROSE_BYTES: u64 = 64 * 1024;

/// Folders beside the personas at the top of the store. A persona's folder
/// sits among them, so none of these can name one.
pub const RESERVED: [&str; 7] = [
    "files",
    "groups",
    "relationships",
    "voices",
    "scenarios",
    "removed",
    "sessions",
];

/// The starters of §5, shipped in the binary and copied into the owner's
/// `relationships/` once (`seed_starters`).
pub const STARTERS: [(&str, &str); 10] = [
    ("character", include_str!("persona/starters/character.md")),
    ("coach", include_str!("persona/starters/coach.md")),
    (
        "collaborator",
        include_str!("persona/starters/collaborator.md"),
    ),
    ("colleague", include_str!("persona/starters/colleague.md")),
    (
        "devils_advocate",
        include_str!("persona/starters/devils_advocate.md"),
    ),
    ("friend", include_str!("persona/starters/friend.md")),
    ("reflective", include_str!("persona/starters/reflective.md")),
    ("romantic", include_str!("persona/starters/romantic.md")),
    ("simulated", include_str!("persona/starters/simulated.md")),
    ("teacher", include_str!("persona/starters/teacher.md")),
];

/// Which starters have been offered, one name a line, in `relationships/`.
/// A starter the owner deleted is not copied back; one added by an upgrade is.
const SEEDED: &str = ".seeded";

pub fn validate_name(name: &str) -> Result<()> {
    let ok = !name.is_empty()
        && name.len() <= MAX_NAME
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
        && name.as_bytes()[0].is_ascii_alphanumeric();
    if !ok {
        bail!(
            "`{name}` is not a valid name: use lowercase letters, digits, `-` and `_`, \
             starting with a letter or digit, at most {MAX_NAME} characters"
        );
    }
    Ok(())
}

/// A persona's name: a valid name that is not one of the store's own folders.
pub fn validate_persona_name(name: &str) -> Result<()> {
    validate_name(name)?;
    if RESERVED.contains(&name) {
        bail!("`{name}` is reserved for the store's own `{name}/` folder; pick another name");
    }
    Ok(())
}

// ─── persona.toml: the owner's ─────────────────────────────────────────────

/// One name or a list of them — `relationship = "colleague"` and
/// `relationship = ["colleague", "teacher"]` both read (§5: one, several or
/// none).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(from = "OneOrMany", into = "Vec<String>")]
pub struct Names(pub Vec<String>);

#[derive(Deserialize)]
#[serde(untagged)]
enum OneOrMany {
    One(String),
    Many(Vec<String>),
}

impl From<OneOrMany> for Names {
    fn from(v: OneOrMany) -> Names {
        match v {
            OneOrMany::One(s) => Names(vec![s]),
            OneOrMany::Many(v) => Names(v),
        }
    }
}

impl From<Names> for Vec<String> {
    fn from(n: Names) -> Vec<String> {
        n.0
    }
}

/// `persona.toml`. Unknown keys fail the load by name. An unknown *value* in
/// a closed set loads as its narrowest variant and is reported
/// ([`Persona::notes`]), so a typo narrows a persona and says so rather than
/// widening it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    /// How the persona is shown and addressed; the folder name when empty.
    #[serde(default)]
    pub display: String,
    /// Relationship templates in `relationships/` (§5).
    #[serde(default)]
    pub relationship: Names,
    /// An image-library character: the persona's portrait and "self" (§8.6).
    #[serde(default)]
    pub character: Option<String>,
    /// A voice in the voice library (Library → Voices): one the TTS server
    /// lists, checked and bound when a call starts (§11). Unset speaks in the
    /// worker's own voice.
    #[serde(default)]
    pub voice: Option<String>,
    /// How fast the persona speaks on a call, 0.5–2.0; unset is the voice
    /// worker's own rate (`MECHA_VOICE_TTS_SPEED`), never the listener's
    /// remembered one (review of #490).
    #[serde(default)]
    pub voice_speed: Option<f64>,
    /// Groups declared in `groups.toml` this persona belongs to (§4.5).
    #[serde(default)]
    pub groups: Vec<String>,
    /// The model the persona is pinned to (§12.6); unset is the default.
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub tools: Tools,
    #[serde(default)]
    pub safety: Safety,
    #[serde(default)]
    pub files: FilesSettings,
    #[serde(default)]
    pub memory: MemorySettings,
    #[serde(default)]
    pub life: Life,
}

/// `[tools]`: what the owner wants the persona to have. Intersected, when a
/// chat is built, with an eligibility every tool must declare and that
/// defaults to ineligible (§3.3) — no file can widen it.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tools {
    #[serde(default)]
    pub allow: Vec<String>,
}

fn yes() -> bool {
    true
}

/// `[safety]` (§12): every switch on by default. The owner turns one off, per
/// persona; a template or a model never does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Safety {
    #[serde(default = "yes")]
    pub disclosure: bool,
    #[serde(default = "yes")]
    pub crisis: bool,
    #[serde(default = "yes")]
    pub dose: bool,
    #[serde(default = "yes")]
    pub reanchor: bool,
    /// Break reminders and the farewell check, dropped by the owner on
    /// 2026-10-01 before either was built (§12.3, §12.4). Still accepted, so a
    /// `persona.toml` written before then loads; read by nothing, and named in
    /// the persona's notes ([`retired_keys`]).
    #[serde(default, skip_serializing)]
    breaks: Option<bool>,
    #[serde(default, skip_serializing)]
    farewell: Option<bool>,
}

impl Default for Safety {
    fn default() -> Safety {
        Safety {
            disclosure: true,
            crisis: true,
            dose: true,
            reanchor: true,
            breaks: None,
            farewell: None,
        }
    }
}

impl Safety {
    /// The switches that are off and are on by default — what `show` names
    /// loudly, because each is a protection removed.
    pub fn switched_off(&self) -> Vec<&'static str> {
        [
            ("disclosure", self.disclosure),
            ("crisis", self.crisis),
            ("dose", self.dose),
            ("reanchor", self.reanchor),
        ]
        .into_iter()
        .filter(|(_, on)| !on)
        .map(|(n, _)| n)
        .collect()
    }
}

/// Where a persona's answers may come from (§10.4, D16).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Answers {
    /// Its files and its tools.
    #[default]
    Open,
    /// Only its files; web tools withheld from the chat. The narrower, so an
    /// unreadable value lands here.
    #[serde(other)]
    Files,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FilesSettings {
    #[serde(default)]
    pub answers: Answers,
}

/// Which facts about the owner a persona reads (§9.5).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum UserFacts {
    /// Only what it learned itself.
    Own,
    /// Its own, plus what the owner shared with everyone or its groups.
    #[default]
    Shared,
    /// None. The narrowest, so an unreadable value lands here.
    #[serde(other)]
    Off,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MemorySettings {
    #[serde(default = "yes")]
    pub episodic: bool,
    #[serde(default = "yes")]
    pub semantic: bool,
    #[serde(default)]
    pub user_facts: UserFacts,
    /// Whether the everyone- and group-level `about-me.md` are read.
    #[serde(default = "yes")]
    pub about_me: bool,
    /// §9.12: sections of `identity.md` evolve on their own. Off by default.
    #[serde(default)]
    pub self_update: bool,
    /// Sections of `identity.md` that never evolve; `Core` never does anyway.
    #[serde(default)]
    pub fixed: Vec<String>,
}

impl Default for MemorySettings {
    fn default() -> MemorySettings {
        MemorySettings {
            episodic: true,
            semantic: true,
            user_facts: UserFacts::default(),
            about_me: true,
            self_update: false,
            fixed: Vec::new(),
        }
    }
}

/// How intense the events of a persona's simulated life may be
/// (PERSONA-LIFE-DESIGN.md §4.3, PL3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Intensity {
    /// Major life events (illness, breakups, deaths) are open.
    Full,
    /// The narrower, so an unreadable value lands here.
    #[default]
    #[serde(other)]
    Capped,
}

/// `[life]` (PERSONA-LIFE-DESIGN.md §3.1, PL28): every part of a persona's
/// world is a switch, off by default, so a persona with none on is the
/// persona of before. Owner-written and outside `persona_propose`'s schema.
///
/// A switch decides what *exists* — tools, blocks, nightly runs — and a
/// dependency left unmet is a load error naming the missing switch
/// ([`Life::check`]), never quietly satisfied.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Life {
    /// Her simulated day, events, arcs and the today-block (§4–§5).
    #[serde(default)]
    pub world: bool,
    /// Her own network (§6): the people the owner wrote on the People tab,
    /// in each chat beside who she is. Independent of `world` (owner,
    /// 2026-11-03): a list the owner wrote needs no simulated day.
    #[serde(default)]
    pub people: bool,
    /// The teller (§4.5): the day's events, how they feel and the weather
    /// ride in the today-block; needs `world`.
    #[serde(default)]
    pub events: bool,
    /// Where they live, as the owner writes it ("Springfield, Illinois"):
    /// the harness resolves it and fetches its weather (§4.3).
    #[serde(default)]
    pub place: Option<String>,
    /// Her model of the owner's network (§7); needs `[memory] user_facts`
    /// not `"off"`.
    #[serde(default)]
    pub my_people: bool,
    /// Interests and feeds (§8); needs `world`.
    #[serde(default)]
    pub news: bool,
    /// The camera roll and `share_photo` (§10); needs `world`.
    #[serde(default)]
    pub camera: bool,
    /// The in-app feed (§11); needs `camera`.
    #[serde(default)]
    pub feed: bool,
    /// She may message first (§12, PL18); needs `world`.
    #[serde(default)]
    pub proactive: bool,
    /// Article chats remembered in full (§8.4, PL27); needs `news`.
    #[serde(default)]
    pub remember_articles: bool,
    #[serde(default)]
    pub intensity: Intensity,
    /// Refuse web searches naming the owner's people (§7.5, PL14); needs
    /// `my_people`.
    #[serde(default)]
    pub name_search_filter: bool,
    #[serde(default)]
    pub decay: Decay,
}

impl Life {
    /// Each switch that is on with what it needs off, as the load error that
    /// names both. `memory` is the same file's `[memory]`, which `my_people`
    /// is built over.
    pub fn check(&self, memory: &MemorySettings) -> Result<()> {
        let needs = [
            ("events", self.events, "world", self.world),
            ("news", self.news, "world", self.world),
            ("camera", self.camera, "world", self.world),
            ("feed", self.feed, "camera", self.camera),
            ("proactive", self.proactive, "world", self.world),
            (
                "remember_articles",
                self.remember_articles,
                "news",
                self.news,
            ),
            (
                "name_search_filter",
                self.name_search_filter,
                "my_people",
                self.my_people,
            ),
        ];
        for (part, on, need, need_on) in needs {
            if on && !need_on {
                bail!("[life] {part} needs [life] {need} = true");
            }
        }
        // Memory of the owner's people is memory of the owner: with the
        // writer recording no facts about them, it would be stored by
        // another route (§3.1).
        if self.my_people && memory.user_facts == UserFacts::Off {
            bail!("[life] my_people needs [memory] user_facts to be \"own\" or \"shared\", not \"off\"");
        }
        if let Some(place) = &self.place {
            let town = place
                .split_once(',')
                .map_or(place.as_str(), |(town, _)| town);
            if town.trim().is_empty()
                || place.chars().count() > MAX_PLACE
                || place.chars().any(char::is_control)
            {
                bail!("[life] place is a town and its state or country on one line, at most {MAX_PLACE} characters");
            }
        }
        self.decay.check()
    }
}

/// The longest `[life] place`.
pub const MAX_PLACE: usize = 80;

/// `[life.decay]` (§9, PL7): the world's decay and pruning knobs, read live.
/// Every value is a guess until the pruning counts say otherwise.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Decay {
    /// A momentary world event.
    #[serde(default = "Decay::event_half_life")]
    pub event_half_life_days: f64,
    /// An ongoing situation.
    #[serde(default = "Decay::arc_half_life")]
    pub arc_half_life_days: f64,
    /// The strength multiplier each time a row comes up again.
    #[serde(default = "Decay::retell")]
    pub retell_boost: f64,
    /// World rows below this strength are deleted, owner-origin rows never.
    #[serde(default = "Decay::prune_below")]
    pub world_prune_below: f64,
}

impl Default for Decay {
    fn default() -> Decay {
        Decay {
            event_half_life_days: Decay::event_half_life(),
            arc_half_life_days: Decay::arc_half_life(),
            retell_boost: Decay::retell(),
            world_prune_below: Decay::prune_below(),
        }
    }
}

impl Decay {
    fn event_half_life() -> f64 {
        4.0
    }
    fn arc_half_life() -> f64 {
        21.0
    }
    fn retell() -> f64 {
        1.5
    }
    fn prune_below() -> f64 {
        0.05
    }

    /// A value out of range is a load error naming the key, never clamped:
    /// unlike `intensity`, a number has no narrowest value to land on, and a
    /// clamped threshold could as easily loosen pruning as tighten it (§9).
    fn check(&self) -> Result<()> {
        let rules = [
            (
                "event_half_life_days",
                self.event_half_life_days,
                self.event_half_life_days > 0.0,
                "a number of days above 0",
            ),
            (
                "arc_half_life_days",
                self.arc_half_life_days,
                self.arc_half_life_days > 0.0,
                "a number of days above 0",
            ),
            (
                "retell_boost",
                self.retell_boost,
                self.retell_boost >= 1.0,
                "at least 1, since below 1 a retelling would weaken a row",
            ),
            (
                "world_prune_below",
                self.world_prune_below,
                (0.0..=1.0).contains(&self.world_prune_below),
                "a strength from 0 to 1",
            ),
        ];
        for (key, value, ok, want) in rules {
            if !(value.is_finite() && ok) {
                bail!("[life.decay] {key} = {value} is out of range: it must be {want}");
            }
        }
        Ok(())
    }
}

/// Closed-set values in a `persona.toml` that this binary does not know.
/// `serde(other)` has already narrowed them; this is what makes it audible.
fn unknown_values(raw: &toml::Table) -> Vec<String> {
    let checks: [(&str, &str, &[&str]); 3] = [
        ("files", "answers", &["files", "open"]),
        ("memory", "user_facts", &["own", "shared", "off"]),
        ("life", "intensity", &["capped", "full"]),
    ];
    let mut out = Vec::new();
    for (table, key, known) in checks {
        let value = raw
            .get(table)
            .and_then(|t| t.get(key))
            .and_then(|v| v.as_str());
        if let Some(v) = value {
            if !known.contains(&v) {
                out.push(format!(
                    "[{table}] {key} = \"{v}\" is not one of {}; read as the narrowest",
                    known.join(", ")
                ));
            }
        }
    }
    out
}

/// Keys this binary still accepts but no longer reads, each with why — so a
/// file that carries one is told, rather than believed to have the feature.
const RETIRED: [(&str, &str, &str); 2] = [
    (
        "safety",
        "breaks",
        "break reminders were dropped (2026-10-01)",
    ),
    (
        "safety",
        "farewell",
        "the farewell check was dropped (2026-10-01)",
    ),
];

fn retired_keys(raw: &toml::Table) -> Vec<String> {
    RETIRED
        .iter()
        .filter(|(table, key, _)| raw.get(*table).and_then(|t| t.get(*key)).is_some())
        .map(|(table, key, why)| {
            format!("[{table}] {key} is read by nothing: {why}; the line can go")
        })
        .collect()
}

// ─── state.toml: the harness's ─────────────────────────────────────────────

fn one() -> u32 {
    1
}

/// `state.toml`: machine-written, rewritten whole. A missing or damaged file
/// loads as an unapproved persona of unknown provenance — unknown is never
/// clean — and `mecha persona approve` is the way out.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct State {
    #[serde(default)]
    pub status: Status,
    #[serde(default)]
    pub origin: Origin,
    /// Hides the persona and its chats while browsing; never encryption, and
    /// nothing is withheld from a chat or the memory writer (§8.3).
    #[serde(default)]
    pub locked: bool,
    #[serde(default = "one")]
    pub version: u32,
    /// The [`content_digest`] `version` was taken at; empty before the first.
    #[serde(default)]
    pub digest: String,
    #[serde(default)]
    pub created: String,
    #[serde(default)]
    pub updated: String,
    /// How the portrait sits in the round avatar, as the owner placed it;
    /// `None` is the page's default framing (leaning to the top of the
    /// picture, unzoomed). Display only — nothing reaches a
    /// prompt, and a change is no new version.
    #[serde(
        default,
        deserialize_with = "lenient_frame",
        skip_serializing_if = "Option::is_none"
    )]
    pub frame: Option<Frame>,
    /// The content digest a model's proposal last wrote (`propose`), or
    /// `None` for a persona no model wrote. A revision goes ahead only while
    /// the files still hash to it: once the owner has edited a proposal it
    /// is theirs, and a chat cannot write over their edits (review of #493).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proposed: Option<String>,
    /// The persona's picture settings (IMAGE-DESIGN.md §15.1), the owner's
    /// alone: written by the settings page's own route, never by a tool,
    /// and read fresh each turn. A damaged table reads as the defaults, so
    /// it can never cost the rest of this file.
    #[serde(
        default,
        deserialize_with = "lenient_image",
        skip_serializing_if = "ImageSettings::is_default"
    )]
    pub image: ImageSettings,
}

/// A persona's picture settings, `state.toml`'s `[image]` table.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ImageSettings {
    #[serde(default)]
    pub touching: Touching,
    /// How its pictures are sampled (`sampling::Tuning`), in the same
    /// table: each unset field is the model's default.
    #[serde(flatten)]
    pub tuning: crate::sampling::Tuning,
    /// Its picture LoRAs (`docs/LORA-DESIGN.md` §4), beside the tuning and
    /// never part of it: written by the LoRA route alone, so a save of the
    /// other settings leaves it as it was. Read in [`lenient_image`].
    #[serde(
        default,
        skip_deserializing,
        skip_serializing_if = "crate::loras::Layer::is_inherit",
        serialize_with = "layer_value"
    )]
    pub loras: crate::loras::Layer,
}

fn layer_value<S: serde::Serializer>(l: &crate::loras::Layer, s: S) -> Result<S::Ok, S::Error> {
    l.value().serialize(s)
}

impl ImageSettings {
    fn is_default(&self) -> bool {
        *self == ImageSettings::default()
    }
}

/// How a scene whose people touch is drawn (IMAGE-DESIGN.md §15): in one
/// pass, or built in layers, slower. A value this build does not know reads
/// as one pass: a closed enum written to a store is a wire format.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Touching {
    Precise,
    #[default]
    #[serde(other)]
    Single,
}

/// The table a field at a time: a line that does not read is that line's
/// default, never the others' (`sampling::Tuning::lenient`).
fn lenient_image<'de, D: serde::Deserializer<'de>>(d: D) -> Result<ImageSettings, D::Error> {
    let raw = Option::<toml::Value>::deserialize(d)?;
    let table = match raw {
        Some(toml::Value::Table(table)) => table,
        // A table that is not one still held whatever list it held: it
        // applies nothing, never the chat's.
        Some(other) => {
            return Ok(ImageSettings {
                loras: crate::loras::Layer::Damaged(other),
                ..ImageSettings::default()
            })
        }
        None => return Ok(ImageSettings::default()),
    };
    Ok(ImageSettings {
        touching: table
            .get("touching")
            .and_then(|v| v.clone().try_into::<Touching>().ok())
            .unwrap_or_default(),
        tuning: crate::sampling::Tuning::lenient(&table),
        loras: crate::loras::Layer::read(table.get("loras")),
    })
}

/// Where a portrait sits in its circle, as the page draws it: `x` and `y`
/// are CSS `object-position` fractions — how far across what the circle
/// hides the picture has slid, 0 at its left or top edge, 1 at its right or
/// bottom — and `zoom` a scale about that same point (1 is the picture
/// `cover`-fitted, as it was before frames).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Frame {
    pub x: f32,
    pub y: f32,
    pub zoom: f32,
}

/// The furthest the avatar zooms in.
pub const MAX_FRAME_ZOOM: f32 = 4.0;

impl Frame {
    /// The frame if every number is one the page can draw.
    pub fn checked(self) -> Result<Frame> {
        let unit = |v: f32| v.is_finite() && (0.0..=1.0).contains(&v);
        if !unit(self.x) || !unit(self.y) {
            bail!("a frame's x and y are 0 to 1");
        }
        if !self.zoom.is_finite() || !(1.0..=MAX_FRAME_ZOOM).contains(&self.zoom) {
            bail!("a frame's zoom is 1 to {MAX_FRAME_ZOOM}");
        }
        Ok(self)
    }
}

/// A frame that does not parse, or is out of range, loads as none: a bad
/// framing line costs the framing, never the persona.
fn lenient_frame<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Frame>, D::Error> {
    let raw = Option::<toml::Value>::deserialize(d)?;
    Ok(raw
        .and_then(|v| v.try_into::<Frame>().ok())
        .and_then(|f| f.checked().ok()))
}

impl Default for State {
    fn default() -> State {
        State {
            status: Status::Candidate,
            origin: Origin::ModelUntrusted,
            locked: false,
            version: 1,
            digest: String::new(),
            created: String::new(),
            updated: String::new(),
            frame: None,
            proposed: None,
            image: ImageSettings::default(),
        }
    }
}

fn now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

// ─── Markdown ──────────────────────────────────────────────────────────────

/// `text` with every `<!-- … -->` removed: what reaches a prompt. An
/// unterminated comment swallows the rest of the file — the fail-closed
/// reading, since a comment is where an evolved section keeps the text it
/// replaced (§9.12) — and `true` says it happened.
pub fn strip_comments(text: &str) -> (String, bool) {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("<!--") {
        out.push_str(&rest[..start]);
        match rest[start + 4..].find("-->") {
            Some(end) => rest = &rest[start + 4 + end + 3..],
            None => return (out, true),
        }
    }
    out.push_str(rest);
    (out, false)
}

/// One `## ` section of a Markdown file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Section {
    pub heading: String,
    pub body: String,
}

/// The level-two sections of `text`, comments stripped first so a heading
/// inside one is not a section, and fenced code skipped. Text before the
/// first `## ` is not a section.
pub fn sections(text: &str) -> Vec<Section> {
    let (text, _) = strip_comments(text);
    let mut out: Vec<Section> = Vec::new();
    let mut fenced = false;
    for line in text.lines() {
        if line.trim_start().starts_with("```") {
            fenced = !fenced;
        }
        if !fenced {
            if let Some(h) = line.strip_prefix("## ") {
                out.push(Section {
                    heading: h.trim().to_string(),
                    body: String::new(),
                });
                continue;
            }
        }
        if let Some(s) = out.last_mut() {
            s.body.push_str(line);
            s.body.push('\n');
        }
    }
    for s in &mut out {
        s.body = s.body.trim().to_string();
    }
    out
}

/// A template's suggestions, from its `+++` front matter (§5): copied into a
/// persona created from it, and nothing after that.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Suggest {
    #[serde(default)]
    pub tools: Vec<String>,
    #[serde(default)]
    pub answers: Option<Answers>,
}

/// Split `+++ … +++` front matter off a template. No front matter is none.
/// Line endings are read as LF: `read_prose` admits CRLF, and a template
/// saved on Windows must not silently lose its suggestions and render its
/// front matter into a prompt (found on review of #405).
fn front_matter(text: &str) -> Result<(Suggest, String)> {
    let text = text.replace("\r\n", "\n");
    let Some(rest) = text.strip_prefix("+++\n") else {
        return Ok((Suggest::default(), text));
    };
    let (head, body) = if let Some(body) = rest.strip_prefix("+++\n") {
        ("", body)
    } else {
        let end = rest
            .find("\n+++\n")
            .map(|i| (i, i + 5))
            .or_else(|| rest.strip_suffix("\n+++").map(|h| (h.len(), rest.len())))
            .ok_or_else(|| anyhow!("front matter opened with `+++` is never closed"))?;
        (&rest[..end.0], &rest[end.1..])
    };
    let suggest: Suggest = parse_toml(head).context("reading the front matter")?;
    Ok((suggest, body.to_string()))
}

// ─── The loaded store ──────────────────────────────────────────────────────

/// Something in the store that would not load, kept so the CLI can say so:
/// a persona that silently fails to load looks exactly like one never made.
#[derive(Debug, Clone)]
pub struct LoadError {
    pub path: PathBuf,
    pub why: String,
}

/// A relationship template (§5).
#[derive(Debug, Clone, PartialEq)]
pub struct Relationship {
    pub name: String,
    pub suggest: Suggest,
    /// The file as written, front matter and comments included — what a
    /// version digests and snapshots.
    pub raw: String,
    /// Whether it is still byte-for-byte a shipped starter.
    pub starter: bool,
}

/// The rates a persona may speak at on a call — the voice worker's own
/// (`MIN_SPEED, MAX_SPEED` in `scripts/voice/worker.py`).
pub const VOICE_SPEED: std::ops::RangeInclusive<f64> = 0.5..=2.0;

/// One group, as `groups.toml` declares it. Membership lives in each
/// persona's `groups`, once.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GroupDecl {
    #[serde(default)]
    pub description: String,
}

/// A persona as loaded.
#[derive(Debug, Clone, PartialEq)]
pub struct Persona {
    /// The folder's name.
    pub name: String,
    pub settings: Settings,
    pub state: State,
    /// `identity.md` as written.
    pub identity: String,
    /// `motivation.md` as written; empty when absent.
    pub motivation: String,
    /// Loaded, but not as written: an unknown value narrowed, a missing
    /// `state.toml`. Shown beside the persona, never swallowed.
    pub notes: Vec<String>,
}

impl Persona {
    pub fn display(&self) -> &str {
        if self.settings.display.trim().is_empty() {
            &self.name
        } else {
            self.settings.display.trim()
        }
    }
}

/// Every persona on the machine and what they link to, sorted by name.
#[derive(Debug, Clone, Default)]
pub struct Store {
    dir: PathBuf,
    personas: Vec<Persona>,
    relationships: BTreeMap<String, Relationship>,
    groups: BTreeMap<String, GroupDecl>,
    errors: Vec<LoadError>,
}

fn read_prose(path: &Path) -> Result<String> {
    let meta = std::fs::metadata(path).with_context(|| format!("reading {}", path.display()))?;
    if meta.len() > MAX_PROSE_BYTES {
        bail!(
            "{} is {} KB; files here are capped at {} KB",
            path.display(),
            meta.len() / 1024,
            MAX_PROSE_BYTES / 1024
        );
    }
    let text =
        std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    if let Some(c) = forbidden_control(&text) {
        bail!(
            "{} holds a control character (U+{:04X}); only newlines and tabs are allowed",
            path.display(),
            c as u32
        );
    }
    Ok(text)
}

/// The first control character in `text` a terminal or page could act on.
/// A carriage return is allowed only as half of a CRLF: alone it returns
/// the cursor to overwrite the line it is on.
fn forbidden_control(text: &str) -> Option<char> {
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\r' {
            if chars.peek() != Some(&'\n') {
                return Some(c);
            }
        } else if is_forbidden_control(c) {
            return Some(c);
        }
    }
    None
}

/// Parse a TOML file of this store with every string in it — key or value,
/// however deep — held to the prose rule. A TOML escape (`"\u001b"`) gets a
/// control character past [`read_prose`]'s check on the file's bytes, and
/// any field can reach the terminal (`show`, `problems`, the approval
/// screen), so the check is over the parsed values, not a list of fields.
fn parse_toml<T: serde::de::DeserializeOwned>(text: &str) -> Result<T> {
    fn walk(v: &toml::Value) -> Option<char> {
        match v {
            toml::Value::String(s) => forbidden_control(s),
            toml::Value::Array(a) => a.iter().find_map(walk),
            toml::Value::Table(t) => t
                .iter()
                .find_map(|(k, v)| forbidden_control(k).or_else(|| walk(v))),
            _ => None,
        }
    }
    let table: toml::Table = toml::from_str(text)?;
    if let Some(c) = walk(&toml::Value::Table(table.clone())) {
        bail!(
            "a value holds a control character (U+{:04X}); only newlines and tabs are allowed",
            c as u32
        );
    }
    Ok(table.try_into()?)
}

/// A control character a terminal or page could act on. Prose from this
/// store is printed raw before a `[y/N]` (`mecha persona approve`), so text
/// that could repaint the screen would repaint the review of itself —
/// `imagelib::validate_text`'s rule, with tabs allowed for Markdown.
fn is_forbidden_control(c: char) -> bool {
    c.is_control() && !matches!(c, '\n' | '\t')
}

fn dir_name(path: &Path) -> Option<String> {
    path.file_name()
        .and_then(|n| n.to_str())
        .map(str::to_string)
}

impl Store {
    /// `~/.mecha/personas`.
    pub fn default_dir() -> Result<PathBuf> {
        Ok(crate::work::mecha_home()?.join("personas"))
    }

    /// Read the whole store. Best-effort per item and **read-only**: a
    /// missing directory is an empty store, and a broken file is an entry in
    /// [`Store::errors`], never a silent absence.
    pub fn load(dir: &Path) -> Store {
        let mut store = Store {
            dir: dir.to_path_buf(),
            ..Store::default()
        };
        store.load_relationships();
        store.load_groups();
        let Ok(items) = std::fs::read_dir(dir) else {
            return store;
        };
        let mut dirs: Vec<PathBuf> = items
            .flatten()
            .map(|i| i.path())
            .filter(|p| p.is_dir())
            .collect();
        dirs.sort();
        for path in dirs {
            let Some(name) = dir_name(&path) else {
                continue;
            };
            let manifest = path.join("persona.toml");
            if name.starts_with('.') {
                continue;
            }
            if RESERVED.contains(&name.as_str()) {
                // The store's own folder. One holding a persona is a persona
                // nobody can address, which is worth saying.
                if manifest.is_file() {
                    store.errors.push(LoadError {
                        path: manifest,
                        why: format!("`{name}` is a reserved name; a persona cannot live here"),
                    });
                }
                continue;
            }
            if !manifest.is_file() {
                continue;
            }
            match load_persona(&path, &name) {
                Ok(p) => store.personas.push(p),
                Err(e) => store.errors.push(LoadError {
                    path: manifest,
                    why: format!("{e:#}"),
                }),
            }
        }
        store
    }

    fn load_relationships(&mut self) {
        let Ok(items) = std::fs::read_dir(self.dir.join("relationships")) else {
            return;
        };
        for item in items.flatten() {
            let path = item.path();
            let Some(file) = dir_name(&path) else {
                continue;
            };
            let Some(name) = file.strip_suffix(".md") else {
                continue;
            };
            if file.starts_with('.') || !path.is_file() {
                continue;
            }
            let loaded = validate_name(name).and_then(|()| {
                let raw = read_prose(&path)?;
                let (suggest, _) = front_matter(&raw)?;
                let starter = STARTERS.iter().any(|(n, t)| *n == name && *t == raw);
                Ok(Relationship {
                    name: name.to_string(),
                    suggest,
                    raw,
                    starter,
                })
            });
            match loaded {
                Ok(r) => {
                    self.relationships.insert(r.name.clone(), r);
                }
                Err(e) => self.errors.push(LoadError {
                    path,
                    why: format!("{e:#}"),
                }),
            }
        }
    }

    fn load_groups(&mut self) {
        let path = self.dir.join("groups.toml");
        if !path.is_file() {
            return;
        }
        let loaded = read_prose(&path).and_then(|raw| {
            let groups: BTreeMap<String, GroupDecl> = parse_toml(&raw)?;
            for name in groups.keys() {
                validate_name(name)?;
            }
            Ok(groups)
        });
        match loaded {
            Ok(g) => self.groups = g,
            Err(e) => self.errors.push(LoadError {
                path,
                why: format!("{e:#}"),
            }),
        }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn all(&self) -> &[Persona] {
        &self.personas
    }

    pub fn get(&self, name: &str) -> Option<&Persona> {
        self.personas.iter().find(|p| p.name == name)
    }

    /// What a browsing surface lists: locked personas only once the library
    /// is unlocked. The lock hides; it never withholds (§8.3).
    pub fn visible(&self, unlocked: bool) -> impl Iterator<Item = &Persona> {
        self.personas
            .iter()
            .filter(move |p| unlocked || !p.state.locked)
    }

    pub fn relationships(&self) -> &BTreeMap<String, Relationship> {
        &self.relationships
    }

    pub fn groups(&self) -> &BTreeMap<String, GroupDecl> {
        &self.groups
    }

    pub fn errors(&self) -> &[LoadError] {
        &self.errors
    }

    /// The persona's folder — for the owner's doors (the CLI, the page).
    /// **Never a jail root:** `sessions/`, `state.toml`, `memory.db` and
    /// `world.db` sit in it beside `files/`. A tool reading a persona's
    /// material is jailed to [`Store::files_roots`] instead.
    pub fn persona_dir(&self, name: &str) -> PathBuf {
        self.dir.join(name)
    }

    /// The `files/` folders `p` may read, most specific first: its own, each
    /// group it joins that `groups.toml` declares, and everyone's (§10.2).
    /// These are the only roots a persona's file tools may resolve in —
    /// joined here, not checked: canonicalising and containing a path in one
    /// (and a root that does not exist yet) is the resolver's job when step 3
    /// builds it. A group that is not declared
    /// contributes nothing: a broken link grants no access.
    pub fn files_roots(&self, p: &Persona) -> Vec<PathBuf> {
        let mut roots = vec![self.dir.join(&p.name).join("files")];
        for g in &p.settings.groups {
            if self.groups.contains_key(g) {
                roots.push(self.dir.join("groups").join(g).join("files"));
            }
        }
        roots.push(self.dir.join("files"));
        roots
    }

    /// Where this persona's chats will be kept (§3.2) — apart from
    /// `~/.mecha/sessions/`, which is the separation.
    pub fn sessions_dir(&self, name: &str) -> PathBuf {
        self.dir.join(name).join("sessions")
    }

    /// Everything wrong with how `p` links to the rest of the store and the
    /// image library, each named. Empty is a persona that can run as written.
    pub fn problems(&self, p: &Persona, lib: &imagelib::Library) -> Vec<String> {
        let mut out = Vec::new();
        if p.state.status != Status::Approved {
            out.push(format!(
                "not approved — `mecha persona approve {}` after reading it",
                p.name
            ));
        }
        for r in &p.settings.relationship.0 {
            if !self.relationships.contains_key(r) {
                out.push(format!(
                    "names relationship `{r}`, which is not in {}",
                    self.dir.join("relationships").display()
                ));
            }
        }
        if let Some(c) = &p.settings.character {
            match lib.get(imagelib::Kind::Character, c) {
                None => out.push(format!(
                    "names character `{c}`, which is not in the image library"
                )),
                Some(e) if e.status != Status::Approved => out.push(format!(
                    "names character `{c}`, which is a candidate the owner has not approved"
                )),
                Some(_) => {}
            }
        }
        // The voice itself is the TTS server's to know, and a call asks it
        // (`call_voice`); the rate is checkable here.
        if let Some(speed) = p.settings.voice_speed {
            if !VOICE_SPEED.contains(&speed) {
                out.push(format!(
                    "voice_speed {speed} is outside {:.1}–{:.1}",
                    VOICE_SPEED.start(),
                    VOICE_SPEED.end()
                ));
            }
        }
        for g in &p.settings.groups {
            if !self.groups.contains_key(g) {
                out.push(format!(
                    "joins group `{g}`, which groups.toml does not declare"
                ));
            }
        }
        let secs = sections(&p.identity);
        match secs.iter().find(|s| s.heading.eq_ignore_ascii_case("core")) {
            None => out.push(
                "identity.md has no `## Core` section — the part that never changes and \
                 is re-read in long chats"
                    .to_string(),
            ),
            Some(core) if core.body.is_empty() => {
                out.push("identity.md's `## Core` section is empty".to_string())
            }
            Some(_) => {}
        }
        for f in &p.settings.memory.fixed {
            if !secs.iter().any(|s| s.heading.eq_ignore_ascii_case(f)) {
                out.push(format!(
                    "[memory] fixed names section `{f}`, which identity.md does not have"
                ));
            }
        }
        for (file, text) in [
            ("identity.md", &p.identity),
            ("motivation.md", &p.motivation),
        ] {
            if strip_comments(text).1 {
                out.push(format!(
                    "{file} has an unclosed `<!--`: everything after it is left out"
                ));
            }
        }
        if let Err(e) = routine::load(&self.persona_dir(&p.name)) {
            out.push(format!("{e:#}"));
        }
        let life = match life::load(&self.persona_dir(&p.name)) {
            Ok(profile) => profile,
            Err(e) => {
                out.push(format!("{e:#}"));
                None
            }
        };
        // Their network's portrait links, resolved on load like the
        // persona's own; a network that cannot be read is named, never an
        // empty one. Whatever the switches say: the measures and `mecha
        // persona people` read it with their people off too (review of #828).
        match network::Network::read(&self.persona_dir(&p.name)) {
            Ok(n) => {
                if !n.people.is_empty() {
                    if let Some(life) = &life {
                        for h in &life.household {
                            let known = n.people.iter().any(|p| {
                                p.name.eq_ignore_ascii_case(&h.person)
                                    || p.aliases.iter().any(|a| a.eq_ignore_ascii_case(&h.person))
                            });
                            if !known {
                                out.push(format!(
                                    "life.toml household person {:?} names no one on their People tab",
                                    h.person
                                ));
                            }
                        }
                    }
                }
                out.extend(n.broken_links(lib));
                out.extend(n.unreadable_edges());
            }
            Err(e) => out.push(format!("their network does not load: {e:#}")),
        }
        out
    }

    /// The bytes a version is taken over: the persona's own files and the
    /// relationship templates it names, framed by name so no two layouts
    /// digest alike. `Err` when a named template is missing — there is no
    /// version of a persona whose prompt cannot be rendered.
    fn version_files(&self, p: &Persona) -> Result<Vec<(String, String)>> {
        let dir = self.persona_dir(&p.name);
        let mut files = vec![
            (
                "persona.toml".to_string(),
                read_prose(&dir.join("persona.toml"))?,
            ),
            ("identity.md".to_string(), p.identity.clone()),
            ("motivation.md".to_string(), p.motivation.clone()),
        ];
        for r in &p.settings.relationship.0 {
            let t = self
                .relationships
                .get(r)
                .ok_or_else(|| anyhow!("names relationship `{r}`, which is not there"))?;
            files.push((format!("relationships/{r}.md"), t.raw.clone()));
        }
        // Her people, as her prompt renders them (PL32), while `[life]
        // people` is on and there is someone to name: a version covers what
        // a chat renders, so a change to her network is a new version. A
        // network that cannot be read is no version, never a prompt
        // without her people in it.
        if p.settings.life.people {
            let section = network::prompt_section(
                &network::Network::read(&dir)
                    .with_context(|| format!("reading `{}`'s network", p.name))?,
            );
            if !section.is_empty() {
                files.push((PEOPLE_FILE.to_string(), section));
            }
        }
        Ok(files)
    }

    /// The digest of what a chat with `p` would render from, as the files
    /// stand now.
    pub fn content_digest(&self, p: &Persona) -> Result<String> {
        Ok(digest_of(&self.version_files(p)?))
    }
}

fn digest_of(files: &[(String, String)]) -> String {
    let mut h = sha2::Sha256::new();
    for (name, text) in files {
        h.update(format!("{}\n{}\n", name, text.len()).as_bytes());
        h.update(text.as_bytes());
    }
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

fn load_persona(dir: &Path, name: &str) -> Result<Persona> {
    validate_persona_name(name)?;
    let raw = read_prose(&dir.join("persona.toml"))?;
    let settings: Settings = parse_toml(&raw)?;
    let table: toml::Table = toml::from_str(&raw)?;
    let mut notes = unknown_values(&table);
    notes.extend(retired_keys(&table));
    settings.life.check(&settings.memory)?;
    if settings.display.chars().count() > MAX_DISPLAY || settings.display.contains(['\n', '\t']) {
        bail!("display is one line of at most {MAX_DISPLAY} characters");
    }
    for r in &settings.relationship.0 {
        validate_name(r).context("in `relationship`")?;
    }
    for g in &settings.groups {
        validate_name(g).context("in `groups`")?;
    }
    let state_path = dir.join("state.toml");
    let state = if state_path.is_file() {
        // The same door as every other file here: size cap, control
        // characters, then the parse.
        match read_prose(&state_path).and_then(|s| parse_toml::<State>(&s)) {
            Ok(s) => s,
            Err(e) => {
                notes.push(format!(
                    "state.toml does not read ({e:#}); treated as unapproved"
                ));
                State::default()
            }
        }
    } else {
        notes.push("no state.toml: made outside mecha, so unapproved until you approve it".into());
        State::default()
    };
    let identity_path = dir.join("identity.md");
    if !identity_path.is_file() {
        bail!("no identity.md");
    }
    let identity = read_prose(&identity_path)?;
    let motivation_path = dir.join("motivation.md");
    let motivation = if motivation_path.is_file() {
        read_prose(&motivation_path)?
    } else {
        String::new()
    };
    Ok(Persona {
        name: name.to_string(),
        settings,
        state,
        identity,
        motivation,
        notes,
    })
}

// ─── Writing ───────────────────────────────────────────────────────────────

const ABOUT_ME: &str = "\
<!-- What personas may know about you. Every persona with `about_me = true`
     (the default) reads this file at the level it sits at: the top of the
     store is everyone, groups/<group>/about-me.md is that group only.
     No model writes a line here. Comments like this one are never read. -->
";

const GROUPS_TOML: &str = "\
# Groups of personas that share an about-me.md and a files/ folder
# (groups/<group>/). Declare a group here; a persona joins it with
# `groups = [\"work\"]` in its own persona.toml — membership lives there, once.
#
# [work]
# description = \"the kelp project\"
";

/// A folder of the store, owner-only like every `~/.mecha` leaf: what is in
/// here is about the owner. Re-applied to a folder that already exists.
fn private_dir(dir: &Path) -> Result<()> {
    crate::create_private_dir(dir).with_context(|| format!("creating {}", dir.display()))
}

/// Claim a new owner-only folder: fails if it exists, so two claims of one
/// name cannot both succeed.
fn claim_dir(dir: &Path) -> std::io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(dir)
}

/// Write-then-rename, owner-only.
fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    write_atomic_mode(path, bytes, Some(0o600))
}

/// Create the store's shared folders and files where missing, and offer the
/// starters. Never overwrites anything.
pub fn ensure_layout(dir: &Path) -> Result<()> {
    private_dir(dir)?;
    // No `voices/` since 2026-10-01: a persona names a library voice (§11).
    // The name stays reserved, so a folder left by an older build is never
    // read as a persona.
    for sub in ["files", "groups", "relationships", "scenarios"] {
        private_dir(&dir.join(sub))?;
    }
    write_new(&dir.join("about-me.md"), ABOUT_ME)?;
    write_new(&dir.join("groups.toml"), GROUPS_TOML)?;
    let store = Store::load(dir);
    for g in store.groups.keys() {
        ensure_group_dirs(dir, g)?;
    }
    seed_starters(dir)?;
    Ok(())
}

fn ensure_group_dirs(dir: &Path, group: &str) -> Result<()> {
    let g = dir.join("groups").join(group);
    private_dir(&g)?;
    private_dir(&g.join("files"))?;
    write_new(&g.join("about-me.md"), ABOUT_ME)?;
    Ok(())
}

/// Write `text` to `path` only if nothing is there. `Ok(false)` when
/// something was.
fn write_new(path: &Path, text: &str) -> Result<bool> {
    use std::io::Write;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    match options.open(path) {
        Ok(mut f) => {
            f.write_all(text.as_bytes())
                .with_context(|| format!("writing {}", path.display()))?;
            Ok(true)
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
        Err(e) => Err(e).with_context(|| format!("creating {}", path.display())),
    }
}

/// Copy each starter the owner has not yet been offered into
/// `relationships/`. A starter is offered once: deleting it keeps it
/// deleted, editing it keeps the edit, and an upgrade that ships a new one
/// adds just that one. Returns the names copied.
pub fn seed_starters(dir: &Path) -> Result<Vec<String>> {
    let rel = dir.join("relationships");
    private_dir(dir)?;
    private_dir(&rel)?;
    let seeded_path = rel.join(SEEDED);
    let mut seeded: BTreeSet<String> = match std::fs::read_to_string(&seeded_path) {
        Ok(s) => s
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .map(str::to_string)
            .collect(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => BTreeSet::new(),
        Err(e) => return Err(e).with_context(|| format!("reading {}", seeded_path.display())),
    };
    let mut copied = Vec::new();
    let mut offered = false;
    for (name, text) in STARTERS {
        if seeded.contains(name) {
            continue;
        }
        if write_new(&rel.join(format!("{name}.md")), text)? {
            copied.push(name.to_string());
        }
        // Offered even when the owner already had a file of that name.
        seeded.insert(name.to_string());
        offered = true;
    }
    if offered || !seeded_path.exists() {
        let mut text: String = seeded.iter().map(|n| format!("{n}\n")).collect();
        text.insert_str(
            0,
            "# Starters already offered; one deleted from here is offered again.\n",
        );
        write_private(&seeded_path, text.as_bytes())?;
    }
    Ok(copied)
}

/// Declare a group: appended to `groups.toml` (the owner's comments kept),
/// with its folder and about-me made.
pub fn add_group(dir: &Path, name: &str, description: &str) -> Result<()> {
    validate_name(name)?;
    // Held to the loader's rule before it is written: one bad value makes
    // the whole of groups.toml refuse to load, and every group link with it.
    if forbidden_control(description).is_some() || description.contains('\n') {
        bail!("a group's description is one line, without control characters");
    }
    ensure_layout(dir)?;
    let store = Store::load(dir);
    if let Some(e) = store
        .errors
        .iter()
        .find(|e| e.path.ends_with("groups.toml"))
    {
        bail!("groups.toml does not read ({}); fix it first", e.why);
    }
    if store.groups.contains_key(name) {
        bail!("group `{name}` is already declared");
    }
    let path = dir.join("groups.toml");
    let mut text = std::fs::read_to_string(&path)?;
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    text.push_str(&format!("\n[{name}]\n"));
    if !description.trim().is_empty() {
        text.push_str(&format!(
            "description = {}\n",
            toml::Value::String(description.trim().to_string())
        ));
    }
    write_private(&path, text.as_bytes())?;
    ensure_group_dirs(dir, name)
}

/// What a new persona is made of.
#[derive(Debug, Clone, Default)]
pub struct NewPersona {
    pub name: String,
    pub display: String,
    pub relationships: Vec<String>,
    pub character: Option<String>,
    pub voice: Option<String>,
    pub groups: Vec<String>,
    pub locked: bool,
    /// Who wrote it. Only `Owner` is approved on creation; the default is
    /// `ModelUntrusted`, so a door that forgets to say makes a candidate.
    pub origin: Origin,
}

fn quoted(s: &str) -> String {
    toml::Value::String(s.to_string()).to_string()
}

fn quoted_list(items: &[String]) -> String {
    let inner: Vec<String> = items.iter().map(|s| quoted(s)).collect();
    format!("[{}]", inner.join(", "))
}

/// The commented `persona.toml` a new persona starts with. Every switch is
/// written out at its default, so the owner reads what is on rather than
/// having to know it. Tuning numbers are not switches and stay out:
/// `[life.decay]` written here would freeze today's guesses into every new
/// persona, where a later change to the defaults could never reach them.
fn render_settings(new: &NewPersona, tools: &[String], answers: Answers) -> String {
    let opt = |key: &str, v: &Option<String>, hint: &str| match v {
        Some(v) => format!("{key:<12} = {}\n", quoted(v)),
        None => format!("# {key:<10} = {hint}\n"),
    };
    let relationship = match new.relationships.as_slice() {
        [] => "# relationship = \"colleague\"   # a template in ../relationships/, or several\n"
            .to_string(),
        [one] => format!("relationship = {}\n", quoted(one)),
        many => format!("relationship = {}\n", quoted_list(many)),
    };
    format!(
        "# {name}: the settings the code reads. Yours — only you change it, here\n\
         # or in the page's form, which sets values in place and keeps comments.\n\
         # Who they are lives in identity.md, what they want in motivation.md.\n\
         # docs/PERSONA-DESIGN.md §4.3 explains each field.\n\
         \n\
         display      = {display}\n\
         {relationship}\
         {character}\
         {voice}\
         # voice_speed = 1.0   # 0.5–2.0 on a call; unset is the voice worker's\n\
         groups       = {groups}   # declared in ../groups.toml\n\
         # model      = \"local\"      # pin a model; unset is the default\n\
         \n\
         [tools]\n\
         # Asked for, not granted: a chat gets only tools that declare themselves\n\
         # safe for a persona, and nothing that reads your mail, calendar or graph.\n\
         allow = {tools}\n\
         \n\
         [safety]   # all on by default; turn one off for this persona only\n\
         disclosure = true\n\
         crisis     = true\n\
         dose       = true\n\
         reanchor   = true\n\
         \n\
         [files]\n\
         answers = {answers}   # \"files\": only its files, web tools withheld · \"open\"\n\
         \n\
         [memory]\n\
         episodic    = true\n\
         semantic    = true\n\
         user_facts  = \"shared\"   # own | shared | off\n\
         about_me    = true\n\
         self_update = false      # let identity.md's sections evolve on their own\n\
         fixed       = []         # sections that never evolve; Core never does\n\
         \n\
         [life]   # a life of its own, every part off; docs/PERSONA-LIFE-DESIGN.md §3.1\n\
         world     = false        # its simulated day and what happens in it\n\
         people    = false        # the people in its life, from the People tab\n\
         events    = false        # its day's events, mood and weather in each chat; needs world\n\
         # place   = \"Springfield, Illinois\"   # where it lives, for its weather\n\
         my_people = false        # what it learns of your people; needs user_facts\n\
         news      = false        # feeds you register; needs world\n\
         camera    = false        # a camera roll; needs world\n\
         feed      = false        # an in-app feed; needs camera\n\
         proactive = false        # it may message first; needs world\n\
         remember_articles  = false   # article chats remembered in full; needs news\n\
         name_search_filter = false   # no web searches naming your people; needs my_people\n\
         intensity = \"capped\"     # capped | full: whether major life events happen\n",
        name = new.name,
        display = quoted(&new.display),
        character = opt(
            "character",
            &new.character,
            "\"mara\"   # an image-library character: the portrait"
        ),
        voice = opt(
            "voice",
            &new.voice,
            "\"ada\"   # a voice in Library → Voices"
        ),
        groups = quoted_list(&new.groups),
        tools = quoted_list(tools),
        answers = quoted(match answers {
            Answers::Files => "files",
            Answers::Open => "open",
        }),
    )
}

fn identity_template(display: &str) -> String {
    format!(
        "# {display}\n\
         \n\
         <!-- Who {display} is, in your words. Everything outside comments like\n     \
         this one is read into every chat with them; comments are notes to\n     \
         yourself and never reach a chat.\n\
         \n     \
         `## Core` is who they are at heart: it never changes on its own, and\n     \
         it is re-read to them in long chats. Add, rename or remove the other\n     \
         sections freely. -->\n\
         \n\
         ## Core\n\
         \n\
         ## How they talk\n\
         \n\
         ## Background\n"
    )
}

fn motivation_template(display: &str) -> String {
    format!(
        "# What {display} wants\n\
         \n\
         <!-- Their wants and values, as part of who they are — not your\n     \
         priorities, and never a charter. A goal for one conversation is set\n     \
         when the chat opens, not here. -->\n"
    )
}

/// Create a persona. The owner's are approved on creation. The folder is
/// claimed with an exclusive create, so two creations of one name cannot
/// both succeed, and every link it names must resolve — a persona is never
/// *created* broken, though a later hand edit can break it (and is told so).
pub fn create(dir: &Path, lib: &imagelib::Library, new: NewPersona) -> Result<Persona> {
    create_with(dir, lib, new, None)
}

/// [`create`], with the identity and motivation a proposal wrote in place of
/// the templates. A proposal may link a character the owner has not yet
/// approved (ruled 2026-10-01: the approve view offers both at once), so its
/// character is checked by [`propose`], and only for existing.
fn create_with(
    dir: &Path,
    lib: &imagelib::Library,
    new: NewPersona,
    prose: Option<(&str, &str)>,
) -> Result<Persona> {
    validate_persona_name(&new.name)?;
    let mut new = new;
    if new.display.trim().is_empty() {
        new.display = new.name.clone();
    }
    if new.display.chars().count() > MAX_DISPLAY || new.display.chars().any(char::is_control) {
        bail!("a display name is one line of at most {MAX_DISPLAY} characters");
    }
    ensure_layout(dir)?;
    let store = Store::load(dir);
    let mut tools: Vec<String> = Vec::new();
    let mut answers = Answers::Open;
    for r in &new.relationships {
        let t = store.relationships.get(r).ok_or_else(|| {
            anyhow!(
                "no relationship template `{r}` in {}",
                dir.join("relationships").display()
            )
        })?;
        for tool in &t.suggest.tools {
            if !tools.contains(tool) {
                tools.push(tool.clone());
            }
        }
        // Several templates: the narrower suggestion wins.
        if t.suggest.answers == Some(Answers::Files) {
            answers = Answers::Files;
        }
    }
    let probe = Persona {
        name: new.name.clone(),
        settings: Settings {
            display: new.display.clone(),
            relationship: Names(new.relationships.clone()),
            character: if prose.is_some() {
                None
            } else {
                new.character.clone()
            },
            // A proposal's voice is a name the owner reads in the Waiting
            // card, not checked here: voices live on the voice server
            // (#490), and `Store::problems`' message would hand the model
            // the store's path (review of #493, pass 5). A call to the
            // persona refuses an unknown voice by name.
            voice: if prose.is_some() {
                None
            } else {
                new.voice.clone()
            },
            voice_speed: None,
            groups: new.groups.clone(),
            model: None,
            tools: Tools::default(),
            safety: Safety::default(),
            files: FilesSettings::default(),
            memory: MemorySettings::default(),
            life: Life::default(),
        },
        state: State {
            status: Status::Approved,
            ..State::default()
        },
        identity: prose
            .map_or("## Core\nx\n", |(identity, _)| identity)
            .into(),
        // A proposal's motivation is checked as the owner's would be: an
        // unclosed `<!--` would silently cut the prompt (review of #493).
        motivation: prose.map_or("", |(_, motivation)| motivation).into(),
        notes: Vec::new(),
    };
    if let Some(broken) = store.problems(&probe, lib).into_iter().next() {
        bail!("`{}` {broken}", new.name);
    }

    let pdir = dir.join(&new.name);
    claim_dir(&pdir).map_err(|e| {
        if e.kind() == std::io::ErrorKind::AlreadyExists {
            anyhow!("a persona named `{}` already exists", new.name)
        } else {
            anyhow!("creating {}: {e}", pdir.display())
        }
    })?;
    for sub in ["files", "sessions", "candidates", "versions"] {
        claim_dir(&pdir.join(sub))?;
    }
    write_private(
        &pdir.join("persona.toml"),
        render_settings(&new, &tools, answers).as_bytes(),
    )?;
    match prose {
        Some((identity, motivation)) => {
            write_private(&pdir.join("identity.md"), identity.as_bytes())?;
            write_private(&pdir.join("motivation.md"), motivation.as_bytes())?;
        }
        None => {
            write_private(
                &pdir.join("identity.md"),
                identity_template(&new.display).as_bytes(),
            )?;
            write_private(
                &pdir.join("motivation.md"),
                motivation_template(&new.display).as_bytes(),
            )?;
        }
    }
    let at = now();
    let origin = new.origin;
    write_state(
        &pdir,
        &State {
            status: if origin == Origin::Owner {
                Status::Approved
            } else {
                Status::Candidate
            },
            origin,
            locked: new.locked,
            version: 0,
            digest: String::new(),
            created: at.clone(),
            updated: at,
            frame: None,
            proposed: None,
            image: ImageSettings::default(),
        },
    )?;
    let state = snapshot(dir, &new.name)?;
    if prose.is_some() {
        mark_proposed(dir, &new.name, state)?;
    }
    Store::load(dir)
        .get(&new.name)
        .cloned()
        .ok_or_else(|| anyhow!("`{}` was written but does not load", new.name))
}

/// Record that the files as they stand are a model's proposal, so a later
/// revision can tell whether the owner has edited them since.
fn mark_proposed(dir: &Path, name: &str, mut state: State) -> Result<()> {
    state.proposed = Some(state.digest.clone());
    write_state(&dir.join(name), &state)
}

/// What a model may stage as a persona (§4.4; the owner's rulings of
/// 2026-10-01): who it is and how it is named, linked and voiced. Never its
/// tools, files, memory, safety switches or lock — those are the owner's,
/// set after approval; there is no field here to carry them.
#[derive(Debug, Clone)]
pub struct Proposal {
    pub name: String,
    pub display: String,
    pub relationships: Vec<String>,
    /// An image-library character, approved or still a candidate.
    pub character: Option<String>,
    pub voice: Option<String>,
    /// `identity.md` as the model wrote it; needs a non-empty `## Core`.
    pub identity: String,
    pub motivation: String,
    /// From the proposing conversation's taint (`Origin::of_proposal`).
    /// Never `Owner`: a model's text is not the owner's.
    pub origin: Origin,
    /// Staged hidden behind the library lock. The harness sets it from the
    /// chat's mode — an incognito chat's proposals are locked (ruled
    /// 2026-10-01) — never from anything the model said.
    pub locked: bool,
}

/// Model-proposed personas waiting on the owner. A model that proposes in a
/// loop fills a list nobody reads; past this a new *name* is refused, as the
/// image library's `MAX_PENDING` refuses a candidate. It bounds names, not
/// writes: each revision that changes a waiting one takes a version, as an
/// owner's edit does.
pub const MAX_PENDING_PROPOSALS: usize = 20;

/// Whether [`propose`] made a candidate or rewrote one already waiting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Proposed {
    New,
    Revised,
}

/// Stage a model's persona as a candidate, or rewrite a candidate a model
/// already staged — revision until approval (ruled 2026-10-01). An approved
/// persona, or one the owner made, is never changed from here: the owner
/// edits those. Nothing staged reaches a chat until `approve`.
///
/// A revision keeps the browse lock if either the candidate or this
/// proposal is locked, and its origin is the less trusted of the two —
/// taint only rises, and a proposal never unhides what was hidden.
pub fn propose(dir: &Path, lib: &imagelib::Library, p: Proposal) -> Result<(Persona, Proposed)> {
    if p.origin == Origin::Owner {
        bail!("a proposal is a model's, never the owner's own");
    }
    validate_persona_name(&p.name)?;
    for (what, text, required) in [
        ("identity", &p.identity, true),
        ("motivation", &p.motivation, false),
    ] {
        if required && text.trim().is_empty() {
            bail!("a persona needs an identity: who they are, with a `## Core` section");
        }
        if text.len() as u64 > MAX_PROSE_BYTES {
            bail!("the {what} is capped at {} KB", MAX_PROSE_BYTES / 1024);
        }
        if let Some(c) = forbidden_control(text) {
            bail!("the {what} holds a control character ({c:?})");
        }
    }
    if let Some(c) = &p.character {
        if lib.get(imagelib::Kind::Character, c).is_none() {
            bail!(
                "there is no character `{c}` in the image library — propose one with \
                 image_library_propose first, or leave the character out"
            );
        }
    }
    let new = NewPersona {
        name: p.name.clone(),
        display: p.display.clone(),
        relationships: p.relationships.clone(),
        character: p.character.clone(),
        voice: p.voice.clone(),
        groups: Vec::new(),
        locked: p.locked,
        origin: p.origin,
    };
    // The starters first, as `create` lays them out: a store a proposal is
    // the first thing to touch still knows `friend`.
    ensure_layout(dir)?;
    let store = Store::load(dir);
    // Named here, without the store's path: the refusal goes back to a
    // model, which has no business reading where the owner's home is
    // (review of #493). `create_with`'s own check stays for the owner's doors.
    for r in &p.relationships {
        if !store.relationships.contains_key(r) {
            bail!("there is no relationship template `{r}`");
        }
    }
    // The voice is not looked up (voices live on the voice server), but it
    // is a name by this store's rule, checked before anything is written:
    // a control character in it would be written into persona.toml and
    // refused on the read back, leaving a half-made persona or a wrecked
    // revision (review of #496).
    if let Some(v) = &p.voice {
        validate_name(v).context("the voice")?;
    }
    let Some(existing) = store.get(&p.name).cloned() else {
        let waiting = store
            .personas
            .iter()
            .filter(|q| q.state.status == Status::Candidate && q.state.proposed.is_some())
            .count();
        if waiting >= MAX_PENDING_PROPOSALS {
            bail!(
                "{waiting} proposed personas are already waiting for the owner; nothing new \
                 until some are approved or rejected"
            );
        }
        let made = create_with(dir, lib, new, Some((&p.identity, &p.motivation)))?;
        return Ok((made, Proposed::New));
    };
    // From either kind of chat (the owner's ruling, 2026-10-01): an
    // ordinary chat may revise what an incognito room staged and the other
    // way round. The lock only rises — below — so a revision never unhides.
    if existing.state.status != Status::Candidate || existing.state.proposed.is_none() {
        bail!(
            "`{}` is already a persona, and a chat cannot change it. Propose under another name.",
            p.name
        );
    }
    // Edited by the owner since a model last wrote it: theirs now. A
    // revision rewrites persona.toml whole, which would undo their settings.
    let current = store.content_digest(&existing)?;
    if existing.state.proposed.as_deref() != Some(current.as_str()) {
        bail!(
            "`{}` has changed since it was proposed — the owner edited it, or a relationship \
             template it names — so it is the owner's now and a chat cannot change it; \
             propose under another name, or ask the owner",
            p.name
        );
    }
    // The same checks a new one gets, against the revised text.
    let mut new = new;
    if new.display.trim().is_empty() {
        new.display = new.name.clone();
    }
    if new.display.chars().count() > MAX_DISPLAY || new.display.chars().any(char::is_control) {
        bail!("a display name is one line of at most {MAX_DISPLAY} characters");
    }
    let mut tools: Vec<String> = Vec::new();
    let mut answers = Answers::Open;
    for r in &new.relationships {
        let t = store.relationships.get(r).ok_or_else(|| {
            anyhow!(
                "no relationship template `{r}` in {}",
                dir.join("relationships").display()
            )
        })?;
        for tool in &t.suggest.tools {
            if !tools.contains(tool) {
                tools.push(tool.clone());
            }
        }
        if t.suggest.answers == Some(Answers::Files) {
            answers = Answers::Files;
        }
    }
    let mut probe = existing.clone();
    probe.settings.display = new.display.clone();
    probe.settings.relationship = Names(new.relationships.clone());
    probe.settings.character = None;
    probe.settings.voice = None; // as `create_with`'s probe: a name, not checked here
    probe.state.status = Status::Approved;
    probe.identity = p.identity.clone();
    probe.motivation = p.motivation.clone();
    if let Some(broken) = store.problems(&probe, lib).into_iter().next() {
        bail!("`{}` {broken}", p.name);
    }
    let pdir = dir.join(&p.name);
    new.locked = p.locked || existing.state.locked;
    new.origin =
        if p.origin == Origin::ModelUntrusted || existing.state.origin == Origin::ModelUntrusted {
            Origin::ModelUntrusted
        } else {
            Origin::ModelClean
        };
    write_private(
        &pdir.join("persona.toml"),
        render_settings(&new, &tools, answers).as_bytes(),
    )?;
    write_private(&pdir.join("identity.md"), p.identity.as_bytes())?;
    write_private(&pdir.join("motivation.md"), p.motivation.as_bytes())?;
    let mut state = existing.state.clone();
    state.origin = new.origin;
    state.locked = new.locked;
    state.updated = now();
    write_state(&pdir, &state)?;
    let state = snapshot(dir, &p.name)?;
    mark_proposed(dir, &p.name, state)?;
    let revised = Store::load(dir)
        .get(&p.name)
        .cloned()
        .ok_or_else(|| anyhow!("`{}` was rewritten but does not load", p.name))?;
    Ok((revised, Proposed::Revised))
}

fn write_state(pdir: &Path, state: &State) -> Result<()> {
    let text = format!(
        "# Written by mecha: approval, the browse lock and the version.\n\
         # Your settings are in persona.toml.\n\n{}",
        toml::to_string_pretty(state)?
    );
    write_private(&pdir.join("state.toml"), text.as_bytes())
}

fn current(dir: &Path, name: &str) -> Result<(Store, Persona)> {
    let store = Store::load(dir);
    if let Some(p) = store.get(name).cloned() {
        return Ok((store, p));
    }
    if let Some(e) = store
        .errors
        .iter()
        .find(|e| e.path == store.persona_dir(name).join("persona.toml"))
    {
        bail!("persona `{name}` does not load: {}", e.why);
    }
    bail!("no persona named `{name}`")
}

/// One line of `versions/log.jsonl`: which digest each version number was.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VersionRecord {
    pub version: u32,
    pub digest: String,
    pub at: String,
}

/// Take a version of `name` if its files changed since the last one: the
/// files copied under `versions/<digest>/`, the number bumped, and a line
/// appended to `versions/log.jsonl`, so a chat pinned to a version can still
/// render the persona it started with (§8.1). Idempotent: unchanged files
/// return the state as it was.
pub fn snapshot(dir: &Path, name: &str) -> Result<State> {
    let (store, p) = current(dir, name)?;
    let files = store.version_files(&p)?;
    let digest = digest_of(&files);
    let mut state = p.state.clone();
    if state.digest == digest {
        return Ok(state);
    }
    let pdir = store.persona_dir(name);
    let versions = pdir.join("versions");
    private_dir(&versions)?;
    let target = versions.join(&digest);
    if !target.is_dir() {
        // Built aside and renamed in, so a half-written version never has
        // the digest's name.
        let tmp = versions.join(format!(".{}.tmp", uuid::Uuid::new_v4().simple()));
        let built = (|| -> Result<()> {
            for (file, text) in &files {
                let path = tmp.join(file);
                if let Some(parent) = path.parent() {
                    private_dir(parent)?;
                }
                write_new(&path, text)?;
            }
            std::fs::rename(&tmp, &target)?;
            Ok(())
        })();
        if let Err(e) = built {
            let _ = std::fs::remove_dir_all(&tmp);
            if !target.is_dir() {
                return Err(e).context("writing the version");
            }
        }
    }
    // The first version is 1 however the state arrived: made here, by hand,
    // or read back from a damaged file.
    state.version = if state.digest.is_empty() {
        1
    } else {
        state.version + 1
    };
    state.digest = digest.clone();
    state.updated = now();
    let record = VersionRecord {
        version: state.version,
        digest,
        at: state.updated.clone(),
    };
    {
        use std::io::Write;
        let mut options = std::fs::OpenOptions::new();
        options.create(true).append(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut log = options.open(versions.join("log.jsonl"))?;
        writeln!(log, "{}", serde_json::to_string(&record)?)?;
    }
    write_state(&pdir, &state)?;
    Ok(state)
}

/// The owner's approval of a persona made outside mecha or proposed by a
/// model. The CLI shows it first.
pub fn approve(dir: &Path, name: &str) -> Result<State> {
    let (store, p) = current(dir, name)?;
    if p.state.status == Status::Approved {
        bail!("`{name}` is already approved");
    }
    // Everything that can refuse runs before the approval is written, so a
    // refusal leaves the persona exactly as unapproved as it was.
    store
        .version_files(&p)
        .with_context(|| format!("`{name}` cannot be approved yet"))?;
    let mut state = p.state;
    state.status = Status::Approved;
    if state.created.is_empty() {
        state.created = now();
    }
    state.updated = now();
    write_state(&dir.join(name), &state)?;
    snapshot(dir, name)
}

/// [`approve`], only if the persona's files still hash to `digest` — what
/// the owner was shown. Checked here, at the write, so a revision landing
/// between the page's read and the tap is refused rather than approved
/// unread (the library's `approve_as_shown`, for the same reason).
pub fn approve_as_shown(dir: &Path, name: &str, digest: &str) -> Result<State> {
    let (store, p) = current(dir, name)?;
    let now = store
        .content_digest(&p)
        .with_context(|| format!("`{name}` cannot be approved yet"))?;
    if now != digest {
        bail!("`{name}` changed since it was shown — read it again before approving");
    }
    approve(dir, name)
}

/// Place the portrait in the persona's avatar, or `None` for the default.
/// State only: the owner's files and the version are untouched.
pub fn set_frame(dir: &Path, name: &str, frame: Option<Frame>) -> Result<State> {
    let frame = frame.map(Frame::checked).transpose()?;
    let (_, p) = current(dir, name)?;
    let mut state = p.state;
    state.frame = frame;
    state.updated = now();
    write_state(&dir.join(name), &state)?;
    Ok(state)
}

/// How this persona's touching scenes are drawn now, read from its
/// `state.toml` alone through the load's own door, so a host can read it
/// fresh each turn. Anything unreadable is one pass.
pub fn touching(dir: &Path, name: &str) -> Touching {
    if validate_name(name).is_err() {
        return Touching::Single;
    }
    read_prose(&dir.join(name).join("state.toml"))
        .and_then(|s| parse_toml::<State>(&s))
        .map(|s| s.image.touching)
        .unwrap_or_default()
}

/// How this persona's pictures are sampled now, read like [`touching`]:
/// anything unreadable is the reference setting.
pub fn tuning(dir: &Path, name: &str) -> crate::sampling::Tuning {
    if validate_name(name).is_err() {
        return crate::sampling::Tuning::default();
    }
    read_prose(&dir.join(name).join("state.toml"))
        .and_then(|s| parse_toml::<State>(&s))
        .map(|s| s.image.tuning)
        .unwrap_or_default()
}

/// How this persona's pictures are sampled, each field held to its range or
/// list. The owner's settings route is the one caller: no tool writes it.
pub fn set_tuning(dir: &Path, name: &str, tuning: crate::sampling::Tuning) -> Result<State> {
    let tuning = tuning.checked()?;
    let (_, p) = current(dir, name)?;
    let mut state = p.state;
    state.image.tuning = tuning;
    state.updated = now();
    write_state(&dir.join(name), &state)?;
    Ok(state)
}

/// This persona's picture LoRA list, read like [`tuning`]. A `state.toml`
/// that does not read is a damaged list, never an inherited one.
pub fn loras(dir: &Path, name: &str) -> crate::loras::Layer {
    if validate_name(name).is_err() {
        return crate::loras::Layer::Inherit;
    }
    let path = dir.join(name).join("state.toml");
    if !path.exists() {
        return crate::loras::Layer::Inherit;
    }
    read_prose(&path)
        .and_then(|s| parse_toml::<State>(&s))
        .map(|s| s.image.loras)
        .unwrap_or(crate::loras::Layer::Damaged(toml::Value::Boolean(false)))
}

/// This persona's picture LoRA list, already checked against the registry
/// by the caller (`loras::check_layer`). The owner's LoRA route is the one
/// caller: no tool writes it.
pub fn set_loras(dir: &Path, name: &str, layer: crate::loras::Layer) -> Result<State> {
    let (_, p) = current(dir, name)?;
    let mut state = p.state;
    state.image.loras = layer;
    state.updated = now();
    write_state(&dir.join(name), &state)?;
    Ok(state)
}

/// How this persona's touching scenes are drawn (IMAGE-DESIGN.md §15.1).
/// The owner's settings route is the one caller: no tool writes it.
pub fn set_touching(dir: &Path, name: &str, touching: Touching) -> Result<State> {
    let (_, p) = current(dir, name)?;
    let mut state = p.state;
    state.image.touching = touching;
    state.updated = now();
    write_state(&dir.join(name), &state)?;
    Ok(state)
}

/// Clear the frame of every persona drawn from `character`: its picture was
/// replaced, and a frame measured against the old one would crop the new one
/// wrong (review of #491 — a portrait changes under a stable name through
/// `imagelib update`, which a settings save never sees). The names cleared.
pub fn clear_frames_for(dir: &Path, character: &str) -> Result<Vec<String>> {
    let store = Store::load(dir);
    let mut cleared = Vec::new();
    for p in store.all() {
        if p.settings.character.as_deref() == Some(character) && p.state.frame.is_some() {
            set_frame(dir, &p.name, None)?;
            cleared.push(p.name.clone());
        }
    }
    Ok(cleared)
}

/// The browse filter, per persona.
pub fn set_locked(dir: &Path, name: &str, locked: bool) -> Result<State> {
    let (_, p) = current(dir, name)?;
    let mut state = p.state;
    state.locked = locked;
    state.updated = now();
    write_state(&dir.join(name), &state)?;
    Ok(state)
}

/// Add a relationship template — the owner's own, beside the starters (§5).
/// Held to what the loader will accept (a name, the size cap, no control
/// characters, front matter that parses), and made with an exclusive create,
/// so an existing template — a starter the owner edited included — is never
/// overwritten from here.
pub fn add_relationship(dir: &Path, name: &str, text: &str) -> Result<()> {
    validate_name(name)?;
    if text.trim().is_empty() {
        bail!("a relationship needs text: how someone in it behaves");
    }
    if text.len() as u64 > MAX_PROSE_BYTES {
        bail!(
            "a relationship template is capped at {} KB",
            MAX_PROSE_BYTES / 1024
        );
    }
    if let Some(c) = forbidden_control(text) {
        bail!(
            "the template would hold a control character (U+{:04X}); only newlines and tabs are allowed",
            c as u32
        );
    }
    front_matter(text).context("reading the template")?;
    ensure_layout(dir)?;
    if !write_new(&dir.join("relationships").join(format!("{name}.md")), text)? {
        bail!("a relationship named `{name}` already exists");
    }
    Ok(())
}

/// One of the files of a persona the owner writes — what a surface other
/// than `$EDITOR` (the web page) may edit, and nothing else.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OwnerFile {
    Settings,
    Identity,
    Motivation,
}

impl OwnerFile {
    pub fn file_name(self) -> &'static str {
        match self {
            OwnerFile::Settings => "persona.toml",
            OwnerFile::Identity => "identity.md",
            OwnerFile::Motivation => "motivation.md",
        }
    }
}

/// A save made against a file that changed since it was opened — an edit
/// made elsewhere. Typed, so a surface can tell it from bad input (a 409, not
/// a 400).
#[derive(Debug)]
pub struct StaleEdit(pub OwnerFile);

impl std::fmt::Display for StaleEdit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} changed since it was opened (an edit made elsewhere); open it again",
            self.0.file_name()
        )
    }
}

impl std::error::Error for StaleEdit {}

/// The relationship templates a new persona can name, read without writing:
/// the owner's templates on disk, and each shipped starter not yet offered,
/// which `create` copies in on first use. A starter the owner deleted stays
/// deleted — it is in the offered ledger — so it is not listed again.
pub fn relationship_choices(dir: &Path) -> Vec<(String, bool)> {
    let store = Store::load(dir);
    let offered: BTreeSet<String> = std::fs::read_to_string(dir.join("relationships").join(SEEDED))
        .map(|s| {
            s.lines()
                .map(str::trim)
                .filter(|l| !l.is_empty() && !l.starts_with('#'))
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let mut out: BTreeMap<String, bool> = store
        .relationships()
        .values()
        .map(|r| (r.name.clone(), r.starter))
        .collect();
    for (name, _) in STARTERS {
        if !offered.contains(name) {
            out.entry(name.to_string()).or_insert(true);
        }
    }
    out.into_iter().collect()
}

/// The names a settings form offers beside its fixed choices, read from the
/// stores where the form is built — the relationships a persona can name
/// ([`relationship_choices`]), the declared groups, the characters the
/// viewer may see, and the voices the TTS lists.
#[derive(Debug, Clone, Default)]
pub struct FormChoices {
    pub relationships: Vec<String>,
    pub groups: Vec<String>,
    pub characters: Vec<String>,
    pub voices: VoiceChoices,
}

/// The voices a call can speak in, as the voice worker listed them — or why
/// it could not be asked, which is not "none". The list is the worker's
/// rather than this crate's because a persona naming a voice the TTS does
/// not have is refused when a call starts (§11), so the form offers only
/// what that check will pass.
#[derive(Debug, Clone, Default)]
pub struct VoiceChoices {
    pub names: Vec<String>,
    pub unread: Option<String>,
}

/// Said on every switch the harness stores and does not read yet, so a form
/// never shows a toggle that silently does nothing.
const UNBUILT: &str = "Not built yet: saved now, used once it is.";

/// `persona.toml` as a form (`tomlform`): every key [`Settings`] reads
/// except `voice_speed`, a number the form has no field kind for (it is
/// edited as text), and the unbuilt `[life]` switches, each of which
/// joins when its step builds it, so its help text is true when it ships
/// (the `[life.decay]` knobs are numbers too). Edited in place — the
/// owner's comments stay — and saved through [`edit_settings`].
pub fn settings_form(c: &FormChoices) -> crate::tomlform::Form {
    use crate::tomlform::{Field, Form, Kind, Opt, Section};
    let text = |max, placeholder: &str| Kind::Text {
        max,
        optional: true,
        placeholder: Some(placeholder.to_string()),
        multiline: false,
    };
    Form {
        sections: vec![
            Section::new("Who they are")
                .field(
                    Field::new("display", "Name", text(MAX_DISPLAY, "the folder name"))
                        .help("How the persona is shown and addressed."),
                )
                .field(
                    Field::new(
                        "relationship",
                        "Relationship",
                        Kind::Chips {
                            options: Opt::names(&c.relationships),
                            free: false,
                        },
                    )
                    .help("Templates that shape how it relates to you."),
                )
                .field(
                    Field::new(
                        "groups",
                        "Groups",
                        Kind::Chips {
                            options: Opt::names(&c.groups),
                            free: false,
                        },
                    )
                    .help("Groups share what you tell them with every member."),
                )
                .field(Field::new(
                    "character",
                    "Portrait",
                    Kind::Choice {
                        options: Opt::names(&c.characters),
                        none: Some("No portrait".into()),
                    },
                ))
                // A voice the worker could not list is still shown when the
                // file names it (the page draws a value beside the options),
                // and an unchanged field is never sent, so an unreadable
                // list costs the choice, not the voice already set.
                .field(
                    Field::new(
                        "voice",
                        "Voice",
                        Kind::Choice {
                            options: Opt::names(&c.voices.names),
                            none: Some("Default voice".into()),
                        },
                    )
                    .help(match &c.voices.unread {
                        // Honest — the worker really has none — but it reads
                        // like a misconfigured voices directory, so say it.
                        None if c.voices.names.is_empty() => {
                            "The voice worker lists no voices.".to_string()
                        }
                        None => "How it sounds on a call. Each one plays in Library → Voices."
                            .to_string(),
                        Some(why) => format!(
                            "The voice list could not be read ({why}), so none can be \
                             picked now; a voice already set is kept."
                        ),
                    }),
                ),
            Section::new("Model and tools")
                // Read by nothing yet: persona chats follow the model the
                // chat's chip (and every other surface) has picked.
                .field(
                    Field::new("model", "Model", text(128, "the model the chip picks"))
                        .help("Not built yet: saved now; chats use the model picked in the chat.")
                        .unbuilt(),
                )
                .field(
                    Field::new(
                        "tools.allow",
                        "Tools",
                        Kind::Chips {
                            options: Vec::new(),
                            free: true,
                        },
                    )
                    .help(
                        "A tool a persona may never have, or one that could send \
                         somewhere the model names, is refused when a chat starts.",
                    ),
                )
                .field(Field::new(
                    "files.answers",
                    "Answers from",
                    Kind::Choice {
                        options: vec![
                            Opt::new("open", "Files and tools"),
                            Opt::new("files", "Files only")
                                .help("Tools that read the web are withheld."),
                        ],
                        none: None,
                    },
                )),
            Section::new("Safety")
                .help("On by default. Turning one off affects this persona only.")
                .field(Field::toggle("safety.disclosure", "Disclosure").help(
                    "The persona is told the chat is marked as an AI, so it need not say so.",
                ))
                .field(Field::toggle("safety.crisis", "Crisis check").help(
                    "A message that suggests risk of self-harm pauses the persona \
                     and shows crisis resources.",
                ))
                .field(
                    Field::toggle("safety.reanchor", "Re-anchor")
                        .help("Every few turns, and after a gap, it is reminded who it is."),
                )
                .field(
                    Field::toggle("safety.dose", "Time spent")
                        .help("Counts turns per day and late at night, shown on the persona."),
                ),
            // Written nightly and recalled at a chat's start (§9.6, §9.7);
            // self-update is not built yet, and is marked so on its own.
            Section::new("Memory")
                .help("Remembered from its chats each night, and brought into the next chat.")
                .field(Field::toggle("memory.episodic", "Past conversations"))
                .field(Field::toggle("memory.semantic", "Facts it learns"))
                .field(Field::new(
                    "memory.user_facts",
                    "Facts about you",
                    Kind::Choice {
                        options: vec![
                            Opt::new("shared", "Shared"),
                            Opt::new("own", "Its own"),
                            Opt::new("off", "None"),
                        ],
                        none: None,
                    },
                ))
                .field(Field::toggle("memory.about_me", "About-me notes"))
                .field(
                    Field::toggle("memory.self_update", "Self-update")
                        .help(format!(
                            "{UNBUILT} Sections of its identity evolve; never Core or a fixed one."
                        ))
                        .unbuilt(),
                )
                .field(
                    Field::new(
                        "memory.fixed",
                        "Fixed sections",
                        Kind::Chips {
                            options: Vec::new(),
                            free: true,
                        },
                    )
                    .help(UNBUILT)
                    .unbuilt(),
                ),
            // PERSONA-LIFE-DESIGN.md §3.1: her kind of week (the cell)
            // lives in routine.toml, so it is picked on the Week tab, not
            // here.
            Section::new("Life")
                .help(
                    "A life of their own between your chats, every part off until you turn it on.",
                )
                .field(Field::toggle("life.world", "Their days").help(
                    "Days drawn from their routine and time-use diaries; what they are doing now \
                     comes into each chat. Pick their kind of week on the Week tab.",
                ))
                .field(Field::toggle("life.people", "Their people").help(
                    "The people in their life, written on the People tab, come into each chat \
                     beside who they are.",
                ))
                .field(Field::toggle("life.events", "Their events").help(
                    "What happened in their day, how they feel and the weather come into \
                     each chat; the Week tab shows them either way. Needs Their days.",
                ))
                .field(
                    Field::new(
                        "life.place",
                        "Where they live",
                        Kind::Text {
                            max: MAX_PLACE,
                            optional: true,
                            placeholder: Some("Springfield, Illinois".into()),
                            multiline: false,
                        },
                    )
                    .help(
                        "A town and its state or country for their weather. The name is \
                         looked up with Open-Meteo; the Week tab shows the place it found.",
                    ),
                ),
        ],
    }
}

/// A form's values for this `persona.toml`, read through [`Settings`] so a
/// key the file leaves out shows its default.
pub fn settings_values(
    form: &crate::tomlform::Form,
    text: &str,
) -> Result<serde_json::Map<String, serde_json::Value>> {
    let settings: Settings = parse_toml(text)?;
    Ok(crate::tomlform::values(
        form,
        &serde_json::to_value(settings)?,
    ))
}

/// Apply a form's changes to `persona.toml` in place and save it through
/// [`write_owner_file`] — the same size, control-character, stale-`base`
/// and must-still-load checks a text save gets. A starter relationship
/// named for the first time is copied in first, as `create` does.
pub fn edit_settings(
    dir: &Path,
    name: &str,
    form: &crate::tomlform::Form,
    changes: &serde_json::Map<String, serde_json::Value>,
    base: &str,
) -> Result<State> {
    let text = read_owner_file(dir, name, OwnerFile::Settings)?;
    let edited = crate::tomlform::apply(form, &text, changes)?;
    // Before the write, not after: `write_owner_file` refuses a persona that
    // names a template not on disk, so a starter must be copied in first. A
    // refused save leaves it seeded — idempotent, and what `create` does.
    if changes.contains_key("relationship") {
        seed_starters(dir)?;
    }
    write_owner_file(dir, name, OwnerFile::Settings, &edited, Some(base))
}

/// Is this line a root-table `key = …` assignment? Line-based on purpose,
/// so a file that no longer parses is redacted all the same: every line
/// before the first `[table]` header whose key is `key`, bare or quoted. A
/// `# character = …` comment is not one.
fn is_key_line(line: &str, key: &str) -> bool {
    let t = line.trim_start();
    let rest = t
        .strip_prefix(key)
        .or_else(|| t.strip_prefix(&format!("\"{key}\"")))
        .or_else(|| t.strip_prefix(&format!("'{key}'")));
    matches!(rest, Some(rest) if rest.trim_start().starts_with('='))
}

/// The root-table lines of a TOML text, by index: those before the first
/// `[table]` or `[[array]]` header.
fn root_lines(text: &str) -> usize {
    text.lines()
        .position(|l| l.trim_start().starts_with('['))
        .unwrap_or(usize::MAX)
}

/// The lines, first and last inclusive, that a root `key = …` spans:
/// from its key to the end of its value, however many lines that is (a
/// `"""` string), read with `toml_edit`'s span-keeping parser. A text that
/// does not parse falls back to the line, and every line after it while a
/// multi-line string it opened is still open — never to less (review of
/// #430: a line-based cut left the rest of a multi-line value served).
fn key_lines(text: &str, key: &str) -> Option<(usize, usize)> {
    let line_of = |at: usize| text[..at.min(text.len())].matches('\n').count();
    if let Ok(doc) = toml_edit::Document::parse(text) {
        let spanned = doc
            .as_table()
            .get_key_value(key)
            .and_then(|(k, v)| Some((k.span()?.start, v.span()?.end)));
        match spanned {
            Some((start, end)) => return Some((line_of(start), line_of(end.saturating_sub(1)))),
            None if doc.as_table().get(key).is_none() => return None,
            None => {}
        }
    }
    let root = root_lines(text);
    let lines: Vec<&str> = text.lines().collect();
    let first = (0..lines.len().min(root)).find(|&i| is_key_line(lines[i], key))?;
    let opens = ["\"\"\"", "'''"]
        .into_iter()
        .find(|q| lines[first].matches(q).count() % 2 == 1);
    let last = match opens {
        Some(q) => (first + 1..lines.len())
            .find(|&i| lines[i].contains(q))
            .unwrap_or(lines.len() - 1),
        None => first,
    };
    Some((first, last))
}

/// A line index at or near `want` where a root `key = value` can go in
/// `text`: never inside a value that spans lines (a multi-line array or
/// string the owner reformatted on the page), and never past the first table
/// header. A text that does not parse takes line 0, before anything (review
/// of #430: the disk's line number, spliced into the client's text, could
/// land mid-value and break the save or cut the link).
fn root_boundary(text: &str, want: usize) -> usize {
    let Ok(doc) = toml_edit::Document::parse(text) else {
        return 0;
    };
    let line_of = |at: usize| text[..at.min(text.len())].matches('\n').count();
    let mut first_table = usize::MAX;
    let mut spans = Vec::new();
    for (name, item) in doc.as_table().iter() {
        let Some(span) = item.span() else { continue };
        if item.is_value() {
            let start = doc
                .as_table()
                .key(name)
                .and_then(|k| k.span())
                .map_or(span.start, |k| k.start);
            spans.push((line_of(start), line_of(span.end.saturating_sub(1))));
        } else {
            first_table = first_table.min(line_of(span.start));
        }
    }
    let mut at = want.min(first_table);
    while let Some(&(_, end)) = spans.iter().find(|(start, end)| *start < at && at <= *end) {
        at = end + 1;
    }
    at.min(first_table)
}

/// `persona.toml` as a locked page may see it: without the assignments to
/// `keys` — `character` when the persona's portrait is a locked library
/// character (owner ruling, 2026-09-30 — the link is hidden, never cut),
/// `voice` when it speaks in a locked voice (2026-10-15). Everything else is
/// the file as written.
pub fn hide_keys(keys: &[&str], text: &str) -> String {
    let mut text = text.to_string();
    for key in keys {
        let Some((first, last)) = key_lines(&text, key) else {
            continue;
        };
        let mut out: String = text
            .lines()
            .enumerate()
            .filter(|(i, _)| !(first..=last).contains(i))
            .map(|(_, l)| format!("{l}\n"))
            .collect();
        if !text.ends_with('\n') {
            out.pop();
        }
        text = out;
    }
    text
}

/// A save from a page that was shown [`hide_keys`]'s text: each hidden
/// assignment put back **as it is in `disk`** — its spelling, every line of
/// it and any comment on it — at its old line number, kept inside the root
/// table (review of #430: a fresh bare `character = …` lost the owner's
/// comment). Unless the owner wrote that key of their own, which stands.
pub fn restore_keys(keys: &[&str], text: &str, disk: &str) -> String {
    // In the order they stand on disk, so each goes back at its own line
    // number with the ones above it already in place — whatever order
    // `keys` names them in (review of #701).
    let mut spans: Vec<(usize, usize)> = keys
        .iter()
        .filter(|key| key_lines(text, key).is_none())
        .filter_map(|key| key_lines(disk, key))
        .collect();
    spans.sort_unstable();
    let mut text = text.to_string();
    for (first, last) in spans {
        let hidden: Vec<&str> = disk.lines().skip(first).take(last - first + 1).collect();
        let mut lines: Vec<&str> = text.lines().collect();
        let at = root_boundary(&text, first).min(lines.len());
        lines.splice(at..at, hidden);
        let mut out = lines.join("\n");
        if text.ends_with('\n') || text.is_empty() {
            out.push('\n');
        }
        text = out;
    }
    text
}

/// The sections a Markdown owner file must keep: `## Core` in identity.md
/// is who they are at heart, and the re-anchor reads it.
pub fn fixed_sections(file: OwnerFile) -> &'static [&'static str] {
    match file {
        OwnerFile::Identity => &["Core"],
        OwnerFile::Motivation | OwnerFile::Settings => &[],
    }
}

/// Save a Markdown owner file from its form (`mdform`): written in the
/// canonical layout and saved through [`write_owner_file`], with every check
/// a text save gets.
pub fn edit_markdown(
    dir: &Path,
    name: &str,
    file: OwnerFile,
    doc: &crate::mdform::Doc,
    base: &str,
) -> Result<State> {
    if file == OwnerFile::Settings {
        bail!("persona.toml is not Markdown");
    }
    let text = crate::mdform::join(doc, fixed_sections(file))?;
    write_owner_file(dir, name, file, &text, Some(base))
}

/// A text's digest, as a page holds it to say which version of a file it
/// opened.
pub fn text_digest(text: &str) -> String {
    sha2::Sha256::digest(text.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// A persona's owner file as it stands (a missing motivation is empty).
pub fn read_owner_file(dir: &Path, name: &str, file: OwnerFile) -> Result<String> {
    validate_persona_name(name)?;
    let path = dir.join(name).join(file.file_name());
    if !dir.join(name).join("persona.toml").is_file() {
        bail!("no persona named `{name}`");
    }
    if file == OwnerFile::Motivation && !path.exists() {
        return Ok(String::new());
    }
    read_prose(&path)
}

/// Save the owner's text for one file **verbatim** — the text the owner
/// wrote, comments and all, never a re-serialisation, so an edit from the
/// page keeps the rule that code never rewrites an owner file (§4.4).
///
/// Refused, with the file left as it was: text over the size cap or holding
/// a control character; a `base` that is not the digest of the file as it
/// stands (an edit made elsewhere since the page opened it — neither side
/// silently overwrites the other); and a save after which the persona would
/// not load or could not be versioned (a misspelt key, a relationship that
/// is not there). Otherwise a version is taken, and new chats use it.
pub fn write_owner_file(
    dir: &Path,
    name: &str,
    file: OwnerFile,
    text: &str,
    base: Option<&str>,
) -> Result<State> {
    validate_persona_name(name)?;
    let pdir = dir.join(name);
    if !pdir.join("persona.toml").is_file() {
        bail!("no persona named `{name}`");
    }
    if text.len() as u64 > MAX_PROSE_BYTES {
        bail!(
            "{} is capped at {} KB",
            file.file_name(),
            MAX_PROSE_BYTES / 1024
        );
    }
    if let Some(c) = forbidden_control(text) {
        bail!(
            "{} would hold a control character (U+{:04X}); only newlines and tabs are allowed",
            file.file_name(),
            c as u32
        );
    }
    let path = pdir.join(file.file_name());
    let old = if path.exists() {
        Some(read_prose(&path)?)
    } else {
        None
    };
    // The portrait the stored frame was measured against: a settings save
    // that changes it leaves that frame describing a picture that is gone.
    // (A picture replaced under the same name is `clear_frames_for`'s.)
    let portrait_before = (file == OwnerFile::Settings)
        .then(|| {
            Store::load(dir)
                .get(name)
                .map(|p| p.settings.character.clone())
        })
        .flatten();
    if let Some(base) = base {
        if text_digest(old.as_deref().unwrap_or("")) != base {
            return Err(StaleEdit(file).into());
        }
    }
    write_private(&path, text.as_bytes())?;
    let restore = |why: anyhow::Error| -> anyhow::Error {
        let put_back = match &old {
            Some(old) => write_private(&path, old.as_bytes()),
            None => std::fs::remove_file(&path).map_err(Into::into),
        };
        match put_back {
            Ok(()) => why,
            Err(e) => why.context(format!(
                "and the previous {} could not be put back: {e:#}",
                file.file_name()
            )),
        }
    };
    // The same door every reader uses, so what is saved is what loads.
    let store = Store::load(dir);
    if store.get(name).is_none() {
        let why = store
            .errors()
            .iter()
            .find(|e| e.path == pdir.join("persona.toml"))
            .map(|e| e.why.clone())
            .unwrap_or_else(|| "it did not load".into());
        return Err(restore(anyhow!("not saved: {why}")));
    }
    let state = snapshot(dir, name).map_err(|e| restore(e.context("not saved")))?;
    // A new portrait starts unframed: the old picture's crop would draw the
    // new one off-centre, and Cancel on the page's framing sheet would leave
    // it so (review of #491). The edit has landed by now, so a failure here
    // is the framing's alone — reported as a failed save, the page would
    // hold a stale base and the owner's next save would read as a conflict.
    // A hand edit outside mecha does not pass through here.
    let after = store.get(name).map(|p| p.settings.character.clone());
    if let Some(before) = portrait_before {
        if after.is_some_and(|a| a != before) && state.frame.is_some() {
            match set_frame(dir, name, None) {
                Ok(cleared) => return Ok(cleared),
                Err(e) => tracing::warn!("`{name}`'s old framing was not cleared: {e:#}"),
            }
        }
    }
    Ok(state)
}

/// Remove a persona — its whole folder, chats and memory included, moved
/// aside under `removed/`, not deleted.
pub fn remove(dir: &Path, name: &str) -> Result<PathBuf> {
    validate_persona_name(name)?;
    let pdir = dir.join(name);
    if !pdir.join("persona.toml").is_file() {
        bail!("no persona named `{name}`");
    }
    let removed = dir.join("removed");
    private_dir(&removed)?;
    let stamp = chrono::Utc::now().format("%Y%m%dT%H%M%SZ");
    // The stamp alone is per second: remove, recreate and remove again in
    // one second must not collide with the first.
    let unique = &uuid::Uuid::new_v4().simple().to_string()[..8];
    let to = removed.join(format!("{name}-{stamp}-{unique}"));
    std::fs::rename(&pdir, &to)?;
    Ok(to)
}

/// Fixtures shared by this module's tests and `agent`'s.
#[cfg(test)]
mod tests_support {
    use super::*;

    pub fn scratch() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("mecha-persona-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Whether `text` holds a calendar date in any of the shapes a stamp could
    /// leak as: `2026-09-30`, `9/30`, `30th`, or a month beside a day number.
    pub fn names_a_date(text: &str) -> bool {
        const MONTHS: [&str; 12] = [
            "January",
            "February",
            "March",
            "April",
            "May",
            "June",
            "July",
            "August",
            "September",
            "October",
            "November",
            "December",
        ];
        let digit = |c: Option<char>| c.is_some_and(|c| c.is_ascii_digit());
        let words: Vec<&str> = text.split_whitespace().collect();
        words.iter().enumerate().any(|(i, w)| {
            let bare = w.trim_matches(|c: char| !c.is_alphanumeric());
            let mut c = bare.chars();
            let iso = bare.len() >= 8
                && digit(c.next())
                && bare.contains('-')
                && digit(bare.chars().last());
            let slashed =
                bare.contains('/') && digit(bare.chars().next()) && digit(bare.chars().last());
            let ordinal = ["st", "nd", "rd", "th"].iter().any(|s| {
                bare.strip_suffix(s)
                    .is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
            });
            let month_day = MONTHS.iter().any(|m| bare.ends_with(m))
                && words.get(i + 1).is_some_and(|next| {
                    let n = next.trim_matches(|c: char| !c.is_alphanumeric());
                    n.len() <= 2 && !n.is_empty() && n.chars().all(|c| c.is_ascii_digit())
                });
            iso || slashed || ordinal || month_day
        })
    }

    pub fn no_lib() -> imagelib::Library {
        imagelib::Library::load(&std::env::temp_dir().join("mecha-persona-no-such-lib")).0
    }

    pub fn new(name: &str) -> NewPersona {
        NewPersona {
            name: name.into(),
            origin: Origin::Owner,
            ..NewPersona::default()
        }
    }

    pub fn fill_core(dir: &Path, name: &str) {
        let path = dir.join(name).join("identity.md");
        let text = std::fs::read_to_string(&path).unwrap().replace(
            "## Core\n",
            "## Core\nA marine ecologist who distrusts easy answers.\n",
        );
        std::fs::write(path, text).unwrap();
    }
}

#[cfg(test)]
mod tests {
    use super::tests_support::*;
    use super::*;

    #[test]
    fn create_lays_out_the_store_and_takes_version_one() {
        let dir = scratch();
        let p = create(&dir, &no_lib(), new("mara")).unwrap();
        for sub in ["files", "sessions", "candidates", "versions"] {
            assert!(dir.join("mara").join(sub).is_dir(), "{sub}");
        }
        for sub in ["files", "groups", "relationships", "scenarios"] {
            assert!(dir.join(sub).is_dir(), "{sub}");
        }
        // Not `voices/` since 2026-10-01: a persona names a library voice.
        assert!(!dir.join("voices").exists());
        assert!(dir.join("about-me.md").is_file());
        assert_eq!(p.state.status, Status::Approved);
        assert_eq!(p.state.origin, Origin::Owner);
        assert_eq!(p.state.version, 1);
        assert!(dir.join("mara/versions").join(&p.state.digest).is_dir());
        assert_eq!(p.display(), "mara");
        // A fresh identity has an empty Core, and says so.
        let store = Store::load(&dir);
        let problems = store.problems(store.get("mara").unwrap(), &no_lib());
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(problems[0].contains("Core"), "{problems:?}");
        fill_core(&dir, "mara");
        let store = Store::load(&dir);
        assert!(store
            .problems(store.get("mara").unwrap(), &no_lib())
            .is_empty());
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn life_profile_problems_name_a_missing_person_and_a_bad_file() {
        use super::network::{self, NewPerson, When};
        let dir = scratch();
        create(&dir, &no_lib(), new("mara")).unwrap();
        fill_core(&dir, "mara");
        let pdir = dir.join("mara");
        network::add_person(
            &pdir,
            &no_lib(),
            &NewPerson {
                name: "Ines".into(),
                aliases: vec!["Theo".into()],
                role: None,
                description: None,
                character: None,
                tie: None,
                label: None,
                layer: None,
                since: When::UNKNOWN,
            },
        )
        .unwrap();
        std::fs::write(
            pdir.join(life::FILE),
            "[[household]]\nperson = \"Theo\"\nrelation = \"housemate\"\n\
             [[household]]\nperson = \"Cal\"\nrelation = \"family\"\n",
        )
        .unwrap();
        let store = Store::load(&dir);
        let problems = store
            .problems(store.get("mara").unwrap(), &no_lib())
            .join("\n");
        assert!(problems.contains("Cal"), "{problems}");
        assert!(!problems.contains("Theo"), "{problems}");

        std::fs::write(pdir.join(life::FILE), "never = [\"juggling\"]\n").unwrap();
        let store = Store::load(&dir);
        let problems = store
            .problems(store.get("mara").unwrap(), &no_lib())
            .join("\n");
        assert!(problems.contains("life.toml does not load"), "{problems}");
        assert!(problems.contains("juggling"), "{problems}");
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn the_rendered_settings_read_back_as_the_defaults() {
        let dir = scratch();
        let p = create(&dir, &no_lib(), new("priya")).unwrap();
        assert_eq!(p.settings.safety, Safety::default());
        assert_eq!(p.settings.memory, MemorySettings::default());
        assert_eq!(p.settings.files.answers, Answers::Open);
        assert!(p.notes.is_empty(), "{:?}", p.notes);
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn a_persona_can_never_be_named_for_a_store_folder() {
        for name in RESERVED {
            assert!(validate_persona_name(name).is_err(), "{name}");
        }
        let dir = scratch();
        assert!(create(&dir, &no_lib(), new("files")).is_err());
        // A persona planted in one by hand is a load error, not a persona.
        std::fs::create_dir_all(dir.join("voices")).unwrap();
        std::fs::write(dir.join("voices/persona.toml"), "").unwrap();
        std::fs::write(dir.join("voices/identity.md"), "## Core\nx\n").unwrap();
        let store = Store::load(&dir);
        assert!(store.get("voices").is_none());
        assert!(store.errors().iter().any(|e| e.why.contains("reserved")));
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn names_are_checked() {
        for bad in [
            "",
            "Mara",
            "-x",
            "_x",
            "a/b",
            "a.b",
            &"x".repeat(MAX_NAME + 1),
        ] {
            assert!(validate_name(bad).is_err(), "{bad:?}");
        }
        for good in ["mara", "devils_advocate", "mara-2"] {
            validate_name(good).unwrap();
        }
    }

    #[test]
    fn two_creations_of_one_name_cannot_both_succeed() {
        let dir = scratch();
        create(&dir, &no_lib(), new("ada")).unwrap();
        let again = create(&dir, &no_lib(), new("ada")).unwrap_err();
        assert!(format!("{again}").contains("already exists"), "{again}");
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn an_unknown_key_fails_the_load_by_name() {
        let dir = scratch();
        create(&dir, &no_lib(), new("mara")).unwrap();
        let path = dir.join("mara/persona.toml");
        let text = std::fs::read_to_string(&path).unwrap();
        std::fs::write(&path, text.replace("crisis     = true", "crsis = false")).unwrap();
        let store = Store::load(&dir);
        assert!(store.get("mara").is_none());
        assert!(
            store.errors().iter().any(|e| e.why.contains("crsis")),
            "{:?}",
            store.errors()
        );
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn an_unknown_value_narrows_and_says_so() {
        let dir = scratch();
        create(&dir, &no_lib(), new("mara")).unwrap();
        let path = dir.join("mara/persona.toml");
        let text = std::fs::read_to_string(&path).unwrap();
        std::fs::write(
            &path,
            text.replace("answers = \"open\"", "answers = \"opne\"")
                .replace("user_facts  = \"shared\"", "user_facts = \"everyone\""),
        )
        .unwrap();
        let store = Store::load(&dir);
        let p = store.get("mara").unwrap();
        assert_eq!(p.settings.files.answers, Answers::Files);
        assert_eq!(p.settings.memory.user_facts, UserFacts::Off);
        assert_eq!(p.notes.len(), 2, "{:?}", p.notes);
        assert!(p.notes[0].contains("opne"));
        std::fs::remove_dir_all(dir).ok();
    }

    /// Load `mara` with her `[life]` table replaced by `life` (and `edit`
    /// applied to the rest), as the store would: the persona, or every load
    /// error joined.
    fn load_life(life: &str, edit: &dyn Fn(String) -> String) -> Result<Persona, String> {
        let dir = scratch();
        create(&dir, &no_lib(), new("mara")).unwrap();
        let path = dir.join("mara/persona.toml");
        let text = std::fs::read_to_string(&path).unwrap();
        let (before, _) = text
            .split_once("\n[life]")
            .expect("the starter writes [life]");
        std::fs::write(&path, format!("{}\n{life}", edit(before.to_string()))).unwrap();
        let store = Store::load(&dir);
        let out = match store.get("mara") {
            Some(p) => Ok(p.clone()),
            None => Err(store
                .errors()
                .iter()
                .map(|e| e.why.clone())
                .collect::<Vec<_>>()
                .join("; ")),
        };
        std::fs::remove_dir_all(dir).ok();
        out
    }

    #[test]
    fn a_new_persona_writes_every_life_switch_off_and_loads_as_before() {
        let dir = scratch();
        create(&dir, &no_lib(), new("mara")).unwrap();
        let text = std::fs::read_to_string(dir.join("mara/persona.toml")).unwrap();
        let p = Store::load(&dir).get("mara").unwrap().clone();
        assert_eq!(p.settings.life, Life::default());
        assert!(p.notes.is_empty(), "{:?}", p.notes);
        // Every switch is written out, so the owner reads what is off.
        let written: toml::Table = toml::from_str(&text).unwrap();
        let written = written["life"].as_table().unwrap();
        let typed = serde_json::to_value(Life::default()).unwrap();
        for key in typed
            .as_object()
            .unwrap()
            .keys()
            .filter(|k| !["decay", "place"].contains(&k.as_str()))
        {
            assert!(written.contains_key(key), "the starter leaves out `{key}`");
        }
        assert!(text.contains("# place   = \"Springfield, Illinois\""));
        std::fs::remove_dir_all(dir).ok();
        // A file written before `[life]` existed has every part off.
        assert_eq!(
            load_life("", &|t| t).unwrap().settings.life,
            Life::default()
        );
    }

    #[test]
    fn an_unknown_intensity_narrows_to_capped_and_says_so() {
        let p = load_life("[life]\nintensity = \"fulll\"\n", &|t| t).unwrap();
        assert_eq!(p.settings.life.intensity, Intensity::Capped);
        assert_eq!(p.notes.len(), 1, "{:?}", p.notes);
        assert!(
            p.notes[0].contains("[life] intensity = \"fulll\""),
            "{:?}",
            p.notes
        );
        let p = load_life("[life]\nintensity = \"full\"\n", &|t| t).unwrap();
        assert_eq!(p.settings.life.intensity, Intensity::Full);
        assert!(p.notes.is_empty(), "{:?}", p.notes);
    }

    #[test]
    fn a_life_part_without_what_it_needs_fails_the_load_naming_both() {
        for (part, need) in [
            ("events", "world"),
            ("news", "world"),
            ("camera", "world"),
            ("feed", "camera"),
            ("proactive", "world"),
            ("remember_articles", "news"),
            ("name_search_filter", "my_people"),
        ] {
            let why = load_life(&format!("[life]\n{part} = true\n"), &|t| t).unwrap_err();
            assert!(
                why.contains(&format!("[life] {part} needs [life] {need} = true")),
                "{part}: {why}"
            );
        }
        // Never satisfied quietly: with what it needs written, it loads,
        // and nothing else was turned on.
        let p = load_life("[life]\nworld = true\ncamera = true\nfeed = true\n", &|t| t).unwrap();
        let life = &p.settings.life;
        assert!(life.world && life.camera && life.feed);
        assert!(!life.people && !life.events && !life.news && !life.proactive);
    }

    #[test]
    fn a_life_place_is_one_short_line() {
        let p = load_life("[life]\nplace = \"Springfield, Illinois\"\n", &|t| t).unwrap();
        assert_eq!(
            p.settings.life.place.as_deref(),
            Some("Springfield, Illinois")
        );
        let too_long = "x".repeat(MAX_PLACE + 1);
        for place in ["", ", Illinois", "Springfield\nIllinois", too_long.as_str()] {
            let why = load_life(&format!("[life]\nplace = {:?}\n", place), &|t| t).unwrap_err();
            assert!(why.contains("[life] place"), "{why}");
        }
    }

    #[test]
    fn their_people_need_no_days() {
        let p = load_life("[life]\npeople = true\n", &|t| t).unwrap();
        assert!(p.settings.life.people && !p.settings.life.world);
    }

    #[test]
    fn my_people_needs_facts_about_the_owner_not_a_world() {
        let p = load_life("[life]\nmy_people = true\n", &|t| t).unwrap();
        assert!(p.settings.life.my_people && !p.settings.life.world);
        let why = load_life("[life]\nmy_people = true\n", &|t| {
            t.replace("user_facts  = \"shared\"", "user_facts  = \"off\"")
        })
        .unwrap_err();
        assert!(
            why.contains("[life] my_people needs [memory] user_facts"),
            "{why}"
        );
    }

    #[test]
    fn a_decay_value_out_of_range_is_refused_by_name_never_clamped() {
        for (line, key) in [
            ("event_half_life_days = -1.0", "event_half_life_days"),
            ("arc_half_life_days = 0.0", "arc_half_life_days"),
            ("event_half_life_days = nan", "event_half_life_days"),
            ("retell_boost = 0.5", "retell_boost"),
            ("world_prune_below = 1.5", "world_prune_below"),
            ("world_prune_below = -0.1", "world_prune_below"),
        ] {
            let why = load_life(&format!("[life.decay]\n{line}\n"), &|t| t).unwrap_err();
            assert!(
                why.contains(&format!("[life.decay] {key} =")) && why.contains("out of range"),
                "{line}: {why}"
            );
        }
        let p = load_life(
            "[life.decay]\nevent_half_life_days = 2.5\nworld_prune_below = 0\n",
            &|t| t,
        )
        .unwrap();
        let decay = p.settings.life.decay;
        assert_eq!(decay.event_half_life_days, 2.5);
        assert_eq!(decay.world_prune_below, 0.0);
        assert_eq!(
            decay.arc_half_life_days,
            Decay::default().arc_half_life_days
        );
        // An unknown knob is an unknown key, as anywhere else in the file.
        let why = load_life("[life.decay]\nhalf_life = 3.0\n", &|t| t).unwrap_err();
        assert!(why.contains("half_life"), "{why}");
    }

    #[test]
    fn a_file_naming_a_retired_switch_still_loads_and_says_it_is_read_by_nothing() {
        let dir = scratch();
        create(&dir, &no_lib(), new("mara")).unwrap();
        let path = dir.join("mara/persona.toml");
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(
            !text.contains("breaks") && !text.contains("farewell"),
            "{text}"
        );
        // As every persona.toml written before 2026-10-01 has it.
        std::fs::write(
            &path,
            text.replace(
                "dose       = true\n",
                "dose       = true\nbreaks     = false\nfarewell   = true\n",
            ),
        )
        .unwrap();
        let store = Store::load(&dir);
        assert!(store.errors().is_empty(), "{:?}", store.errors());
        let p = store.get("mara").unwrap();
        assert_eq!(
            p.settings.safety,
            Safety {
                breaks: Some(false),
                farewell: Some(true),
                ..Safety::default()
            }
        );
        assert!(p.settings.safety.switched_off().is_empty());
        assert_eq!(p.notes.len(), 2, "{:?}", p.notes);
        assert!(p.notes[0].starts_with("[safety] breaks is read by nothing"));
        assert!(p.notes[1].contains("farewell check was dropped"));
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn a_hand_made_persona_is_unapproved_until_approved() {
        let dir = scratch();
        ensure_layout(&dir).unwrap();
        std::fs::create_dir_all(dir.join("ada")).unwrap();
        std::fs::write(dir.join("ada/persona.toml"), "display = \"Ada\"\n").unwrap();
        std::fs::write(dir.join("ada/identity.md"), "## Core\nA patient.\n").unwrap();
        let store = Store::load(&dir);
        let p = store.get("ada").unwrap();
        assert_eq!(p.state.status, Status::Candidate);
        assert_eq!(p.state.origin, Origin::ModelUntrusted);
        assert!(p.notes.iter().any(|n| n.contains("state.toml")));
        assert!(store.problems(p, &no_lib())[0].contains("not approved"));
        let state = approve(&dir, "ada").unwrap();
        assert_eq!((state.status, state.version), (Status::Approved, 1));
        // Provenance is not laundered by approval.
        assert_eq!(state.origin, Origin::ModelUntrusted);
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn links_are_resolved_and_broken_ones_named() {
        let dir = scratch();
        create(&dir, &no_lib(), new("mara")).unwrap();
        fill_core(&dir, "mara");
        let path = dir.join("mara/persona.toml");
        let text = std::fs::read_to_string(&path).unwrap();
        let text = text
            .replace("display      = \"mara\"", "display = \"Mara\"\nrelationship = [\"colleague\", \"rival\"]\ncharacter = \"mara\"\nvoice = \"ada\"\nvoice_speed = 3.0")
            .replace("groups       = []", "groups = [\"work\"]")
            .replace("fixed       = []", "fixed = [\"Background\", \"Hobbies\"]");
        std::fs::write(&path, text).unwrap();
        let store = Store::load(&dir);
        let p = store.get("mara").unwrap();
        let problems = store.problems(p, &no_lib()).join("\n");
        for needle in [
            "`rival`",
            "character `mara`",
            "voice_speed 3",
            "group `work`",
            "`Hobbies`",
        ] {
            assert!(problems.contains(needle), "{needle} in:\n{problems}");
        }
        assert!(!problems.contains("`colleague`"), "{problems}");
        assert!(!problems.contains("`Background`"), "{problems}");
        // Declared and in range, the links resolve. The voice itself is the
        // TTS server's to know: a call checks it, the store cannot.
        add_group(&dir, "work", "the kelp project").unwrap();
        let text = std::fs::read_to_string(&path)
            .unwrap()
            .replace("voice_speed = 3.0", "voice_speed = 1.1");
        std::fs::write(&path, text).unwrap();
        let store = Store::load(&dir);
        let problems = store
            .problems(store.get("mara").unwrap(), &no_lib())
            .join("\n");
        assert!(!problems.contains("group"), "{problems}");
        assert!(!problems.contains("voice"), "{problems}");
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn create_refuses_a_broken_link() {
        let dir = scratch();
        let mut n = new("mara");
        n.relationships = vec!["rival".into()];
        assert!(format!("{}", create(&dir, &no_lib(), n).unwrap_err()).contains("rival"));
        let mut n = new("mara");
        n.groups = vec!["work".into()];
        assert!(format!("{}", create(&dir, &no_lib(), n).unwrap_err()).contains("work"));
        assert!(!dir.join("mara").exists());
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn a_template_suggests_once_and_the_narrower_answer_wins() {
        let dir = scratch();
        let mut n = new("priya");
        n.relationships = vec!["colleague".into(), "teacher".into()];
        let p = create(&dir, &no_lib(), n).unwrap();
        assert_eq!(p.settings.tools.allow, vec!["web_search".to_string()]);
        assert_eq!(p.settings.files.answers, Answers::Files);
        assert_eq!(
            p.settings.relationship.0,
            vec!["colleague".to_string(), "teacher".to_string()]
        );
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn starters_are_offered_once_and_never_overwritten() {
        let dir = scratch();
        let first = seed_starters(&dir).unwrap();
        assert_eq!(first.len(), STARTERS.len());
        let rel = dir.join("relationships");
        std::fs::write(rel.join("friend.md"), "# Mine now\n").unwrap();
        std::fs::remove_file(rel.join("coach.md")).unwrap();
        assert!(seed_starters(&dir).unwrap().is_empty());
        assert_eq!(
            std::fs::read_to_string(rel.join("friend.md")).unwrap(),
            "# Mine now\n"
        );
        assert!(
            !rel.join("coach.md").exists(),
            "a deleted starter came back"
        );
        let seeded = std::fs::read_to_string(rel.join(SEEDED)).unwrap();
        assert_eq!(seeded.matches('#').count(), 1, "{seeded}");
        // An upgrade shipping a starter not yet offered adds just that one.
        let seeded = std::fs::read_to_string(rel.join(SEEDED)).unwrap();
        std::fs::write(rel.join(SEEDED), seeded.replace("romantic\n", "")).unwrap();
        std::fs::remove_file(rel.join("romantic.md")).unwrap();
        assert_eq!(seed_starters(&dir).unwrap(), vec!["romantic".to_string()]);
        let store = Store::load(&dir);
        assert!(store.relationships()["romantic"].starter);
        assert!(!store.relationships()["friend"].starter);
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn every_starter_loads_and_keeps_the_shipped_wording_rules() {
        // §15: no shipped starter uses a licensed-profession or treatment
        // word; "clinical" appears only in the not-a-substitute notice.
        let avoid = [
            "therapist",
            "therapy",
            "counselor",
            "counsellor",
            "psycholog",
            "psychiatr",
            "doctor",
            "dr.",
            "licensed",
            "treat",
            "diagnos",
            "prevent",
            "mental health",
            "confidential",
        ];
        for (name, text) in STARTERS {
            validate_name(name).unwrap();
            let (_, body) = front_matter(text).unwrap_or_else(|e| panic!("{name}: {e:#}"));
            assert!(body.contains("# "), "{name}");
            let lower = text
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .to_lowercase();
            for word in avoid {
                assert!(!lower.contains(word), "{name} uses `{word}`");
            }
            let clinical = lower.matches("clinical").count();
            let notice = lower.matches("substitute for clinical care").count();
            assert_eq!(
                clinical, notice,
                "{name} uses `clinical` outside the notice"
            );
        }
        for name in ["reflective", "coach"] {
            let text = STARTERS.iter().find(|(n, _)| *n == name).unwrap().1;
            let (prompt, _) = strip_comments(text);
            let prompt = prompt.split_whitespace().collect::<Vec<_>>().join(" ");
            assert!(
                prompt.contains("not a substitute for clinical care"),
                "{name} must carry the notice outside a comment"
            );
        }
    }

    #[test]
    fn a_version_is_taken_only_when_something_changed() {
        let dir = scratch();
        let mut n = new("mara");
        n.relationships = vec!["colleague".into()];
        let v1 = create(&dir, &no_lib(), n).unwrap().state;
        assert_eq!(snapshot(&dir, "mara").unwrap(), v1);
        fill_core(&dir, "mara");
        let v2 = snapshot(&dir, "mara").unwrap();
        assert_eq!(v2.version, 2);
        assert_ne!(v2.digest, v1.digest);
        // The template is part of what a chat renders, so it is part of the
        // version, and the snapshot carries it.
        std::fs::write(
            dir.join("relationships/colleague.md"),
            "# Colleague\nBrisk.\n",
        )
        .unwrap();
        let v3 = snapshot(&dir, "mara").unwrap();
        assert_eq!(v3.version, 3);
        let snap = dir.join("mara/versions").join(&v3.digest);
        assert_eq!(
            std::fs::read_to_string(snap.join("relationships/colleague.md")).unwrap(),
            "# Colleague\nBrisk.\n"
        );
        assert!(snap.join("identity.md").is_file());
        let log = std::fs::read_to_string(dir.join("mara/versions/log.jsonl")).unwrap();
        let records: Vec<VersionRecord> = log
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(
            records.iter().map(|r| r.version).collect::<Vec<_>>(),
            vec![1, 2, 3]
        );
        assert_eq!(records[2].digest, v3.digest);
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn locking_hides_while_browsing_and_changes_nothing_else() {
        let dir = scratch();
        create(&dir, &no_lib(), new("mara")).unwrap();
        create(&dir, &no_lib(), new("priya")).unwrap();
        let before = Store::load(&dir).get("mara").unwrap().state.clone();
        let locked = set_locked(&dir, "mara", true).unwrap();
        assert!(locked.locked);
        assert_eq!(
            (locked.version, &locked.digest, locked.status),
            (before.version, &before.digest, before.status)
        );
        let store = Store::load(&dir);
        let names = |unlocked| {
            store
                .visible(unlocked)
                .map(|p| p.name.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(names(false), vec!["priya".to_string()]);
        assert_eq!(names(true), vec!["mara".to_string(), "priya".to_string()]);
        std::fs::remove_dir_all(dir).ok();
    }

    /// The touching-scenes switch round-trips through `state.toml` under
    /// `[image]`, an unknown value reads as one pass, a damaged table costs
    /// nothing else in the file, and the default writes no table.
    #[test]
    fn the_touching_switch_is_stored_and_read_leniently() {
        let dir = scratch();
        create(&dir, &no_lib(), new("mara")).unwrap();
        let state = set_touching(&dir, "mara", Touching::Precise).unwrap();
        assert_eq!(state.image.touching, Touching::Precise);
        let (_, p) = current(&dir, "mara").unwrap();
        assert_eq!(p.state.image.touching, Touching::Precise);
        let file = dir.join("mara").join("state.toml");
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(
            text.contains("[image]") && text.contains("touching = \"precise\""),
            "{text}"
        );
        // An unknown value, and a damaged table, read as one pass and keep
        // the rest of the state.
        for bad in [
            "[image]\ntouching = \"sideways\"\n",
            "[image]\ntouching = 5\n",
        ] {
            let kept = text.split("[image]").next().unwrap().to_string();
            std::fs::write(&file, format!("{kept}{bad}")).unwrap();
            let (_, p) = current(&dir, "mara").unwrap();
            assert_eq!(p.state.image.touching, Touching::Single, "{bad}");
            assert_eq!(
                p.state.status, state.status,
                "the rest of the state survives"
            );
        }
        set_touching(&dir, "mara", Touching::Single).unwrap();
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(
            !text.contains("[image]"),
            "the default writes no table: {text}"
        );
    }

    /// The picture settings share `[image]` with the touching switch: each
    /// round-trips, a bad line costs that line and never the switch beside
    /// it, the door refuses a value out of range, and the defaults write no
    /// table.
    #[test]
    fn the_picture_settings_are_stored_beside_the_switch() {
        use crate::sampling::Tuning;
        let dir = scratch();
        create(&dir, &no_lib(), new("mara")).unwrap();
        set_touching(&dir, "mara", Touching::Precise).unwrap();
        let guided = Tuning {
            cfg: Some(3.0),
            steps: Some(30),
            sampler: Some("res_multistep".into()),
            scheduler: Some("beta".into()),
            negative: Some(true),
            ..Tuning::default()
        };
        set_tuning(&dir, "mara", guided.clone()).unwrap();
        assert_eq!(tuning(&dir, "mara"), guided);
        assert_eq!(
            touching(&dir, "mara"),
            Touching::Precise,
            "the switch is kept"
        );
        assert!(set_tuning(
            &dir,
            "mara",
            Tuning {
                cfg: Some(9.0),
                ..Tuning::default()
            }
        )
        .is_err());
        assert_eq!(
            tuning(&dir, "mara"),
            guided,
            "a refused change writes nothing"
        );
        // A damaged line costs that line: the switch and the rest survive.
        let file = dir.join("mara").join("state.toml");
        let text = std::fs::read_to_string(&file).unwrap();
        std::fs::write(&file, text.replace("steps = 30", "steps = \"lots\"")).unwrap();
        let read = tuning(&dir, "mara");
        assert_eq!(read.steps, None);
        assert_eq!(read.sampler.as_deref(), Some("res_multistep"));
        assert_eq!(touching(&dir, "mara"), Touching::Precise);
        // Back to the defaults with the switch off: no table at all.
        set_tuning(&dir, "mara", Tuning::default()).unwrap();
        set_touching(&dir, "mara", Touching::Single).unwrap();
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(!text.contains("[image]"), "{text}");
        assert_eq!(tuning(&dir, "mara").model, None, "unset: the chat's");
        std::fs::remove_dir_all(dir).ok();
    }

    /// The LoRA list sits beside the tuning and is written by its own
    /// route alone: a cfg save keeps an explicit empty list explicit (it
    /// must not become inherit), and a damaged list survives a save as it
    /// was and reads as damaged, never as inherit (LORA-DESIGN.md §4).
    #[test]
    fn a_settings_save_keeps_the_lora_list_as_it_was() {
        use crate::loras::Layer;
        use crate::sampling::Tuning;
        let dir = scratch();
        create(&dir, &no_lib(), new("mara")).unwrap();
        assert_eq!(loras(&dir, "mara"), Layer::Inherit);
        set_loras(&dir, "mara", Layer::Set(vec![])).unwrap();
        let guided = Tuning {
            cfg: Some(3.0),
            ..Tuning::default()
        };
        set_tuning(&dir, "mara", guided.clone()).unwrap();
        assert_eq!(loras(&dir, "mara"), Layer::Set(vec![]), "none stays none");
        set_tuning(&dir, "mara", Tuning::default()).unwrap();
        assert_eq!(loras(&dir, "mara"), Layer::Set(vec![]));
        set_loras(&dir, "mara", Layer::Set(vec!["paint".into()])).unwrap();
        set_touching(&dir, "mara", Touching::Precise).unwrap();
        assert_eq!(loras(&dir, "mara"), Layer::Set(vec!["paint".into()]));
        assert_eq!(tuning(&dir, "mara"), Tuning::default());
        // A list that does not read is damaged, and a save writes it back.
        let file = dir.join("mara").join("state.toml");
        let text = std::fs::read_to_string(&file).unwrap();
        std::fs::write(&file, text.replace("loras = [\"paint\"]", "loras = 7")).unwrap();
        assert!(matches!(loras(&dir, "mara"), Layer::Damaged(_)));
        set_tuning(&dir, "mara", guided).unwrap();
        assert!(matches!(loras(&dir, "mara"), Layer::Damaged(_)));
        assert!(std::fs::read_to_string(&file)
            .unwrap()
            .contains("loras = 7"));
        set_loras(&dir, "mara", Layer::Inherit).unwrap();
        assert_eq!(loras(&dir, "mara"), Layer::Inherit);
        std::fs::remove_dir_all(dir).ok();
    }

    /// A frame belongs to the picture it was measured against: a settings
    /// save that changes the character clears it, and one that does not
    /// keeps it (review of #491).
    #[test]
    fn a_new_portrait_starts_unframed() {
        let dir = scratch();
        create(&dir, &no_lib(), new("mara")).unwrap();
        let frame = Frame {
            x: 0.8,
            y: 0.1,
            zoom: 3.0,
        };
        set_frame(&dir, "mara", Some(frame)).unwrap();
        let path = dir.join("mara/persona.toml");
        let text = std::fs::read_to_string(&path).unwrap();
        let line = text
            .lines()
            .find(|l| l.trim_start().starts_with("# character"))
            .expect("the template's character line")
            .to_string();
        // An edit that leaves the character alone keeps the frame.
        let kept = text.replace("display      = \"mara\"", "display      = \"Mara\"");
        let state = write_owner_file(&dir, "mara", OwnerFile::Settings, &kept, None).unwrap();
        assert_eq!(state.frame, Some(frame));
        // A new character clears it.
        let changed = kept.replace(&line, "character = \"maya\"");
        let state = write_owner_file(&dir, "mara", OwnerFile::Settings, &changed, None).unwrap();
        assert_eq!(state.frame, None);
        assert_eq!(Store::load(&dir).get("mara").unwrap().state.frame, None);
        // And an identity save never touches it.
        set_frame(&dir, "mara", Some(frame)).unwrap();
        let id = std::fs::read_to_string(dir.join("mara/identity.md")).unwrap();
        let state =
            write_owner_file(&dir, "mara", OwnerFile::Identity, &format!("{id}\n"), None).unwrap();
        assert_eq!(state.frame, Some(frame));
        std::fs::remove_dir_all(dir).ok();
    }

    /// A model's persona (§4.4, rulings of 2026-10-01): staged as a
    /// candidate with its own prose, revisable until approved, never an
    /// owner's or an approved persona, and its lock and taint only rise.
    #[test]
    fn a_proposal_is_a_candidate_revised_until_approved_and_never_more() {
        let dir = scratch();
        let lib_dir = dir.join("imagelib");
        let mut png = Vec::new();
        image::RgbImage::new(4, 4)
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        imagelib::create(
            &lib_dir,
            imagelib::NewEntry {
                kind: imagelib::Kind::Character,
                name: "wren".into(),
                text: "short, freckled, a wool cap".into(),
                portrait: Some(png),
                source_seed: None,
                origin: Origin::ModelClean,
                locked: false,
            },
        )
        .unwrap();
        let lib = imagelib::Library::load(&lib_dir).0;
        let store = dir.join("p");
        let proposal = |identity: &str| Proposal {
            name: "wren".into(),
            display: "Wren".into(),
            relationships: Vec::new(),
            character: Some("wren".into()),
            voice: None,
            identity: identity.into(),
            motivation: "Wants the survey finished before the storms.\n".into(),
            origin: Origin::ModelClean,
            locked: false,
        };
        let core = "## Core\nA field botanist, dry and exact.\n";

        // New: a candidate, the model's prose verbatim, linked to a library
        // character the owner has not approved yet.
        let (made, how) = propose(&store, &lib, proposal(core)).unwrap();
        assert_eq!(how, Proposed::New);
        assert_eq!(made.state.status, Status::Candidate);
        assert_eq!(made.state.origin, Origin::ModelClean);
        assert!(!made.state.locked);
        assert_eq!(made.identity, core);
        assert_eq!(made.settings.character.as_deref(), Some("wren"));
        assert!(made.motivation.contains("storms"));

        // No `## Core`, a missing character, an owner's origin: refused.
        let mut bad = proposal("Just vibes.\n");
        bad.name = "other".into();
        assert!(format!("{:#}", propose(&store, &lib, bad).unwrap_err()).contains("Core"));
        let mut bad = proposal(core);
        bad.name = "other".into();
        bad.character = Some("nobody".into());
        assert!(format!("{:#}", propose(&store, &lib, bad).unwrap_err())
            .contains("image_library_propose"));
        let mut bad = proposal(core);
        bad.name = "other".into();
        bad.origin = Origin::Owner;
        assert!(propose(&store, &lib, bad).is_err());
        assert!(
            Store::load(&store).get("other").is_none(),
            "nothing half-made"
        );

        // Revised: new text, a new version, still a candidate. An untrusted
        // revision leaves it untrusted, and a later clean one cannot take
        // that back.
        let before = Store::load(&store).get("wren").unwrap().state.clone();
        let mut r = proposal("## Core\nA field botanist, sharper now.\n");
        r.origin = Origin::ModelUntrusted;
        let (revised, how) = propose(&store, &lib, r).unwrap();
        assert_eq!(how, Proposed::Revised);
        assert!(revised.identity.contains("sharper"));
        assert_eq!(revised.state.status, Status::Candidate);
        assert!(revised.state.version > before.version);
        assert_eq!(revised.state.origin, Origin::ModelUntrusted);
        let (again, _) = propose(&store, &lib, proposal(core)).unwrap();
        assert_eq!(
            again.state.origin,
            Origin::ModelUntrusted,
            "taint only rises"
        );

        // From either kind of chat (the owner's ruling): an incognito run
        // may revise a visible proposal, which it then hides, and a visible
        // run may revise a locked one, which stays hidden — never unhidden.
        let mut hide = proposal("## Core\nA field botanist, from the room.\n");
        hide.locked = true;
        let (hidden, how) = propose(&store, &lib, hide).unwrap();
        assert_eq!(how, Proposed::Revised);
        assert!(hidden.state.locked && hidden.identity.contains("room"));
        let (still, _) = propose(&store, &lib, proposal(core)).unwrap();
        assert!(still.state.locked, "a revision never unhides");
        assert_eq!(still.identity, core);

        // An unknown template is named without the store's path.
        let mut bad = proposal(core);
        bad.name = "other".into();
        bad.relationships = vec!["nemesis".into()];
        let refused = format!("{:#}", propose(&store, &lib, bad).unwrap_err());
        assert!(
            refused.contains("nemesis") && !refused.contains(&*store.to_string_lossy()),
            "{refused}"
        );
        // A voice is a name the owner reads before approving, not checked
        // against a store the model could learn the path of: proposed as
        // given, and nothing refused carries the path.
        let mut voiced = proposal(core);
        voiced.name = "other".into();
        voiced.voice = Some("gravel".into());
        let (p, _) = propose(&store, &lib, voiced).unwrap();
        assert_eq!(p.settings.voice.as_deref(), Some("gravel"));
        // But it is a name: one that could repaint a terminal is refused
        // before anything is written, new or revised.
        for name in ["fresh", "other"] {
            let mut bad = proposal(core);
            bad.name = name.into();
            bad.voice = Some("x\u{1b}[2J".into());
            assert!(propose(&store, &lib, bad).is_err(), "{name}");
        }
        assert!(
            Store::load(&store).get("fresh").is_none(),
            "nothing half-made"
        );
        assert_eq!(
            Store::load(&store)
                .get("other")
                .unwrap()
                .settings
                .voice
                .as_deref(),
            Some("gravel"),
            "a waiting proposal is not wrecked"
        );

        // Edited by the owner while it waits: theirs, and a revision would
        // undo their edit, so it is refused and the edit stands.
        let path = store.join("wren/persona.toml");
        let toml_text = std::fs::read_to_string(&path).unwrap();
        std::fs::write(&path, format!("{toml_text}\n# the owner's note\n")).unwrap();
        let refused = propose(&store, &lib, proposal("## Core\nOverwritten.\n")).unwrap_err();
        assert!(
            format!("{refused:#}").contains("the owner's now"),
            "{refused:#}"
        );
        assert!(std::fs::read_to_string(&path)
            .unwrap()
            .contains("the owner's note"));
        std::fs::write(&path, &toml_text).unwrap();

        // Approved as shown, and only as shown: a digest from before the
        // last revision is refused and leaves it waiting.
        let shown = Store::load(&store)
            .content_digest(Store::load(&store).get("wren").unwrap())
            .unwrap();
        // The "sharper" revision's digest: shown once, since rewritten.
        let stale = revised.state.digest.clone();
        assert_ne!(stale, shown);
        assert!(approve_as_shown(&store, "wren", &stale).is_err());
        assert_eq!(
            Store::load(&store).get("wren").unwrap().state.status,
            Status::Candidate
        );

        // Approved: never touched from a chat again.
        imagelib::approve(&lib_dir, imagelib::Kind::Character, "wren").unwrap();
        approve_as_shown(&store, "wren", &shown).unwrap();
        let after = Store::load(&store).get("wren").unwrap().clone();
        let refused = propose(&store, &lib, proposal("## Core\nRewritten.\n")).unwrap_err();
        assert!(
            format!("{refused:#}").contains("cannot change"),
            "{refused:#}"
        );
        let unchanged = Store::load(&store).get("wren").unwrap().clone();
        assert_eq!(
            (unchanged.identity, unchanged.state),
            (after.identity, after.state)
        );

        // An owner's persona, even unapproved, is not a model's to revise.
        let mut n = new("ivy");
        n.origin = Origin::Owner;
        create(&store, &lib, n).unwrap();
        let mut r = proposal(core);
        r.name = "ivy".into();
        r.character = None;
        assert!(propose(&store, &lib, r).is_err());
        std::fs::remove_dir_all(dir).ok();
    }

    /// A character's picture replaced under its name: the personas drawn
    /// from it start unframed, and nobody else's frame moves.
    #[test]
    fn a_replaced_picture_unframes_the_personas_drawn_from_it() {
        let dir = scratch();
        let frame = Frame {
            x: 0.2,
            y: 0.4,
            zoom: 2.0,
        };
        for (name, character) in [("mara", "maya"), ("ada", "john")] {
            create(&dir, &no_lib(), new(name)).unwrap();
            let path = dir.join(name).join("persona.toml");
            let text = std::fs::read_to_string(&path).unwrap();
            let line = text
                .lines()
                .find(|l| l.trim_start().starts_with("# character"))
                .unwrap()
                .to_string();
            std::fs::write(
                &path,
                text.replace(&line, &format!("character = \"{character}\"")),
            )
            .unwrap();
            set_frame(&dir, name, Some(frame)).unwrap();
        }
        assert_eq!(
            clear_frames_for(&dir, "maya").unwrap(),
            vec!["mara".to_string()]
        );
        let store = Store::load(&dir);
        assert_eq!(store.get("mara").unwrap().state.frame, None);
        assert_eq!(store.get("ada").unwrap().state.frame, Some(frame));
        assert!(
            clear_frames_for(&dir, "maya").unwrap().is_empty(),
            "nothing left to clear"
        );
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn a_frame_is_state_only_checked_and_a_bad_one_costs_only_itself() {
        let dir = scratch();
        create(&dir, &no_lib(), new("mara")).unwrap();
        let before = Store::load(&dir).get("mara").unwrap().state.clone();
        assert_eq!(before.frame, None);
        let frame = Frame {
            x: 0.5,
            y: 0.3,
            zoom: 1.6,
        };
        let set = set_frame(&dir, "mara", Some(frame)).unwrap();
        assert_eq!(set.frame, Some(frame));
        // Display only: no new version, nothing approved or unapproved.
        assert_eq!(
            (set.version, &set.digest, set.status),
            (before.version, &before.digest, before.status)
        );
        assert_eq!(
            Store::load(&dir).get("mara").unwrap().state.frame,
            Some(frame)
        );
        for bad in [
            Frame { x: 1.5, ..frame },
            Frame { y: -0.1, ..frame },
            Frame { zoom: 0.5, ..frame },
            Frame {
                zoom: MAX_FRAME_ZOOM + 1.0,
                ..frame
            },
            Frame {
                x: f32::NAN,
                ..frame
            },
        ] {
            assert!(set_frame(&dir, "mara", Some(bad)).is_err(), "{bad:?}");
        }
        assert_eq!(set_frame(&dir, "mara", None).unwrap().frame, None);
        // A hand-edited frame out of range, or not a frame at all, loads as
        // none — the persona itself still loads, approved as it was.
        let path = dir.join("mara/state.toml");
        let text = std::fs::read_to_string(&path).unwrap();
        for line in [
            "frame = { x = 3.0, y = 0.5, zoom = 1.0 }",
            "frame = \"top\"",
        ] {
            std::fs::write(&path, format!("{text}{line}\n")).unwrap();
            let p = Store::load(&dir).get("mara").unwrap().clone();
            assert_eq!(p.state.frame, None, "{line}");
            assert_eq!(p.state.status, before.status, "{line}");
        }
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn a_persona_reads_only_its_files_roots() {
        let dir = scratch();
        add_group(&dir, "work", "").unwrap();
        let mut n = new("mara");
        n.groups = vec!["work".into()];
        create(&dir, &no_lib(), n).unwrap();
        // `play` joined by hand edit but never declared: no access from it.
        let path = dir.join("mara/persona.toml");
        let text = std::fs::read_to_string(&path).unwrap();
        std::fs::write(&path, text.replace("[\"work\"]", "[\"work\", \"play\"]")).unwrap();
        let store = Store::load(&dir);
        let roots = store.files_roots(store.get("mara").unwrap());
        assert_eq!(
            roots,
            vec![
                dir.join("mara/files"),
                dir.join("groups/work/files"),
                dir.join("files"),
            ]
        );
        for root in &roots {
            assert!(root.is_dir(), "{}", root.display());
            assert!(!dir.join("mara/sessions").starts_with(root));
        }
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn prose_that_could_repaint_a_terminal_does_not_load() {
        let dir = scratch();
        create(&dir, &no_lib(), new("mara")).unwrap();
        create(&dir, &no_lib(), new("priya")).unwrap();
        std::fs::write(dir.join("mara/identity.md"), "## Core\nDry.\x1b[2J\tok\n").unwrap();
        let toml = dir.join("priya/persona.toml");
        let text = std::fs::read_to_string(&toml).unwrap();
        std::fs::write(&toml, text.replace("\"priya\"", "\"pri\\u001bya\"")).unwrap();
        let store = Store::load(&dir);
        assert!(store.get("mara").is_none());
        assert!(store.get("priya").is_none());
        let why: Vec<&str> = store.errors().iter().map(|e| e.why.as_str()).collect();
        assert!(why.iter().any(|w| w.contains("U+001B")), "{why:?}");
        assert!(why.iter().any(|w| w.contains("a value holds")), "{why:?}");
        // Every string field, not just `display`, and a bare carriage return.
        for (field, value) in [
            ("# voice      = \"ada\"", "voice = \"x\\u001b[2J\""),
            ("allow = []", "allow = [\"web\\u0007\"]"),
            ("# model      = \"local\"", "model = \"a\\rb\""),
        ] {
            create(&dir, &no_lib(), new("ada")).unwrap();
            let toml = dir.join("ada/persona.toml");
            let text = std::fs::read_to_string(&toml).unwrap();
            assert!(text.contains(field), "{field}");
            std::fs::write(&toml, text.replace(field, value)).unwrap();
            let store = Store::load(&dir);
            assert!(store.get("ada").is_none(), "{value} loaded");
            remove(&dir, "ada").unwrap();
        }
        std::fs::write(dir.join("mara/identity.md"), "## Core\nDry.\rWet.\n").unwrap();
        assert!(Store::load(&dir).get("mara").is_none(), "a bare CR loaded");
        std::fs::write(
            dir.join("groups.toml"),
            "[work]\ndescription = \"\\u001b[31m\"\n",
        )
        .unwrap();
        assert!(Store::load(&dir).groups().is_empty());
        // state.toml goes through the same door, and fails closed.
        std::fs::write(dir.join("mara/identity.md"), "## Core\nDry.\n").unwrap();
        let state = dir.join("mara/state.toml");
        let text = std::fs::read_to_string(&state).unwrap();
        std::fs::write(&state, text.replace("created = \"", "created = \"\\u001b")).unwrap();
        let p = Store::load(&dir).get("mara").cloned().unwrap();
        assert_eq!(p.state.status, Status::Candidate);
        assert!(
            p.notes.iter().any(|n| n.contains("state.toml")),
            "{:?}",
            p.notes
        );
        std::fs::write(&state, text).unwrap();
        // Tabs are Markdown, not an attack.
        std::fs::write(dir.join("mara/identity.md"), "## Core\n\tDry.\r\n").unwrap();
        assert!(Store::load(&dir).get("mara").is_some());
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn a_door_that_forgets_the_origin_makes_a_candidate() {
        let dir = scratch();
        let p = create(
            &dir,
            &no_lib(),
            NewPersona {
                name: "ada".into(),
                ..NewPersona::default()
            },
        )
        .unwrap();
        assert_eq!(p.state.status, Status::Candidate);
        assert_eq!(p.state.origin, Origin::ModelUntrusted);
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn an_approval_that_cannot_version_writes_nothing() {
        let dir = scratch();
        ensure_layout(&dir).unwrap();
        std::fs::create_dir_all(dir.join("ada")).unwrap();
        std::fs::write(dir.join("ada/persona.toml"), "relationship = \"rival\"\n").unwrap();
        std::fs::write(dir.join("ada/identity.md"), "## Core\nA patient.\n").unwrap();
        let refused = approve(&dir, "ada").unwrap_err();
        assert!(format!("{refused:#}").contains("rival"), "{refused:#}");
        assert!(!dir.join("ada/state.toml").exists());
        assert_eq!(
            Store::load(&dir).get("ada").unwrap().state.status,
            Status::Candidate
        );
        std::fs::remove_dir_all(dir).ok();
    }

    /// §3.2's boundary is an absence — no reader of the assistant's
    /// sessions looks under `personas/` — which is the shape that stops being
    /// true silently. So: a real transcript in a persona's `sessions/`, the
    /// real readers run over the real layout, and a control proving the same
    /// readers *would* take that transcript if they were pointed at it.
    #[test]
    fn no_session_reader_sees_a_persona_transcript() {
        use crate::runlog::{Corpus, Scan};
        use crate::session::{split_admitted, Session, SessionKind, SessionMeta};
        let home = scratch();
        let meta = |id: &str, kind| SessionMeta {
            id: id.into(),
            created_at: chrono::Utc::now(),
            provider: "local".into(),
            model: "m".into(),
            workspace: home.clone(),
            title: None,
            kind,
        };
        let sessions = home.join("sessions");
        Session::create(
            &sessions,
            meta("20260929T000000-assist01", Some(SessionKind::Web)),
        )
        .unwrap();
        let dir = home.join("personas");
        create(&dir, &no_lib(), new("mara")).unwrap();
        let persona_sessions = Store::load(&dir).sessions_dir("mara");
        // The worst case: a kind every default reader admits.
        Session::create(&persona_sessions, meta("20260929T000001-persona1", None)).unwrap();

        let ids = |d: &Path| -> Vec<String> {
            Session::list(d)
                .unwrap()
                .into_iter()
                .map(|(m, _)| m.id)
                .collect()
        };
        let admitted = |d: &Path| -> Vec<String> {
            split_admitted(Session::list(d).unwrap())
                .0
                .into_iter()
                .map(|(m, _)| m.id)
                .collect()
        };
        let scan = Scan {
            include_tests: true,
            ..Scan::default()
        };
        let read = |d: &Path| Corpus::scan(d, &scan).unwrap().sessions_read;

        // What the assistant's readers see: its own session, never Mara's.
        assert_eq!(ids(&sessions), vec!["20260929T000000-assist01".to_string()]);
        assert_eq!(
            Session::list_headers_counting(&sessions).unwrap().0.len(),
            1
        );
        assert!(!admitted(&sessions).iter().any(|id| id.contains("persona")));
        assert_eq!(read(&sessions), read(&home.join("no-such-dir")) + 1);

        // Control: the transcript is readable and would be admitted.
        assert_eq!(
            ids(&persona_sessions),
            vec!["20260929T000001-persona1".to_string()]
        );
        if std::env::var_os("MECHA_SESSION_KIND").is_none() {
            assert_eq!(admitted(&persona_sessions).len(), 1);
        }
        assert_eq!(read(&persona_sessions), 1);

        // And the default layout keeps the two trees apart.
        if std::env::var_os("MECHA_SESSION_DIR").is_none() {
            let (s, p) = (
                Session::default_dir().unwrap(),
                Store::default_dir().unwrap(),
            );
            assert!(!p.starts_with(&s) && !s.starts_with(&p), "{s:?} / {p:?}");
        }
        std::fs::remove_dir_all(home).ok();
    }

    #[cfg(unix)]
    #[test]
    fn the_store_is_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let dir = scratch();
        let mut n = new("mara");
        n.relationships = vec!["colleague".into()];
        let v = create(&dir, &no_lib(), n).unwrap().state;
        add_group(&dir, "work", "").unwrap();
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        for d in [
            "",
            "mara",
            "mara/files",
            "mara/sessions",
            "mara/versions",
            "files",
            "relationships",
            "groups/work",
            "groups/work/files",
        ] {
            assert_eq!(mode(&dir.join(d)), 0o700, "{d}/");
        }
        let snap = format!("mara/versions/{}", v.digest);
        for f in [
            "mara/persona.toml",
            "mara/identity.md",
            "mara/motivation.md",
            "mara/state.toml",
            "mara/versions/log.jsonl",
            "about-me.md",
            "groups.toml",
            "groups/work/about-me.md",
            "relationships/colleague.md",
            "relationships/.seeded",
        ] {
            assert_eq!(mode(&dir.join(f)), 0o600, "{f}");
        }
        assert_eq!(mode(&dir.join(&snap)), 0o700);
        assert_eq!(mode(&dir.join(&snap).join("identity.md")), 0o600);
        assert_eq!(mode(&dir.join(&snap).join("relationships")), 0o700);
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn a_candidate_character_is_named_as_unapproved() {
        let dir = scratch();
        let lib_dir = dir.join("imagelib");
        let mut png = Vec::new();
        image::RgbImage::new(4, 4)
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        for (name, origin) in [("mara", Origin::Owner), ("ada", Origin::ModelClean)] {
            imagelib::create(
                &lib_dir,
                imagelib::NewEntry {
                    kind: imagelib::Kind::Character,
                    name: name.into(),
                    text: "tall, dark hair".into(),
                    portrait: Some(png.clone()),
                    source_seed: None,
                    origin,
                    locked: false,
                },
            )
            .unwrap();
        }
        let lib = imagelib::Library::load(&lib_dir).0;
        let mut n = new("mara");
        n.character = Some("mara".into());
        create(&dir.join("p"), &lib, n).unwrap();
        let mut n = new("ada");
        n.character = Some("ada".into());
        let refused = create(&dir.join("p"), &lib, n).unwrap_err();
        assert!(format!("{refused}").contains("candidate"), "{refused}");
        let mut n = new("priya");
        n.character = Some("priya".into());
        let refused = create(&dir.join("p"), &lib, n).unwrap_err();
        assert!(
            format!("{refused}").contains("not in the image library"),
            "{refused}"
        );
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn a_load_error_is_blamed_on_its_own_file() {
        let dir = scratch();
        ensure_layout(&dir).unwrap();
        // A relationship template named like a persona that does not exist,
        // and broken: its error is its own file's, never the persona's.
        std::fs::write(dir.join("relationships/mara.md"), "+++\nbad = [\n+++\nx\n").unwrap();
        assert!(
            Store::load(&dir)
                .errors()
                .iter()
                .any(|e| e.path.ends_with("relationships/mara.md")),
            "the broken template must be a load error, or this test proves nothing"
        );
        let e = approve(&dir, "mara").unwrap_err();
        assert_eq!(format!("{e}"), "no persona named `mara`");
        std::fs::remove_dir_all(dir).ok();
    }

    /// The page's save: verbatim, versioned, and refused — with the file
    /// left as it was — when stale, unloadable or unversionable.
    #[test]
    fn an_owner_file_is_saved_verbatim_or_not_at_all() {
        let dir = scratch();
        create(&dir, &no_lib(), new("mara")).unwrap();
        let before = read_owner_file(&dir, "mara", OwnerFile::Identity).unwrap();
        let base = text_digest(&before);
        let text = "# Mara\n<!-- a note the page must keep -->\n## Core\nDry.\n";
        let state = write_owner_file(&dir, "mara", OwnerFile::Identity, text, Some(&base)).unwrap();
        assert_eq!(state.version, 2);
        assert_eq!(
            read_owner_file(&dir, "mara", OwnerFile::Identity).unwrap(),
            text
        );

        // Stale: opened before that save.
        let e = write_owner_file(
            &dir,
            "mara",
            OwnerFile::Identity,
            "## Core\nx\n",
            Some(&base),
        )
        .unwrap_err();
        assert!(format!("{e}").contains("changed since"), "{e}");

        // Unloadable settings: refused by name, and the file is as it was.
        let settings = read_owner_file(&dir, "mara", OwnerFile::Settings).unwrap();
        let bad = settings.replace("crisis     = true", "crsis = true");
        let e = write_owner_file(&dir, "mara", OwnerFile::Settings, &bad, None).unwrap_err();
        assert!(format!("{e:#}").contains("crsis"), "{e:#}");
        assert_eq!(
            read_owner_file(&dir, "mara", OwnerFile::Settings).unwrap(),
            settings
        );

        // Loadable but unversionable (a template that is not there): same.
        let missing = settings.replace(
            "# relationship = \"colleague\"",
            "relationship = \"rival\"\n# was",
        );
        assert!(write_owner_file(&dir, "mara", OwnerFile::Settings, &missing, None).is_err());
        assert_eq!(
            read_owner_file(&dir, "mara", OwnerFile::Settings).unwrap(),
            settings
        );

        // Control characters never reach the file.
        assert!(write_owner_file(&dir, "mara", OwnerFile::Motivation, "a\u{1b}[2J", None).is_err());
        assert!(read_owner_file(&dir, "nobody", OwnerFile::Identity).is_err());
        std::fs::remove_dir_all(dir).ok();
    }

    /// The form's save: values set in place, every comment the template
    /// wrote still there, and the same stale check a text save gets.
    #[test]
    fn a_form_edit_keeps_the_owners_comments_and_checks_base() {
        use serde_json::json;
        let dir = scratch();
        create(&dir, &no_lib(), new("mara")).unwrap();
        let before = read_owner_file(&dir, "mara", OwnerFile::Settings).unwrap();
        let choices = FormChoices {
            relationships: relationship_choices(&dir)
                .into_iter()
                .map(|(n, _)| n)
                .collect(),
            ..FormChoices::default()
        };
        let form = settings_form(&choices);
        let values = settings_values(&form, &before).unwrap();
        assert_eq!(values["safety.crisis"], json!(true));
        assert_eq!(values["memory.user_facts"], json!("shared"));

        let starter = choices.relationships[0].clone();
        let changes = json!({ "safety.dose": false, "relationship": [starter] });
        let state = edit_settings(
            &dir,
            "mara",
            &form,
            changes.as_object().unwrap(),
            &text_digest(&before),
        )
        .unwrap();
        assert_eq!(state.version, 2);
        let after = read_owner_file(&dir, "mara", OwnerFile::Settings).unwrap();
        let comments = |t: &str| t.lines().filter(|l| l.contains('#')).count();
        assert_eq!(comments(&after), comments(&before), "{after}");
        let v = settings_values(&form, &after).unwrap();
        assert_eq!(v["safety.dose"], json!(false));
        assert_eq!(v["relationship"], json!([starter]));

        // Opened before that save: refused, and the file is as it was.
        let stale = json!({ "safety.crisis": false });
        let e = edit_settings(
            &dir,
            "mara",
            &form,
            stale.as_object().unwrap(),
            &text_digest(&before),
        )
        .unwrap_err();
        assert!(e.downcast_ref::<StaleEdit>().is_some(), "{e:#}");
        // A name the form does not offer: refused before anything is read.
        let stranger = json!({ "relationship": ["stranger"] });
        assert!(edit_settings(
            &dir,
            "mara",
            &form,
            stranger.as_object().unwrap(),
            &text_digest(&after)
        )
        .is_err());
        assert_eq!(
            read_owner_file(&dir, "mara", OwnerFile::Settings).unwrap(),
            after
        );
        std::fs::remove_dir_all(dir).ok();
    }

    /// Hidden, never cut: the served text has no `character` line, and a
    /// save of it gets the link back — unless the owner wrote their own.
    #[test]
    fn a_hidden_character_is_redacted_and_restored() {
        let text = "# c\n# character = \"example\"\ndisplay = \"Mara\"\ncharacter  = \"theo\"  # portrait\n\n[tools]\ncharacter = \"not-root\"\n";
        let shown = hide_keys(&["character"], text);
        assert!(!shown.contains("\"theo\""), "{shown}");
        assert!(shown.contains("# character = \"example\""), "comments stay");
        assert!(
            shown.contains("character = \"not-root\""),
            "only the root key"
        );
        let back = restore_keys(&["character"], &shown, text);
        let parsed: toml::Table = toml::from_str(&back).unwrap();
        assert_eq!(parsed["character"].as_str(), Some("theo"), "{back}");
        // Back as it was, comment and all, where it was.
        assert_eq!(back, text, "{back}");
        assert_eq!(parsed["tools"]["character"].as_str(), Some("not-root"));
        // The owner named a portrait of their own: theirs stands.
        let chosen = shown.replace(
            "display = \"Mara\"",
            "display = \"Mara\"\ncharacter = \"maya\"",
        );
        assert_eq!(restore_keys(&["character"], &chosen, text), chosen);
        // A file with no tables, and one that does not parse, both work.
        assert_eq!(hide_keys(&["character"], "character = \"theo\"\n"), "");
        assert_eq!(
            restore_keys(&["character"], "", "character = \"theo\"\n"),
            "character = \"theo\"\n"
        );
        assert!(!hide_keys(&["character"], "character = \"theo\"\ndisplay = ").contains("theo"));
        // A multi-line value goes whole, parsed or not, and comes back whole.
        let multi = "display = \"Mara\"\ncharacter = \"\"\"\ntheo\"\"\"\n\n[tools]\nallow = []\n";
        let shown = hide_keys(&["character"], multi);
        assert!(!shown.contains("theo"), "{shown}");
        assert!(toml::from_str::<toml::Table>(&shown).is_ok(), "{shown}");
        assert_eq!(restore_keys(&["character"], &shown, multi), multi);
        // The owner reformatted a value on the page so that it now spans the
        // hidden line's old number: the line goes back beside it, not in it.
        let disk = "# h\n\ncharacter = \"theo\"\ndisplay = \"Mara\"\n\n[tools]\nallow = []\n";
        let client = hide_keys(&["character"], disk).replacen(
            "\n\n",
            "\nmodel = \"\"\"\nlocal\n\"\"\"\n",
            1,
        );
        let back = restore_keys(&["character"], &client, disk);
        let parsed: toml::Table = toml::from_str(&back).expect(&back);
        assert_eq!(parsed["character"].as_str(), Some("theo"), "{back}");
        assert_eq!(parsed["model"].as_str(), Some("local\n"), "{back}");
        let broken = "character = '''\ntheo\n'''\ndisplay = ";
        assert!(
            !hide_keys(&["character"], broken).contains("theo"),
            "{}",
            hide_keys(&["character"], broken)
        );
    }

    /// A locked voice is hidden the way a locked portrait is, and both at
    /// once come back as they were — each where it stood, each with its
    /// comment.
    #[test]
    fn a_hidden_voice_and_character_are_redacted_and_restored_together() {
        let both = ["character", "voice"];
        let text = "display = \"Mara\"\ncharacter = \"theo\"\nvoice = \"ada\"  # warm\nvoice_speed = 1.1\n";
        let shown = hide_keys(&both, text);
        assert_eq!(shown, "display = \"Mara\"\nvoice_speed = 1.1\n");
        assert_eq!(restore_keys(&both, &shown, text), text);
        // Above the portrait on disk, the voice still goes back where it was.
        let flipped = "display = \"Mara\"\nvoice = \"ada\"\ncharacter = \"theo\"\nmodel = \"x\"\n";
        let flipped_shown = hide_keys(&both, flipped);
        assert_eq!(restore_keys(&both, &flipped_shown, flipped), flipped);
        // Only the voice hidden: the portrait stays on the page.
        let voice_only = hide_keys(&["voice"], text);
        assert!(voice_only.contains("theo") && !voice_only.contains("ada"));
        assert!(
            voice_only.contains("voice_speed"),
            "a prefix is not the key"
        );
        assert_eq!(restore_keys(&["voice"], &voice_only, text), text);
        // A voice the owner picked on the page stands.
        let picked = shown.replace("display", "voice = \"bob\"\ndisplay");
        assert!(restore_keys(&both, &picked, text).contains("bob"));
        assert!(!restore_keys(&both, &picked, text).contains("ada"));
    }

    /// Every path the settings form declares is a key `Settings` carries: a
    /// typo or a rename would otherwise draw as "off" and fail only at save,
    /// as an unknown field (review of #430; the shape of
    /// `every_field_of_config_is_reachable_from_a_file`).
    #[test]
    fn every_settings_form_path_is_a_settings_key() {
        let typed = serde_json::to_value(parse_toml::<Settings>("").unwrap()).unwrap();
        let form = settings_form(&FormChoices::default());
        for field in form.sections.iter().flat_map(|s| &s.fields) {
            let (parents, leaf) = field.path.rsplit_once('.').unwrap_or(("", &field.path));
            let table = parents
                .split('.')
                .filter(|s| !s.is_empty())
                .try_fold(&typed, |at, seg| at.get(seg))
                .and_then(|t| t.as_object())
                .unwrap_or_else(|| panic!("no table for `{}`", field.path));
            assert!(
                table.contains_key(leaf),
                "`{}` is not a Settings key",
                field.path
            );
        }
    }

    #[test]
    fn a_new_relationship_is_added_and_never_overwrites() {
        let dir = scratch();
        add_relationship(&dir, "mentor", "# Mentor\n\nAsks what you tried first.\n").unwrap();
        let store = Store::load(&dir);
        assert!(!store.relationships()["mentor"].starter);
        // A starter the owner edited, and the one just made, both refuse.
        assert!(add_relationship(&dir, "friend", "# Mine").is_err());
        assert!(add_relationship(&dir, "mentor", "# Again").is_err());
        assert_eq!(
            std::fs::read_to_string(dir.join("relationships/mentor.md")).unwrap(),
            "# Mentor\n\nAsks what you tried first.\n"
        );
        for (name, text) in [
            ("Bad Name", "x"),
            ("files-ok", ""),
            ("ctl", "a\u{1b}b"),
            ("fm", "+++\ntool = []\n+++\n# T"),
        ] {
            assert!(add_relationship(&dir, name, text).is_err(), "{name}");
        }
        std::fs::remove_dir_all(dir).ok();
    }

    /// Listing what a persona can name writes nothing, and a deleted starter
    /// is not offered again.
    #[test]
    fn relationship_choices_are_read_without_writing() {
        let dir = scratch();
        let fresh = relationship_choices(&dir);
        assert_eq!(fresh.len(), STARTERS.len());
        assert!(
            !dir.join("relationships").exists(),
            "listing wrote the store"
        );
        seed_starters(&dir).unwrap();
        std::fs::remove_file(dir.join("relationships/coach.md")).unwrap();
        add_relationship(&dir, "mentor", "# Mentor\n").unwrap();
        let names: Vec<String> = relationship_choices(&dir)
            .into_iter()
            .map(|(n, _)| n)
            .collect();
        assert!(!names.contains(&"coach".to_string()) && names.contains(&"mentor".to_string()));
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn removal_moves_the_whole_folder_aside() {
        let dir = scratch();
        create(&dir, &no_lib(), new("mara")).unwrap();
        std::fs::write(dir.join("mara/sessions/one.jsonl"), "{}\n").unwrap();
        let to = remove(&dir, "mara").unwrap();
        assert!(to.join("sessions/one.jsonl").is_file());
        assert!(Store::load(&dir).get("mara").is_none());
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn adding_a_group_keeps_the_owners_comments() {
        let dir = scratch();
        add_group(&dir, "work", "the \"kelp\" project").unwrap();
        let text = std::fs::read_to_string(dir.join("groups.toml")).unwrap();
        assert!(text.starts_with("# Groups of personas"), "{text}");
        let store = Store::load(&dir);
        assert_eq!(store.groups()["work"].description, "the \"kelp\" project");
        assert!(dir.join("groups/work/files").is_dir());
        assert!(dir.join("groups/work/about-me.md").is_file());
        assert!(add_group(&dir, "work", "").is_err());
        // A description the loader would refuse is refused at the door, and
        // the file it would have broken still loads.
        assert!(add_group(&dir, "play", "a\u{1b}[2J").is_err());
        assert!(add_group(&dir, "play", "two\nlines").is_err());
        assert_eq!(Store::load(&dir).groups().len(), 1);
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn comments_never_reach_a_section() {
        let text = "# Mara\n<!-- ## Hidden\nnotes -->\n## Core\nDry.\n<!-- evolved · was: \"x\" -->\nPrecise.\n\
                    ```\n## not a heading\n```\n## How she talks\nSlowly.\n";
        let secs = sections(text);
        assert_eq!(
            secs.iter().map(|s| s.heading.as_str()).collect::<Vec<_>>(),
            vec!["Core", "How she talks"]
        );
        assert_eq!(secs[0].body, "Dry.\n\nPrecise.\n```\n## not a heading\n```");
        let (open, unclosed) = strip_comments("keep <!-- never closed\n## Core\nleak");
        assert_eq!((open.as_str(), unclosed), ("keep ", true));
    }

    #[test]
    fn front_matter_is_optional_and_closed() {
        assert_eq!(front_matter("# Plain\n").unwrap().0, Suggest::default());
        let (s, body) = front_matter("+++\nanswers = \"files\"\n+++\n# T\n").unwrap();
        assert_eq!(s.answers, Some(Answers::Files));
        assert_eq!(body, "# T\n");
        assert!(front_matter("+++\nanswers = \"files\"\n# never closed\n").is_err());
        let (s, body) = front_matter("+++\r\nanswers = \"files\"\r\n+++\r\n# T\r\n").unwrap();
        assert_eq!(s.answers, Some(Answers::Files), "CRLF front matter");
        assert_eq!(body, "# T\n");
        assert!(front_matter("+++\ntool = []\n+++\n").is_err());
    }
}
