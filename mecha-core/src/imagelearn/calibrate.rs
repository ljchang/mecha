//! Judge calibration: how well each automatic judge agrees with the
//! owner's own verdicts, a thumb or a Redraw that named a fault
//! (`docs/IMAGE-LEARNING-DESIGN.md` §6.1, §9 step 3).
//!
//! The judges are the replay battery's (`persona::replay_judge`), asked of
//! every picture the owner rated. What they said is kept as a [`Reading`]
//! per picture under `imagelearn/judged/`, and [`calibrate`] sets each
//! judge's flags beside the owner's marks on its own axis. The rules:
//!
//! - **A reading holds counts and closed names, never words**, as the
//!   events file does: no clause text, no character's name, no error's
//!   sentence. A clause is its field and its answer.
//! - **A judge is read on its own axis.** A 👎 names one fault, so a
//!   picture faulted for anatomy says nothing about its people count either
//!   way: it is in neither of a judge's rates, and counted apart
//!   ([`Row::other`]).
//! - **A judge that could not say is not a pass** ([`Row::unscored`]). A
//!   rate is over what was scored, and over nothing it is `None`.
//! - **Too few marks is not a failure, and not a pass** ([`Gate`]): a judge
//!   nobody has faulted a picture on is unmeasured, and an unmeasured judge
//!   gates nothing.
//! - **The sample is the owner's own verdicts**, not the uniform share §6.1
//!   asks for, which the contact sheet (step 5) is what draws. The owner
//!   rates what they notice, so these rates describe the pictures they chose
//!   to rate, and the report says so.
//! - **Derived, and gone with its picture.** A reading is rebuilt by
//!   asking again. It is written only while its picture is pinned, and
//!   removed wherever the pin is: a forgotten chat's ([`Store::forget`]),
//!   and a verdict taken back.

use super::{is_sha, shas_in, write_replacing, Event, Kind, Read, Reason, Store, Surface};
use crate::persona::replay_judge::{Counted, Judgement, IDENTITY_MATCH};
use anyhow::{bail, Context, Result};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

/// The battery's version: which readings a judge's flag is computed from,
/// and so the file they are kept in. Bump it when a reading's meaning
/// changes; the questions' own version rides on each line
/// ([`Reading::judges`]).
pub const BATTERY: &str = "picture-judges-1";

/// The readings' folder under the store.
pub const JUDGED: &str = "judged";

/// The sample a table is read over: the pictures the owner chose to rate.
pub const OWNER_RATED: &str = "owner_rated";

// ── the owner's side ────────────────────────────────────────────────────

/// What the owner made of a picture, across every chat that showed it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Owner {
    Liked,
    /// By a 👎 or a Redraw, with the one fault named; `None` when none was,
    /// or when two chats named different ones.
    Faulted(Option<Reason>),
    /// Liked in one chat and faulted in another: neither, and counted as
    /// that.
    Mixed,
}

/// A picture the owner's verdict stands on, and where its scene record is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rated {
    pub sha: String,
    pub owner: Owner,
    /// The first chat that rated it: where its record is looked for.
    pub surface: Surface,
    pub persona: Option<String>,
    pub chat: String,
}

impl Read {
    /// Every picture the owner's verdict stands on, in their own use
    /// ([`Event::owner_use`]). Per chat that is the last of its 👍, 👎 and
    /// take-backs; with no tap standing, the last Redraw that counted
    /// against the version showing ([`Event::carries_verdict`]: a fault, or
    /// no reason, never "another"), which is how most faults are named
    /// once Redraw asks why (IL10). A tap is the owner's considered word
    /// and outranks the Redraw beside it. Then one verdict per picture, in
    /// the order first rated.
    pub fn rated(&self) -> Vec<Rated> {
        type Chat<'a> = (Surface, Option<&'a str>, &'a str);
        #[derive(Default)]
        struct Said<'a> {
            tap: Option<&'a Event>,
            redrawn: Option<&'a Event>,
        }
        // Per picture, what each chat said of it, the chats in file order.
        let mut by_sha: BTreeMap<&str, Vec<(Chat, Said)>> = BTreeMap::new();
        let mut order: Vec<&str> = Vec::new();
        for e in self.owner_use() {
            let redraw = e.kind == Kind::Redraw && e.carries_verdict();
            if !e.kind.is_tap() && !redraw {
                continue;
            }
            let chat: Chat = (e.surface, e.persona.as_deref(), e.chat.as_str());
            let chats = by_sha.entry(e.sha.as_str()).or_insert_with(|| {
                order.push(e.sha.as_str());
                Vec::new()
            });
            let at = match chats.iter().position(|(c, _)| *c == chat) {
                Some(at) => at,
                None => {
                    chats.push((chat, Said::default()));
                    chats.len() - 1
                }
            };
            let said = &mut chats[at].1;
            if redraw {
                said.redrawn = Some(e);
            } else {
                said.tap = (e.kind != Kind::Clear).then_some(e);
            }
        }
        order
            .into_iter()
            .filter_map(|sha| {
                let standing: Vec<&Event> = by_sha[sha]
                    .iter()
                    .filter_map(|(_, said)| said.tap.or(said.redrawn))
                    .collect();
                let first = standing.first()?;
                let liked = standing.iter().filter(|e| e.kind == Kind::Up).count();
                let owner = if liked == standing.len() {
                    Owner::Liked
                } else if liked > 0 {
                    Owner::Mixed
                } else {
                    let reason = first.reason;
                    Owner::Faulted(reason.filter(|_| standing.iter().all(|e| e.reason == reason)))
                };
                Some(Rated {
                    sha: sha.to_string(),
                    owner,
                    surface: first.surface,
                    persona: first.persona.clone(),
                    chat: first.chat.clone(),
                })
            })
            .collect()
    }
}

