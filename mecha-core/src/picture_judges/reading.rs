//! What the judges said of one picture, kept, and the closed list of
//! judges read off it.
//!
//! - **A reading holds counts and closed names, never words**: no clause
//!   text, no character's name, no error's sentence. A clause is its field
//!   and its answer. It is what is kept of a [`Judgement`] once the
//!   picture's own words are left behind.
//! - **The list is closed** ([`Judge::ALL`]). A judge of a finished
//!   picture is a variant here: the calibration table walks the list
//!   (`imagelearn::calibrate`), so one written somewhere else has no row,
//!   and a judge with no row is to gate nothing.
//! - **A judge that could not say is not a pass** ([`Judge::flags`] is
//!   `None`): nothing to read against, a face the detector did not find, a
//!   question nobody answered.

use super::battery::Judgement;
use super::threshold::IDENTITY_MATCH;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// The battery's version: which readings a judge's flag is computed from,
/// and so the file they are kept in. Bump it when a reading's meaning
/// changes; the questions' own version rides on each line
/// ([`Reading::judges`]).
pub const BATTERY: &str = "picture-judges-1";

// ── a judged picture ────────────────────────────────────────────────────

/// One yes/no clause's answer: which field of the scene it was about, and
/// whose, never the words.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Answer {
    /// `setting`, `style`, `together`, `doing`, `wearing`, `expression` or
    /// `text` ([`super::battery::clauses`]).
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
    /// The questions' version ([`super::battery::JUDGES`]).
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
    /// SAM's count of people ([`super::count`]). `None` is not counted:
    /// no scene to read it against, a scene whose words name more people
    /// than its cast, or an image server that could not count. Absent from
    /// a reading made before the count could be asked of an old picture.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub counted: Option<u32>,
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
            counted: None,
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
    /// SAM counts more people than the scene lists: the count a new
    /// picture is drawn again on (`ARCHITECTURE.md` §Image generation,
    /// "counted after it is drawn"), asked here of a picture already drawn.
    /// The table reads a plain over. A draw acts on less: it leaves a first
    /// count two or more over alone, as a crowd the words did not name.
    PeopleCounted,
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
    pub const ALL: [Judge; 6] = [
        Judge::PeopleCounted,
        Judge::PeopleAsked,
        Judge::Faces,
        Judge::Identity,
        Judge::Clauses,
        Judge::Wearing,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Judge::PeopleCounted => "people_counted",
            Judge::PeopleAsked => "people_asked",
            Judge::Faces => "faces",
            Judge::Identity => "identity",
            Judge::Clauses => "clauses",
            Judge::Wearing => "wearing",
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
            Judge::PeopleCounted => Some(r.counted? as usize > r.people?),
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