// ── a judged picture ────────────────────────────────────────────────────

/// One yes/no clause's answer: which field of the scene it was about, and
/// whose, never the words.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Answer {
    /// `setting`, `style`, `together`, `doing`, `wearing`, `expression` or
    /// `text` (`replay_judge::clauses`).
    pub field: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub person: Option<usize>,
    /// `None` is no readable answer.
    pub shown: Option<bool>,
}

/// What the judges said of one rated picture: counts and closed names.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Reading {
    pub sha: String,
    pub battery: String,
    /// The questions' version (`replay_judge::JUDGES`).
    pub judges: String,
    /// The model that answered them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    pub at: DateTime<Utc>,
    /// The people the scene record lists, when it knows them. `None` with
    /// no record too: every judge that reads against it then cannot say.
    pub people: Option<usize>,
    /// The vision model's count of people.
    pub asked: Option<u32>,
    /// The faces the detector found; `None` when it could not look.
    pub faces: Option<usize>,
    /// Each library character whose portrait could be compared: the
    /// ArcFace similarity of the face matched to them, `None` when no face
    /// was theirs.
    #[serde(default)]
    pub cast: Vec<Option<f32>>,
    /// Each thing the record says the picture shows, asked of the picture.
    #[serde(default)]
    pub clauses: Vec<Answer>,
    /// Each identified person's own clauses, asked of their own crop.
    #[serde(default)]
    pub own: Vec<Answer>,
    /// A person's doing or wearing asked of another person's crop: a yes
    /// is one drawn on the wrong person.
    #[serde(default)]
    pub bleeds: Vec<Option<bool>>,
    /// Questions that got no verdict.
    #[serde(default)]
    pub unanswered: usize,
    /// How many things a judge could not do. The sentences are the run's
    /// to print; they name characters, so they are not kept.
    #[serde(default)]
    pub errors: usize,
}

impl Reading {
    /// A battery's judgement of the picture `sha`, with its words left
    /// behind.
    pub fn of(sha: &str, j: &Judgement, model: Option<&str>, at: DateTime<Utc>) -> Reading {
        Reading {
            sha: sha.to_string(),
            battery: BATTERY.to_string(),
            judges: j.judges.clone(),
            model: model.map(str::to_string),
            at,
            people: j.people_recorded,
            asked: j.people_asked,
            faces: j.faces,
            cast: j.identities.iter().map(|i| i.similarity).collect(),
            clauses: j
                .clauses
                .iter()
                .map(|v| Answer {
                    field: v.clause.field.clone(),
                    person: v.clause.person,
                    shown: v.picture,
                })
                .collect(),
            own: j
                .person_clauses
                .iter()
                .map(|v| Answer {
                    field: v.clause.field.clone(),
                    person: v.clause.person,
                    shown: v.own,
                })
                .collect(),
            bleeds: j
                .person_clauses
                .iter()
                .flat_map(|v| v.elsewhere.iter().map(|e| e.shows))
                .collect(),
            unanswered: j.unanswered,
            errors: j.errors.len(),
        }
    }
}

// ── the judges ──────────────────────────────────────────────────────────

/// A judge that can fault a picture on one axis, read off a [`Reading`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Judge {
    /// The vision model counts more people than the scene lists.
    PeopleAsked,
    /// The detector finds more faces than the scene lists people.
    Faces,
    /// The picture has a face for everyone its scene lists, and a library
    /// character among them matches none.
    Identity,
    /// Something the scene says the picture shows, other than clothes, is
    /// read as not shown: the setting, the style, what the people do alone
    /// or together, an expression, or words written in it.
    Clauses,
    /// A clause about what someone is wearing is read as not shown.
    Wearing,
}

impl Judge {
    pub const ALL: [Judge; 5] = [
        Judge::PeopleAsked,
        Judge::Faces,
        Judge::Identity,
        Judge::Clauses,
        Judge::Wearing,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Judge::PeopleAsked => "people_asked",
            Judge::Faces => "faces",
            Judge::Identity => "identity",
            Judge::Clauses => "clauses",
            Judge::Wearing => "wearing",
        }
    }

    /// The owner's fault this judge could stand in for.
    pub fn stands_for(self) -> Reason {
        match self {
            Judge::PeopleAsked | Judge::Faces => Reason::ExtraPerson,
            Judge::Identity => Reason::NotThem,
            Judge::Clauses => Reason::NotAsked,
            Judge::Wearing => Reason::Clothes,
        }
    }

    /// Whether the judge faults the picture on its axis. `None` is could
    /// not say: nothing to read against, or no answer. Never a pass.
    pub fn flags(self, r: &Reading) -> Option<bool> {
        // A clause read as not shown is the fault. With none, every clause
        // must have been answered to say there is no fault: one yes beside
        // four questions nobody answered is not a picture that passed.
        let any_not_shown = |wearing: bool| {
            let mut asked = r
                .clauses
                .iter()
                .filter(|a| (a.field == "wearing") == wearing)
                .map(|a| a.shown)
                .peekable();
            asked.peek()?;
            let mut unanswered = false;
            for shown in asked {
                match shown {
                    Some(false) => return Some(true),
                    Some(true) => {}
                    None => unanswered = true,
                }
            }
            (!unanswered).then_some(false)
        };
        match self {
            Judge::PeopleAsked => Some(r.asked? as usize > r.people?),
            Judge::Faces => Some(r.faces? > r.people?),
            Judge::Identity => {
                let (faces, people) = (r.faces?, r.people?);
                if r.cast.is_empty() {
                    return None;
                }
                let theirs = |s: &Option<f32>| s.is_some_and(|s| s >= IDENTITY_MATCH);
                if r.cast.iter().all(theirs) {
                    Some(false)
                } else if faces >= people {
                    // A face for everyone the scene lists, and one of its
                    // characters is none of them.
                    Some(true)
                } else {
                    // Fewer faces than people: someone is turned away or
                    // out of the frame, and a face matched to nobody may be
                    // another person's. Nothing was compared, which is not
                    // a fault found.
                    None
                }
            }
            Judge::Clauses => any_not_shown(false),
            Judge::Wearing => any_not_shown(true),
        }
    }
}

// ── the table ───────────────────────────────────────────────────────────

/// What a judge must reach before it may stand in for the owner on its
/// axis. *Proposed, not ruled* (IL16), and written before the first run:
/// the two rates mirror IL7's 0.70, and the counts are what makes a rate
/// more than an anecdote.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Bar {
    /// Pictures the owner faulted with its reason that it scored, at least.
    pub marks: usize,
    /// Pictures the owner liked that it scored, at least.
    pub liked: usize,
    /// The share of those marks it must flag, at least.
    pub catches: f64,
    /// The share of liked pictures it may flag, at most.
    pub false_alarms: f64,
}

impl Default for Bar {
    fn default() -> Self {
        Bar {
            marks: 20,
            liked: 50,
            catches: 0.70,
            false_alarms: 0.10,
        }
    }
}

/// A judge against the [`Bar`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Gate {
    /// Both rates measured on enough pictures, and both inside the bar.
    Clears,
    /// A rate measured on enough pictures is outside the bar: shown, never
    /// gating.
    Misses,
    /// Too few pictures on a side to say, and nothing measured rules it
    /// out. It gates nothing.
    Unmeasured,
}

/// One judge beside the owner.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Row {
    pub judge: Judge,
    pub stands_for: Reason,
    /// Of the pictures the owner faulted with its reason: those it flagged.
    pub caught: Counted,
    /// Of the pictures the owner liked: those it flagged.
    pub false_alarms: Counted,
    /// Of the pictures faulted for another reason or for none: those it
    /// flagged. In neither rate.
    pub other: Counted,
    /// Judged pictures, liked or faulted with its reason, it could not
    /// score.
    pub unscored: usize,
    pub gate: Gate,
}

/// Every judge beside the owner, over the rated pictures that were judged.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Table {
    pub battery: &'static str,
    /// Which pictures the rates are over: [`OWNER_RATED`] until a uniform
    /// share exists to read them off (§6.1).
    pub sample: &'static str,
    pub rated: usize,
    pub liked: usize,
    /// By the reason's name; `none` is a 👎 with no single reason.
    pub faulted: BTreeMap<String, usize>,
    pub mixed: usize,
    /// Rated pictures with no reading under this battery.
    pub unjudged: usize,
    /// The models whose answers the readings hold.
    pub models: BTreeSet<String>,
    pub rows: Vec<Row>,
    /// The faults the owner named that no judge stands for.
    pub no_judge: BTreeMap<String, usize>,
    pub bar: Bar,
}

fn reason_name(r: Option<Reason>) -> String {
    r.and_then(|r| serde_json::to_value(r).ok())
        .and_then(|v| v.as_str().map(str::to_string))
        .unwrap_or_else(|| "none".into())
}

/// Each judge's flags beside the owner's verdicts.
pub fn calibrate(rated: &[Rated], readings: &BTreeMap<String, Reading>, bar: Bar) -> Table {
    let mut faulted: BTreeMap<String, usize> = BTreeMap::new();
    let (mut liked, mut mixed) = (0, 0);
    for r in rated {
        match r.owner {
            Owner::Liked => liked += 1,
            Owner::Mixed => mixed += 1,
            Owner::Faulted(why) => *faulted.entry(reason_name(why)).or_default() += 1,
        }
    }
    let judged: Vec<(&Rated, &Reading)> = rated
        .iter()
        .filter_map(|r| Some((r, readings.get(&r.sha)?)))
        .collect();
    let rows = Judge::ALL
        .into_iter()
        .map(|judge| {
            let reason = judge.stands_for();
            let (mut caught, mut alarms, mut other) = (Vec::new(), Vec::new(), Vec::new());
            let mut unscored = 0;
            for (r, reading) in &judged {
                // Its own axis is the liked pictures and its reason's marks.
                let (column, on_axis) = match r.owner {
                    Owner::Liked => (&mut alarms, true),
                    Owner::Faulted(Some(why)) if why == reason => (&mut caught, true),
                    Owner::Faulted(_) => (&mut other, false),
                    Owner::Mixed => continue,
                };
                match judge.flags(reading) {
                    Some(flag) => column.push(flag),
                    None => unscored += usize::from(on_axis),
                }
            }
            let caught = Counted::of(caught.into_iter());
            let false_alarms = Counted::of(alarms.into_iter());
            let gate = bar.reads(&caught, &false_alarms);
            Row {
                judge,
                stands_for: reason,
                caught,
                false_alarms,
                other: Counted::of(other.into_iter()),
                unscored,
                gate,
            }
        })
        .collect::<Vec<_>>();
    let covered: BTreeSet<String> = Judge::ALL
        .iter()
        .map(|j| reason_name(Some(j.stands_for())))
        .collect();
    let no_judge = faulted
        .iter()
        .filter(|(name, _)| name.as_str() != "none" && !covered.contains(*name))
        .map(|(name, n)| (name.clone(), *n))
        .collect();
    Table {
        battery: BATTERY,
        sample: OWNER_RATED,
        rated: rated.len(),
        liked,
        faulted,
        mixed,
        unjudged: rated.len() - judged.len(),
        models: judged
            .iter()
            .filter_map(|(_, reading)| reading.model.clone())
            .collect(),
        rows,
        no_judge,
        bar,
    }
}

impl Bar {
    /// A judge's two rates against this bar. A rate measured on enough
    /// pictures and outside the bar settles it whatever the other side
    /// holds: a judge that flags a quarter of the liked pictures does not
    /// need marks to be ruled out.
    pub fn reads(&self, caught: &Counted, false_alarms: &Counted) -> Gate {
        let marks = (caught.of >= self.marks).then_some(caught.rate).flatten();
        let liked = (false_alarms.of >= self.liked)
            .then_some(false_alarms.rate)
            .flatten();
        if marks.is_some_and(|r| r < self.catches) || liked.is_some_and(|r| r > self.false_alarms) {
            return Gate::Misses;
        }
        match (marks, liked) {
            (Some(_), Some(_)) => Gate::Clears,
            _ => Gate::Unmeasured,
        }
    }
}

impl Table {
    /// The table in words: counts and closed names only, so it can go to
    /// standard output.
    pub fn report(&self) -> String {
        let counted = |c: &Counted| match c.rate {
            Some(rate) => format!("{}/{} ({rate:.2})", c.hits, c.of),
            None => "none".to_string(),
        };
        let named = |m: &BTreeMap<String, usize>| {
            m.iter()
                .map(|(name, n)| format!("{name} {n}"))
                .collect::<Vec<_>>()
                .join(", ")
        };
        let mut out = vec![
            format!(
                "judge calibration ({}), over pictures the owner chose to rate, not a uniform draw",
                self.battery
            ),
            format!(
                "rated pictures: {} ({} liked, {} faulted, {} rated both ways); not judged yet: {}",
                self.rated,
                self.liked,
                self.faulted.values().sum::<usize>(),
                self.mixed,
                self.unjudged
            ),
        ];
        if !self.faulted.is_empty() {
            out.push(format!("faulted for: {}", named(&self.faulted)));
        }
        if !self.models.is_empty() {
            let models: Vec<&str> = self.models.iter().map(String::as_str).collect();
            out.push(format!("answered by: {}", models.join(", ")));
        }
        out.push(String::new());
        out.push(format!(
            "{:<13} {:<13} {:<15} {:<15} {:<15} {:<9} {}",
            "judge", "stands for", "caught", "false alarms", "other faults", "unscored", "bar"
        ));
        for row in &self.rows {
            out.push(format!(
                "{:<13} {:<13} {:<15} {:<15} {:<15} {:<9} {}",
                row.judge.id(),
                reason_name(Some(row.stands_for)),
                counted(&row.caught),
                counted(&row.false_alarms),
                counted(&row.other),
                row.unscored,
                match row.gate {
                    Gate::Clears => "clears",
                    Gate::Misses => "misses",
                    Gate::Unmeasured => "unmeasured",
                }
            ));
        }
        out.push(String::new());
        if !self.no_judge.is_empty() {
            out.push(format!("no judge stands for: {}", named(&self.no_judge)));
        }
        out.push(format!(
            "the bar (proposed, IL16): at least {} faulted and {} liked pictures scored; \
             at least {:.2} of the faulted caught; at most {:.2} of the liked flagged",
            self.bar.marks, self.bar.liked, self.bar.catches, self.bar.false_alarms
        ));
        out.push(
            "caught: flagged, of the pictures the owner faulted for the judge's reason. \
             false alarms: flagged, of the pictures the owner liked."
                .into(),
        );
        out.join("\n")
    }
}

// ── the readings on file ────────────────────────────────────────────────

/// The readings on file under one battery.
#[derive(Debug, Clone, Default)]
pub struct Judged {
    /// By picture; a picture judged twice is read by its last line.
    pub readings: BTreeMap<String, Reading>,
    /// Lines that did not parse: counted, never guessed at.
    pub unreadable: usize,
}

impl Store {
    /// Where this battery's readings are kept.
    pub fn judged_path(&self) -> PathBuf {
        self.dir.join(JUDGED).join(format!("{BATTERY}.jsonl"))
    }

    /// This battery's readings. No file is none; one that cannot be read
    /// is an error, never none.
    pub fn judged(&self) -> Result<Judged> {
        let path = self.judged_path();
        let text = match std::fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Judged::default()),
            Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
        };
        let mut out = Judged::default();
        for line in text.lines().filter(|l| !l.trim().is_empty()) {
            match serde_json::from_str::<Reading>(line) {
                Ok(r) if r.battery == BATTERY && is_sha(&r.sha) => {
                    out.readings.insert(r.sha.clone(), r);
                }
                _ => out.unreadable += 1,
            }
        }
        Ok(out)
    }

    /// Keep one picture's reading: a line appended under the store's lock,
    /// in a private file. Only while the picture is still pinned, looked
    /// at under that lock: asking takes minutes, and a chat forgotten
    /// meanwhile must not get its picture's reading written back after the
    /// forget. `false` is that, and nothing was written.
    pub fn add_judged(&self, reading: &Reading) -> Result<bool> {
        use std::io::Write;
        if reading.battery != BATTERY || !is_sha(&reading.sha) {
            bail!("not a reading of this battery's");
        }
        let mut line = serde_json::to_string(reading)?;
        line.push('\n');
        self.locked(|| {
            if super::pinned(&self.blobs(), &reading.sha)?.is_none() {
                return Ok(false);
            }
            let path = self.judged_path();
            super::create_private_dir(&self.dir.join(JUDGED))?;
            let mut options = std::fs::OpenOptions::new();
            options.create(true).append(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            options
                .open(&path)
                .and_then(|mut f| f.write_all(line.as_bytes()))
                .with_context(|| format!("writing {}", path.display()))?;
            Ok(true)
        })
    }

    /// A pinned picture's bytes, checked against its name: `None` when the
    /// store holds no pin for it. Bytes that are not the picture's are an
    /// error, never the picture.
    pub fn pinned_bytes(&self, sha: &str) -> Result<Option<Vec<u8>>> {
        if !is_sha(sha) {
            bail!("{sha:?} is not a picture's sha256");
        }
        let Some(path) = super::pinned(&self.blobs(), sha)? else {
            return Ok(None);
        };
        let bytes = std::fs::read(&path).with_context(|| format!("reading {}", path.display()))?;
        if super::sha_of(&bytes) != sha {
            bail!(
                "{} does not hold the picture it is named for",
                path.display()
            );
        }
        Ok(Some(bytes))
    }

    /// Drop every reading of a picture no line on file still names, in
    /// every battery's file: called where a pin is removed (a forget, a
    /// take-back), under the same lock, with the pictures the lines left
    /// still name. Filtered as text, so a newer
    /// battery's lines are kept or dropped by the same rule.
    pub(super) fn forget_judged(&self, named: &BTreeSet<String>) -> Result<usize> {
        let dir = self.dir.join(JUDGED);
        let entries = match std::fs::read_dir(&dir) {
            Ok(e) => e,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(0),
            Err(e) => return Err(e).with_context(|| format!("listing {}", dir.display())),
        };
        let mut dropped = 0;
        for entry in entries {
            let path = entry
                .with_context(|| format!("listing {}", dir.display()))?
                .path();
            if path.extension().and_then(|e| e.to_str()) != Some("jsonl") {
                continue;
            }
            let text = std::fs::read_to_string(&path)
                .with_context(|| format!("reading {}", path.display()))?;
            let mut kept = String::with_capacity(text.len());
            let mut gone = 0;
            for line in text.lines().filter(|l| !l.trim().is_empty()) {
                if shas_in(line).any(|sha| named.contains(&sha)) {
                    kept.push_str(line);
                    kept.push('\n');
                } else {
                    gone += 1;
                }
            }
            if gone > 0 {
                write_replacing(&path, kept.as_bytes())?;
                dropped += gone;
            }
        }
        Ok(dropped)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::persona::replay_judge::{Clause, Identity, PersonVerdict, Verdict};

    fn sha(n: u8) -> String {
        format!("{n:02x}").repeat(32)
    }

    /// A pin for picture `n`, as a verdict on it would have left.
    fn pin(store: &Store, n: u8) {
        std::fs::create_dir_all(store.blobs()).unwrap();
        std::fs::write(store.blobs().join(format!("{}.png", sha(n))), b"pinned").unwrap();
    }

    fn home() -> PathBuf {
        let d = std::env::temp_dir().join(format!(
            "mecha-calibrate-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn tap(n: u8, chat: &str, kind: Kind, reason: Option<Reason>) -> Event {
        Event {
            sha: sha(n),
            surface: Surface::Persona,
            persona: Some("mara".into()),
            chat: chat.into(),
            session_kind: None,
            kind,
            reason,
            losers: Vec::new(),
            share: None,
            refused: Vec::new(),
            at: DateTime::<Utc>::UNIX_EPOCH,
        }
    }

    fn reading(n: u8) -> Reading {
        Reading {
            sha: sha(n),
            battery: BATTERY.into(),
            judges: "replay-judges-2".into(),
            model: Some("a-model".into()),
            at: DateTime::<Utc>::UNIX_EPOCH,
            people: Some(1),
            asked: Some(1),
            faces: Some(1),
            cast: vec![Some(0.6)],
            clauses: Vec::new(),
            own: Vec::new(),
            bleeds: Vec::new(),
            unanswered: 0,
            errors: 0,
        }
    }

    /// The last tap in a chat stands, a take-back leaves none, and a
    /// development run's taps are nobody's verdict.
    #[test]
    fn a_picture_is_rated_by_the_tap_left_standing() {
        let mut test_run = tap(4, "c1", Kind::Up, None);
        test_run.session_kind = Some(crate::session::SessionKind::Test);
        let read = Read {
            events: vec![
                tap(1, "c1", Kind::Up, None),
                tap(1, "c1", Kind::Down, None),
                tap(1, "c1", Kind::Down, Some(Reason::Body)),
                tap(2, "c1", Kind::Down, Some(Reason::ExtraPerson)),
                tap(2, "c1", Kind::Clear, None),
                tap(3, "c1", Kind::Up, None),
                // A download is an act, not a verdict on the picture.
                tap(5, "c1", Kind::Download, None),
                test_run,
                // A Redraw that named a fault counts against the version
                // showing; one for "another" counts against nothing.
                tap(6, "c1", Kind::Redraw, Some(Reason::NotThem)),
                tap(7, "c1", Kind::Redraw, Some(Reason::Another)),
                tap(8, "c1", Kind::Redraw, None),
                // A thumb outranks the Redraw beside it, whichever came
                // first, and taking the thumb back leaves the Redraw's word.
                tap(9, "c1", Kind::Up, None),
                tap(9, "c1", Kind::Redraw, Some(Reason::Look)),
                tap(10, "c1", Kind::Redraw, Some(Reason::Look)),
                tap(10, "c1", Kind::Up, None),
                tap(10, "c1", Kind::Clear, None),
            ],
            unreadable: 0,
        };
        let rated = read.rated();
        assert_eq!(
            rated
                .iter()
                .map(|r| (r.sha.clone(), r.owner))
                .collect::<Vec<_>>(),
            vec![
                (sha(1), Owner::Faulted(Some(Reason::Body))),
                (sha(3), Owner::Liked),
                (sha(6), Owner::Faulted(Some(Reason::NotThem))),
                (sha(8), Owner::Faulted(None)),
                (sha(9), Owner::Liked),
                (sha(10), Owner::Faulted(Some(Reason::Look))),
            ]
        );
        assert_eq!(rated[0].chat, "c1");
        assert_eq!(rated[0].persona.as_deref(), Some("mara"));
    }

    /// Two chats that disagree are neither verdict; two faults that differ
    /// are a fault with no single reason.
    #[test]
    fn chats_that_disagree_about_a_picture_are_said() {
        let read = Read {
            events: vec![
                tap(1, "c1", Kind::Up, None),
                tap(1, "c2", Kind::Down, Some(Reason::Look)),
                tap(2, "c1", Kind::Down, Some(Reason::Look)),
                tap(2, "c2", Kind::Down, Some(Reason::Body)),
                tap(3, "c1", Kind::Down, Some(Reason::Look)),
                tap(3, "c2", Kind::Down, Some(Reason::Look)),
                // Taken back in one chat: the other's tap is the verdict.
                tap(4, "c1", Kind::Down, None),
                tap(4, "c1", Kind::Clear, None),
                tap(4, "c2", Kind::Up, None),
            ],
            unreadable: 0,
        };
        let owners: Vec<Owner> = read.rated().iter().map(|r| r.owner).collect();
        assert_eq!(
            owners,
            vec![
                Owner::Mixed,
                Owner::Faulted(None),
                Owner::Faulted(Some(Reason::Look)),
                Owner::Liked
            ]
        );
        assert_eq!(read.rated()[3].chat, "c2");
    }

    /// A reading keeps what was answered and none of the words asked.
    #[test]
    fn a_reading_holds_no_words() {
        let clause = |field: &str, person| Clause {
            field: field.into(),
            person,
            text: "a zebra-striped umbrella".into(),
        };
        let j = Judgement {
            judges: "replay-judges-2".into(),
            picture: "/somewhere/zebra.png".into(),
            people_asked: Some(2),
            people_recorded: Some(1),
            faces: Some(1),
            unanswered: 1,
            clauses: vec![Verdict {
                clause: clause("wearing", Some(0)),
                picture: Some(false),
                base: None,
            }],
            identities: vec![Identity {
                person: 0,
                who: "zebra keeper".into(),
                face: Some(0),
                similarity: Some(0.5),
            }],
            person_clauses: vec![PersonVerdict {
                clause: clause("doing", Some(0)),
                own: Some(true),
                elsewhere: vec![crate::persona::replay_judge::Elsewhere {
                    person: 1,
                    shows: Some(false),
                }],
            }],
            prompt: Some("zebra prompt".into()),
            base: Some("/somewhere/zebra-before.png".into()),
            route: Some("zebra route".into()),
            roles: Some(serde_json::json!("zebra roles")),
            reader: Some(serde_json::json!({"zebra": "reader"})),
            errors: vec!["zebra keeper's portrait shows no face".into()],
            ..Judgement::default()
        };
        let r = Reading::of(&sha(1), &j, Some("a-model"), DateTime::<Utc>::UNIX_EPOCH);
        let line = serde_json::to_string(&r).unwrap();
        assert!(!line.contains("zebra"), "{line}");
        assert_eq!(r.people, Some(1));
        assert_eq!(r.asked, Some(2));
        assert_eq!(r.cast, vec![Some(0.5)]);
        assert_eq!(r.clauses[0].shown, Some(false));
        assert_eq!(r.own[0].shown, Some(true));
        assert_eq!(r.bleeds, vec![Some(false)]);
        assert_eq!((r.unanswered, r.errors), (1, 1));
        assert_eq!(serde_json::from_str::<Reading>(&line).unwrap(), r);
    }

    /// Each judge faults on its own reading, and says nothing where it has
    /// nothing to read against.
    #[test]
    fn a_judge_that_cannot_say_does_not_pass() {
        let base = reading(1);
        for judge in [Judge::PeopleAsked, Judge::Faces, Judge::Identity] {
            assert_eq!(judge.flags(&base), Some(false), "{judge:?}");
        }
        // No clause was asked: neither clause judge has an answer.
        assert_eq!(Judge::Clauses.flags(&base), None);
        assert_eq!(Judge::Wearing.flags(&base), None);

        let over = Reading {
            asked: Some(2),
            faces: Some(2),
            ..base.clone()
        };
        assert_eq!(Judge::PeopleAsked.flags(&over), Some(true));
        assert_eq!(Judge::Faces.flags(&over), Some(true));
        // Fewer than the scene lists is not this fault.
        let under = Reading {
            asked: Some(0),
            faces: Some(0),
            ..base.clone()
        };
        assert_eq!(Judge::PeopleAsked.flags(&under), Some(false));
        assert_eq!(Judge::Faces.flags(&under), Some(false));

        // No record, no count, no detector: no answer.
        let blind = Reading {
            people: None,
            ..base.clone()
        };
        assert_eq!(Judge::PeopleAsked.flags(&blind), None);
        assert_eq!(Judge::Faces.flags(&blind), None);
        assert_eq!(
            Judge::PeopleAsked.flags(&Reading {
                asked: None,
                ..base.clone()
            }),
            None
        );
        assert_eq!(
            Judge::Identity.flags(&Reading {
                faces: None,
                ..base.clone()
            }),
            None
        );
        assert_eq!(
            Judge::Identity.flags(&Reading {
                cast: Vec::new(),
                ..base.clone()
            }),
            None
        );
        // Identity is read against everyone the scene lists, not only the
        // library characters: `people` people, `faces` faces found.
        let cast = |cast: Vec<Option<f32>>, faces, people| {
            Judge::Identity.flags(&Reading {
                cast,
                faces: Some(faces),
                people: Some(people),
                ..base.clone()
            })
        };
        // A face for everyone, and a character matches none: a fault.
        assert_eq!(cast(vec![Some(0.2)], 1, 1), Some(true));
        assert_eq!(cast(vec![None], 1, 1), Some(true));
        assert_eq!(cast(vec![Some(0.6), Some(0.1)], 2, 2), Some(true));
        assert_eq!(cast(vec![Some(0.6), None], 3, 2), Some(true));
        // Fewer faces than people: someone is turned away, and nothing was
        // compared for them. Not a fault, and not a pass.
        assert_eq!(cast(vec![None], 0, 1), None);
        assert_eq!(cast(vec![Some(0.6), None], 1, 2), None);
        // One character beside a person the library does not hold: the one
        // face found may be the other person's, whatever it scored.
        assert_eq!(cast(vec![Some(0.05)], 1, 2), None);
        // Everyone compared is theirs, however many faces are missing.
        assert_eq!(cast(vec![Some(0.6)], 1, 2), Some(false));
        // The record does not know its people: nothing to read against.
        assert_eq!(
            Judge::Identity.flags(&Reading {
                people: None,
                ..base.clone()
            }),
            None
        );

        let answer = |field: &str, shown| Answer {
            field: field.into(),
            person: None,
            shown,
        };
        let asked = Reading {
            clauses: vec![
                answer("setting", Some(true)),
                answer("doing", Some(false)),
                answer("wearing", None),
            ],
            ..base.clone()
        };
        assert_eq!(Judge::Clauses.flags(&asked), Some(true));
        // Its one clause got no answer.
        assert_eq!(Judge::Wearing.flags(&asked), None);
        // A yes beside a question nobody answered is not a pass; a no is
        // a fault whatever else went unanswered.
        let partly = |shown| Reading {
            clauses: vec![answer("setting", shown), answer("doing", None)],
            ..reading(1)
        };
        assert_eq!(Judge::Clauses.flags(&partly(Some(true))), None);
        assert_eq!(Judge::Clauses.flags(&partly(Some(false))), Some(true));
    }

    fn rated(n: u8, owner: Owner) -> Rated {
        Rated {
            sha: sha(n),
            owner,
            surface: Surface::Persona,
            persona: Some("mara".into()),
            chat: "c1".into(),
        }
    }

    /// A judge is read on its own axis: caught over its reason's marks,
    /// false alarms over the liked, another fault in neither, and what it
    /// could not score or was never judged counted apart.
    #[test]
    fn a_judge_is_read_on_its_own_axis() {
        let over = |n| Reading {
            asked: Some(2),
            ..reading(n)
        };
        let all = vec![
            rated(1, Owner::Faulted(Some(Reason::ExtraPerson))),
            rated(2, Owner::Faulted(Some(Reason::ExtraPerson))),
            rated(3, Owner::Liked),
            rated(4, Owner::Liked),
            rated(5, Owner::Faulted(Some(Reason::Body))),
            rated(6, Owner::Mixed),
            rated(7, Owner::Liked),
            rated(8, Owner::Liked),
            rated(9, Owner::Faulted(None)),
        ];
        let mut readings = BTreeMap::new();
        for r in [
            over(1),
            reading(2),
            reading(3),
            over(4),
            over(5),
            over(6),
            // Liked, and the model gave no count.
            Reading {
                asked: None,
                ..reading(7)
            },
            // 8 is not judged at all.
            over(9),
        ] {
            readings.insert(r.sha.clone(), r);
        }
        let table = calibrate(&all, &readings, Bar::default());
        assert_eq!(
            (table.rated, table.liked, table.mixed, table.unjudged),
            (9, 4, 1, 1)
        );
        assert_eq!(table.faulted["extra_person"], 2);
        assert_eq!(table.faulted["none"], 1);
        assert_eq!(table.no_judge, BTreeMap::from([("body".to_string(), 1)]));
        let row = &table.rows[0];
        assert_eq!(row.judge, Judge::PeopleAsked);
        assert_eq!((row.caught.hits, row.caught.of), (1, 2));
        assert_eq!((row.false_alarms.hits, row.false_alarms.of), (1, 2));
        assert_eq!((row.other.hits, row.other.of), (2, 2));
        assert_eq!(row.unscored, 1);
        assert_eq!(row.gate, Gate::Unmeasured);
        // Nobody faulted a picture for its clothes, and no clause was asked.
        let wearing = table
            .rows
            .iter()
            .find(|r| r.judge == Judge::Wearing)
            .unwrap();
        assert_eq!(wearing.caught.rate, None);
        assert_eq!(wearing.false_alarms.rate, None);
        assert_eq!(wearing.unscored, 3);
        let report = table.report();
        assert!(report.contains("people_asked"), "{report}");
        assert!(report.contains("no judge stands for: body 1"), "{report}");
    }

    /// The bar: both sides measured on enough pictures to clear, one side
    /// measured and outside it to miss, and anything less is unmeasured.
    #[test]
    fn the_bar_needs_both_sides_measured() {
        let bar = Bar::default();
        let c = |hits, of| Counted::of((0..of).map(move |i| i < hits));
        assert_eq!(bar.reads(&c(19, 21), &c(3, 53)), Gate::Clears);
        assert_eq!(bar.reads(&c(14, 20), &c(5, 50)), Gate::Clears);
        assert_eq!(bar.reads(&c(13, 20), &c(0, 50)), Gate::Misses);
        assert_eq!(bar.reads(&c(20, 20), &c(6, 50)), Gate::Misses);
        // Too few marks: unmeasured, unless the liked side already rules
        // it out.
        assert_eq!(bar.reads(&c(1, 1), &c(0, 68)), Gate::Unmeasured);
        assert_eq!(bar.reads(&c(0, 0), &c(20, 68)), Gate::Misses);
        assert_eq!(bar.reads(&c(0, 19), &c(0, 68)), Gate::Unmeasured);
        assert_eq!(bar.reads(&c(19, 21), &c(0, 49)), Gate::Unmeasured);
        assert_eq!(bar.reads(&c(0, 0), &c(0, 0)), Gate::Unmeasured);
    }

    /// Readings are kept privately, read back by picture with the last
    /// line standing, and a line that does not parse is counted.
    #[test]
    fn readings_are_kept_and_read_back() {
        let home = home();
        let store = Store::in_home(&home);
        assert!(store.judged().unwrap().readings.is_empty());
        // A picture with no pin is one whose chat was forgotten, or whose
        // verdict was taken back, while the judges were asked: not kept.
        assert!(!store.add_judged(&reading(1)).unwrap());
        assert!(store.judged().unwrap().readings.is_empty());
        for n in 1..=3 {
            pin(&store, n);
        }
        assert!(store.add_judged(&reading(1)).unwrap());
        assert!(store.add_judged(&reading(2)).unwrap());
        assert!(store
            .add_judged(&Reading {
                asked: Some(3),
                ..reading(1)
            })
            .unwrap());
        let path = store.judged_path();
        let mut text = std::fs::read_to_string(&path).unwrap();
        text.push_str("not json\n");
        std::fs::write(&path, text).unwrap();
        let judged = store.judged().unwrap();
        assert_eq!(judged.readings.len(), 2);
        assert_eq!(judged.readings[&sha(1)].asked, Some(3));
        assert_eq!(judged.unreadable, 1);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        // Another battery's reading is not this one's to keep.
        assert!(store
            .add_judged(&Reading {
                battery: "picture-judges-0".into(),
                ..reading(3)
            })
            .is_err());
    }

    /// A forget takes the readings of every picture no line left names,
    /// and leaves the rest.
    #[test]
    fn a_forget_takes_the_readings_of_pictures_no_line_names() {
        let home = home();
        let store = Store::in_home(&home);
        pin(&store, 1);
        pin(&store, 2);
        store.add_judged(&reading(1)).unwrap();
        store.add_judged(&reading(2)).unwrap();
        // Another battery's file, from a build before or after this one,
        // with a line this build cannot parse: read as text, same rule.
        let other = store.dir.join(JUDGED).join("picture-judges-0.jsonl");
        std::fs::write(
            &other,
            format!(
                "{{\"sha\":\"{}\",\"odd\n{{\"sha\":\"{}\",\"odd\n",
                sha(1),
                sha(2)
            ),
        )
        .unwrap();
        let named = BTreeSet::from([sha(2)]);
        assert_eq!(store.forget_judged(&named).unwrap(), 2);
        let judged = store.judged().unwrap();
        assert_eq!(judged.readings.keys().collect::<Vec<_>>(), vec![&sha(2)]);
        let left = std::fs::read_to_string(&other).unwrap();
        assert!(left.contains(&sha(2)) && !left.contains(&sha(1)), "{left}");
        assert_eq!(store.forget_judged(&named).unwrap(), 0);
    }

    /// A pin is read back only as the picture it is named for.
    #[test]
    fn a_pin_is_read_back_as_its_picture_or_not_at_all() {
        let home = home();
        let store = Store::in_home(&home);
        let bytes = b"a picture's bytes".to_vec();
        let name = crate::imagelearn::sha_of(&bytes);
        assert_eq!(store.pinned_bytes(&name).unwrap(), None);
        std::fs::create_dir_all(store.blobs()).unwrap();
        std::fs::write(store.blobs().join(format!("{name}.png")), &bytes).unwrap();
        assert_eq!(store.pinned_bytes(&name).unwrap(), Some(bytes));
        std::fs::write(store.blobs().join(format!("{}.png", sha(9))), b"other").unwrap();
        assert!(store.pinned_bytes(&sha(9)).is_err());
        assert!(store.pinned_bytes("not-a-sha").is_err());
    }
}
